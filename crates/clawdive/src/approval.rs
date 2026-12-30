//! Approval prompts that reach the user away from the Mac.
//!
//! When an action needs a yes, the question is normally put on the Mac's
//! screen. This module can also send it to the user's phone through
//! [ntfy](https://ntfy.sh), for a Mac without a screen or a user who is
//! elsewhere, and take the answer from there.
//!
//! How it works: a notification with Allow and Deny buttons is published to
//! a topic the phone subscribes to. Tapping a button makes the phone post
//! `allow <code>` or `deny <code>` to a second topic, which this module
//! listens to over one long-lived connection. The code is random, made for
//! that one question and never reused.
//!
//! What it does not change: the answer is handed to the same approval gate
//! as an answer given on the screen. Anything other than an explicit allow
//! carrying the right code, within the time limit, declines the action.
//!
//! What to know: whoever can read the topic can approve actions on this
//! Mac, and the notification's text passes through the ntfy server.

use crate::agent::Outcome;
use crate::auditchain::{self, Head};
use crate::config::{ApprovalConfig, AskWhere, Detail, NtfyConfig};
use crate::llm::http::{join_url, key_from_env, JsonClient};
use crate::ui::{Report, Ui};
use anyhow::{anyhow, Context, Result};
use clawdive_core::action::{Action, Step};
use clawdive_core::policy::Reason;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long to wait before listening again after the connection to the
/// reply topic closes or fails. Public ntfy servers limit how often a client
/// may connect, so this must not be short.
const RECONNECT_AFTER: Duration = Duration::from_secs(10);
/// The least time between a notification and a question that follows it.
/// A question published in the same second as the notice that the one
/// before it was answered reached the ntfy server, and no alert for it
/// came up on an iPhone: the phone showed one notification for the two.
const QUESTION_GAP: Duration = Duration::from_millis(1500);

/// Random bytes as lowercase hex.
pub(crate) fn random_hex(bytes: usize) -> Result<String> {
    let mut buffer = vec![0u8; bytes];
    getrandom::getrandom(&mut buffer).map_err(|error| anyhow!("no source of randomness: {error}"))?;
    Ok(buffer.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// A fresh topic name, long and random enough to serve as a secret.
pub fn new_topic() -> Result<String> {
    Ok(format!("clawdive-{}", random_hex(16)?))
}

/// The kind of an action, without its details.
fn kind_of(action: &Action) -> &'static str {
    match action {
        Action::Click { .. } => "a click",
        Action::Move { .. } => "a pointer move",
        Action::Drag { .. } => "a drag",
        Action::Scroll { .. } => "a scroll",
        Action::Type { .. } => "typing text",
        Action::Key { .. } => "a key press",
        Action::OpenApp { .. } => "opening an app",
        Action::Fill { .. } => "filling in a stored credential",
        Action::Wait { .. } => "a wait",
        Action::Ask { .. } => "a question",
        Action::Done { .. } => "finishing",
        Action::Run { .. } => "running a command",
        Action::Save { .. } => "saving a file",
        Action::UseScreen { .. } => "moving to the screen",
        Action::Send { .. } => "sending something the privacy check did not clear",
    }
}

/// The text of an approval notification, without what surrounds it. See
/// [`notice`] for the whole of it.
pub fn approval_text(step: &Step, reason: Reason, detail: Detail) -> String {
    match detail {
        Detail::Full => {
            let note =
                step.note.as_deref().map(|note| format!("\n\nThe model says: {note}")).unwrap_or_default();
            // A notification has less room than a dialog.
            format!("{}\n\nAsked because {reason}.{note}", step.describe_for_approval(1000))
        }
        Detail::Minimal => {
            format!("ClawDive wants to do {}.\n\nAsked because {reason}.", kind_of(&step.action))
        }
    }
}

/// Who started the task a prompt belongs to. Read on a phone, a prompt
/// says it: an action from a task that nobody at the Mac asked for is
/// another matter than one from a task just typed in.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Origin {
    /// Not said.
    #[default]
    Unknown,
    /// Typed or spoken into the Mac app.
    App,
    /// Started by the Mac app on its schedule, with nobody asking.
    Schedule,
    /// Started from a terminal on the Mac.
    Terminal,
    /// Handed over by another agent. The name is the one that agent gave
    /// for itself, which nothing here checks.
    Agent(String),
}

impl Origin {
    /// For the prompt: how the task was started, in words.
    pub fn words(&self) -> String {
        match self {
            Origin::Unknown => String::new(),
            Origin::App => "typed at the Mac".into(),
            Origin::Schedule => "started by its schedule, with nobody at the Mac asking for it now".into(),
            Origin::Terminal => "started from a terminal on the Mac".into(),
            Origin::Agent(name) if name.trim().is_empty() => "handed over by another agent".into(),
            Origin::Agent(name) => {
                format!("handed over by another agent, which calls itself \"{}\"", clip(name, 60))
            }
        }
    }

    /// For the log: `app`, `schedule`, `terminal`, `agent` or nothing.
    pub fn name(&self) -> &'static str {
        match self {
            Origin::Unknown => "",
            Origin::App => "app",
            Origin::Schedule => "schedule",
            Origin::Terminal => "terminal",
            Origin::Agent(_) => "agent",
        }
    }
}

/// `text` on one line, cut to `most` characters.
fn clip(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most {
        line
    } else {
        let cut: String = line.chars().take(most.saturating_sub(1)).collect();
        format!("{}…", cut.trim_end())
    }
}

/// What happens if the user says yes, for the prompt on a phone: the
/// reason says why they are asked, this says what they are agreeing to.
/// With `named`, apps and sites are named; without, nothing of the action
/// is.
pub fn consequence(step: &Step, reason: Reason, named: bool) -> String {
    let app = step.off_app.as_ref().filter(|_| named);
    let site = step.off_site.as_deref().filter(|_| named);
    match reason {
        Reason::Control => "the button or link is pressed. What it sends, pays for, deletes or publishes \
                            is done, and ClawDive cannot take it back."
            .into(),
        Reason::Command => "the command runs on your Mac with your rights. What it changes, ClawDive \
                            cannot undo."
            .into(),
        Reason::Site => match site {
            Some(site) => format!(
                "this action runs, and ClawDive may use {site} for the rest of this task without \
                 asking again."
            ),
            None => "this action runs, and ClawDive may use that web site for the rest of this task \
                     without asking again."
                .into(),
        },
        Reason::App => {
            let (name, everything) = match app {
                Some(app) => (app.name.as_str(), app.needs == clawdive_core::apps::Right::Full),
                None => ("that app", true),
            };
            if everything {
                format!(
                    "this action runs, and ClawDive may use {name} for the rest of this task, typing \
                     and changing things included, without asking again."
                )
            } else {
                format!(
                    "this action runs, and ClawDive may look around in {name} for the rest of this \
                     task without asking again."
                )
            }
        }
        Reason::WritesFile => "the text on the clipboard is written to that file, and ClawDive may save \
                               further new files into the same folder for the rest of this task without \
                               asking again. Replacing a file that is already there is asked about each \
                               time."
            .into(),
        Reason::Credential => "the stored sign-in detail is typed into the page in front. The model \
                               does not get to see it."
            .into(),
        Reason::Private => "what the privacy check on your Mac held back is sent to the model's \
                            provider."
            .into(),
        Reason::DeleteShortcut => "the shortcut is pressed, and what is selected is deleted.".into(),
        Reason::SendShortcut => "the shortcut is pressed. In most apps that sends or submits what is \
                                 on the screen."
            .into(),
        Reason::SessionShortcut => "the shortcut is pressed. It logs out or ends the session, and \
                                    unsaved work can be lost."
            .into(),
        Reason::ShellCommand => "the text is typed. In a terminal it runs as a command.".into(),
        Reason::LineBreak => "the text is typed with its line breaks. In a chat or a form, each line \
                              break sends."
            .into(),
        Reason::DeclaredByModel => "this action runs. The model itself says it cannot easily be \
                                    undone."
            .into(),
        Reason::EveryAction => "this one action runs. The next one is asked about again.".into(),
    }
}

/// What a notification that asks is made from.
pub struct Asked<'a> {
    /// The action.
    pub step: &'a Step,
    /// Why it is asked about.
    pub reason: Reason,
    /// How much the notification may say.
    pub detail: Detail,
    /// The task, in the words it was given.
    pub task: &'a str,
    /// Who started it.
    pub origin: &'a Origin,
    /// The saved task that runs, if one does: its name and how many
    /// steps it has.
    pub saved: Option<&'a (String, usize)>,
    /// The steps of the saved task being done: first, last, and what
    /// they say.
    pub stretch: Option<&'a (usize, usize, String)>,
    /// The step of the run, and the most it may take.
    pub number: Option<(u32, u32)>,
    /// For how long the question can be answered, in words: "5 min, until
    /// 22:41".
    pub valid: &'a str,
    /// Where the approval log stood when this was asked.
    pub logged: Option<&'a Head>,
}

/// The title and the text of a notification that asks.
///
/// In order: what is to be done, what a yes brings about, why it is asked,
/// what the model says it is for, which task and which part of it, and
/// for how long the question stands.
pub fn notice(asked: &Asked<'_>) -> (String, String) {
    let full = asked.detail == Detail::Full;
    let step = asked.step;
    let title = if full {
        // In the words of the prompt itself: "then press Return", not a
        // line break spelt out as two characters.
        format!("ClawDive asks: {}", clip(&step.describe_for_approval(200), 70))
    } else {
        format!("ClawDive asks: allow {}?", kind_of(&step.action))
    };
    let mut text = if full {
        step.describe_for_approval(1000)
    } else {
        format!("ClawDive wants to do {}.", kind_of(&step.action))
    };
    text.push_str(&format!("\n\nIf you allow: {}", consequence(step, asked.reason, full)));
    text.push_str(&format!("\nAsked because {}.", asked.reason));
    if let Some(note) = step.note.as_deref().filter(|_| full) {
        text.push_str(&format!("\nThe model says: {}", clip(note, 300)));
    }

    // Which task, and which part of it.
    let origin = asked.origin.words();
    let from = if origin.is_empty() { String::new() } else { format!(", {origin}") };
    text.push_str("\n\n");
    match (asked.saved, full) {
        (Some((name, steps)), true) => {
            text.push_str(&format!("Task: \"{}\", a saved task of {steps} steps{from}.", clip(name, 80)));
            if let Some((first, last, about)) = asked.stretch {
                let which =
                    if first == last { format!("step {first}") } else { format!("steps {first} to {last}") };
                text.push_str(&format!("\nIt is at {which}: {}", clip(about, 200)));
            }
        }
        (Some(_), false) => text.push_str(&format!("Task: a saved task{from}.")),
        (None, true) => {
            // Who started it gets a line of its own: after a task's text
            // that had to be cut short, it would read as part of the task.
            text.push_str(&format!("Task: {}", clip(asked.task, 200)));
            if !origin.is_empty() {
                text.push_str(&format!("\nIt was {origin}."));
            }
        }
        (None, false) => text.push_str(&format!("Task: one{from}.")),
    }
    if let Some((number, most)) = asked.number {
        text.push_str(&format!("\nStep {number} of at most {most} in this run."));
    }
    text.push_str(&format!(
        "\n\nYou can answer for {}. Each button works once. No answer declines.",
        asked.valid
    ));
    if let Some(head) = asked.logged {
        // The phone keeps what the Mac cannot rewrite: where the log
        // stood when this was asked.
        text.push_str(&format!("\nLog entry {}:{}", head.seq, head.short()));
    }
    (title, text)
}

/// The words on the two buttons under a question of the model's: the task
/// goes on, or it ends.
pub const QUESTION_BUTTONS: (&str, &str) = ("Done, carry on", "Stop");

/// What the model is told when the user pressed the first of them. It has
/// to know how little was said: a button, not an answer in words.
pub const QUESTION_DONE: &str =
    "Done, carry on. (Answered with a button on their phone, away from the Mac. Nothing more was said: \
     if the question needed more than a yes, look at the screen for the rest.)";

/// A question of the model's, as it is put on a phone.
pub struct AskedQuestion<'a> {
    pub question: &'a str,
    pub task: &'a str,
    pub origin: &'a Origin,
    pub number: Option<(u32, u32)>,
    /// How long it stands, in words: [`valid_for`].
    pub valid: &'a str,
    /// Whether an unanswered question goes back to a program that started
    /// the task, and ends it, and is not asked at the Mac.
    pub handed_back: bool,
}

/// The text of the notification that puts a question of the model's to the
/// user: the question, what each button does, what happens without an
/// answer, and which task it is.
pub fn question_notice(asked: &AskedQuestion<'_>) -> String {
    let mut text = clip(asked.question, 1000);
    text.push_str(&format!(
        "\n\n{}: the task goes on, and the model is told only that you pressed this.\n{}: the task ends.",
        QUESTION_BUTTONS.0, QUESTION_BUTTONS.1
    ));
    text.push_str(&format!(
        "\nNo answer in {}: {}",
        asked.valid,
        if asked.handed_back {
            "the question goes back to the agent that started the task, and the task ends."
        } else {
            "the question is asked at the Mac."
        }
    ));
    text.push_str(&format!("\n\nTask: {}", clip(asked.task, 200)));
    let origin = asked.origin.words();
    if !origin.is_empty() {
        text.push_str(&format!("\nIt was {origin}."));
    }
    if let Some((number, most)) = asked.number {
        text.push_str(&format!("\nStep {number} of at most {most} in this run."));
    }
    text.push_str("\nEach button works once.");
    text
}

/// How long a question stands, in words: "5 min" or "45 s", and until
/// when by the clock where that is given.
pub fn valid_for(open_for: Duration, until: Option<&str>) -> String {
    let seconds = open_for.as_secs();
    let length = if seconds >= 120 { format!("{} min", seconds / 60) } else { format!("{seconds} s") };
    match until {
        Some(until) => format!("{length}, until {until}"),
        None => length,
    }
}

/// The title, text, tag and priority of the notification that says how a
/// question ended. It takes the question's place where the phone's app can
/// do that, and follows it where it cannot: either way the user sees that
/// the buttons are spent, and how it went.
fn outcome_notice(
    resolution: &Resolution,
    step: &Step,
    detail: Detail,
    open_for: Duration,
    logged: Option<&Head>,
) -> (String, String, &'static str, u8) {
    let verdict = if resolution.approved { "Allowed" } else { "Declined" };
    let (title, tag, priority) = match (resolution.outcome, resolution.channel) {
        ("timed_out", _) => (
            format!("Expired and declined: nobody answered in {}", valid_for(open_for, None)),
            "hourglass",
            3,
        ),
        ("not_recorded", _) => {
            ("Declined: the answer could not be written to the approval log".to_string(), "x", 4)
        }
        // The answer came from this phone: no need to ring again for it.
        (_, Some("phone")) => (
            format!("{verdict} from your phone"),
            if resolution.approved { "white_check_mark" } else { "x" },
            2,
        ),
        (_, Some("screen")) => {
            (format!("{verdict} on the Mac"), if resolution.approved { "white_check_mark" } else { "x" }, 3)
        }
        // Somebody else answered in the owner's place: that rings.
        (_, Some(_)) => (format!("{verdict} by the agent that started the task, not by you"), "warning", 4),
        (_, None) => ("Declined: the question could not be put".to_string(), "x", 3),
    };
    let what = match detail {
        Detail::Full => clip(&step.describe_for_approval(200), 200),
        Detail::Minimal => kind_of(&step.action).to_string(),
    };
    let mut text = format!("{what}\n\nThe buttons of the question do nothing any more.");
    if let Some(head) = logged {
        text.push_str(&format!("\nLog entry {}:{}", head.seq, head.short()));
    }
    (title, text, tag, priority)
}

/// The time span in which an answer counts, by the ntfy server's clock in
/// seconds: from just before the question was accepted to when it runs
/// out. The Mac's own clock ends the wait; this keeps out a reply that the
/// server took in outside the span and delivered late, after a reconnect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// The first second that counts.
    pub from: i64,
    /// The last second that counts.
    pub until: i64,
}

/// An answer that came from the phone, with what the ntfy server says
/// about the message that carried it. That is all that is known of who
/// tapped: ntfy tells a subscriber neither the sender's address nor its
/// device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneAnswer {
    /// Allow or deny.
    pub approved: bool,
    /// The id the ntfy server gave the reply.
    pub message_id: Option<String>,
    /// When the server took it in, in seconds since 1970.
    pub time: Option<i64>,
}

/// Reads the reply topic's messages and returns the answer carried by the
/// first one that has this question's code and, where `window` is given
/// and the message says when the server took it in, was taken in within
/// it. Everything else is ignored: other questions' answers, stray
/// messages, anything malformed, and replies from outside the span.
pub fn find_reply(replies: &str, code: &str, window: Option<Window>) -> Option<PhoneAnswer> {
    let allow = format!("allow {code}");
    let deny = format!("deny {code}");
    replies.lines().find_map(|line| {
        let message: Value = serde_json::from_str(line).ok()?;
        if message.get("event").and_then(Value::as_str) != Some("message") {
            return None;
        }
        let text = message.get("message").and_then(Value::as_str)?.trim();
        let approved = if text == allow {
            true
        } else if text == deny {
            false
        } else {
            return None;
        };
        let time = message.get("time").and_then(Value::as_i64);
        if let (Some(window), Some(time)) = (window, time) {
            if time < window.from || time > window.until {
                return None;
            }
        }
        let message_id = message.get("id").and_then(Value::as_str).map(str::to_string);
        Some(PhoneAnswer { approved, message_id, time })
    })
}

/// The answer carried by the first reply that has this question's code,
/// whenever it was sent. See [`find_reply`].
pub fn find_answer(replies: &str, code: &str) -> Option<bool> {
    find_reply(replies, code, None).map(|answer| answer.approved)
}

/// A connection to an ntfy server.
pub struct Ntfy {
    server: String,
    topic: String,
    reply_topic: String,
    token: Option<String>,
    client: Arc<JsonClient>,
    reconnect_after: Duration,
    /// When this connection last published anything.
    published: Mutex<Option<Instant>>,
    question_gap: Duration,
}

impl Ntfy {
    /// Sets up the connection. Does not contact the server.
    pub fn new(config: &NtfyConfig) -> Result<Ntfy> {
        let token = if config.token_env.is_empty() {
            None
        } else {
            Some(key_from_env(&config.token_env).with_context(|| {
                format!(
                    "the environment variable {} is not set; it should hold the ntfy access token",
                    config.token_env
                )
            })?)
        };
        Ok(Ntfy {
            server: config.server.trim_end_matches('/').to_string(),
            topic: config.topic.clone(),
            reply_topic: config.reply_topic(),
            token,
            client: Arc::new(JsonClient::new(Duration::from_secs(30))?),
            reconnect_after: RECONNECT_AFTER,
            published: Mutex::new(None),
            question_gap: QUESTION_GAP,
        })
    }

    /// Reconnects to the reply topic sooner. For tests.
    pub fn with_reconnect_delay(mut self, delay: Duration) -> Ntfy {
        self.reconnect_after = delay;
        self
    }

    fn headers(&self) -> Vec<(String, String)> {
        match &self.token {
            Some(token) => vec![("authorization".to_string(), format!("Bearer {token}"))],
            None => Vec::new(),
        }
    }

    /// Leaves less room between a notification and a question. For tests.
    pub fn with_question_gap(mut self, gap: Duration) -> Ntfy {
        self.question_gap = gap;
        self
    }

    fn publish(&self, mut message: Value) -> Result<Value> {
        message["topic"] = json!(self.topic);
        // ntfy takes a JSON message at the server's root, not the topic's URL.
        let url = format!("{}/", self.server);
        let sent = self.client.post(&url, &self.headers(), &message)?;
        *self.published.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Instant::now());
        Ok(sent)
    }

    /// Waits until a question can follow what was published last without
    /// arriving on the phone in the same moment.
    fn keep_apart(&self) {
        let last = *self.published.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(wait) = last.and_then(|last| self.question_gap.checked_sub(last.elapsed())) {
            std::thread::sleep(wait);
        }
    }

    /// Sends a plain notification.
    pub fn notify(&self, title: &str, text: &str, tag: &str) -> Result<()> {
        self.publish(json!({"title": title, "message": text, "priority": 3, "tags": [tag]}))?;
        Ok(())
    }

    /// Publishes how a question ended, under the question's sequence id.
    /// An app that knows sequences puts it in the question's place, so the
    /// buttons go; one that does not shows it as a notification of its
    /// own, below the question.
    pub fn settle(&self, sequence: &str, title: &str, text: &str, tag: &str, priority: u8) -> Result<()> {
        self.publish(json!({
            "title": title,
            "message": text,
            "priority": priority,
            "tags": [tag],
            "sequence_id": sequence,
        }))?;
        Ok(())
    }

    /// Sends a question with Allow and Deny buttons and returns a handle to
    /// wait for the answer on. The question stays open for `open_for`.
    /// `sequence` names the notification, so that [`Ntfy::settle`] can
    /// replace it afterwards.
    pub fn ask(&self, title: &str, text: &str, open_for: Duration, sequence: &str) -> Result<RemoteQuestion> {
        self.ask_with(title, text, open_for, sequence, ("Allow", "Deny"), "warning")
    }

    /// As [`Ntfy::ask`], with other words on the two buttons: `labels.0`
    /// is the yes, `labels.1` the no.
    pub fn ask_with(
        &self,
        title: &str,
        text: &str,
        open_for: Duration,
        sequence: &str,
        labels: (&str, &str),
        tag: &str,
    ) -> Result<RemoteQuestion> {
        let code = random_hex(16)?;
        let reply_url = join_url(&self.server, &self.reply_topic);
        let button = |label: &str, word: &str| {
            let mut action = json!({
                "action": "http",
                "label": label,
                "url": reply_url,
                "method": "POST",
                "body": format!("{word} {code}"),
                "clear": true,
            });
            if let Some(token) = &self.token {
                action["headers"] = json!({"Authorization": format!("Bearer {token}")});
            }
            action
        };
        self.keep_apart();
        let sent = self.publish(json!({
            "title": title,
            "message": text,
            "priority": 4,
            "tags": [tag],
            "sequence_id": sequence,
            "actions": [button(labels.0, "allow"), button(labels.1, "deny")],
        }))?;
        // Replies are read from just before the question was accepted, by the
        // server's own clock, so one that arrives before the listener
        // connects is not missed.
        let accepted = sent.get("time").and_then(Value::as_i64);
        let since = accepted.map_or_else(|| "1m".to_string(), |time| (time - 2).max(0).to_string());
        let url = format!("{reply_url}/json?since={since}");
        // And only replies the server took in while the question stood
        // count, with a little room for its clock's whole seconds.
        let window = accepted.map(|time| Window {
            from: (time - 2).max(0),
            until: time
                .saturating_add(i64::try_from(open_for.as_secs()).unwrap_or(i64::MAX))
                .saturating_add(2),
        });

        // One long-lived connection delivers replies as they are posted. A
        // thread reads it and hands the lines over; if the connection drops,
        // it listens again after a pause, until the question closes.
        let (lines, receiver) = mpsc::channel::<String>();
        let closed = Arc::new(AtomicBool::new(false));
        let listener = Listener {
            client: self.client.clone(),
            url,
            headers: self.headers(),
            reconnect_after: self.reconnect_after,
            deadline: Instant::now() + open_for,
            closed: closed.clone(),
        };
        std::thread::spawn(move || listener.run(&lines));
        Ok(RemoteQuestion { code, window, receiver, closed, answered: false })
    }
}

/// Reads the reply topic on its own thread.
struct Listener {
    client: Arc<JsonClient>,
    url: String,
    headers: Vec<(String, String)>,
    reconnect_after: Duration,
    deadline: Instant,
    closed: Arc<AtomicBool>,
}

impl Listener {
    fn done(&self) -> bool {
        self.closed.load(Ordering::Relaxed) || Instant::now() >= self.deadline
    }

    fn run(&self, lines: &mpsc::Sender<String>) {
        while !self.done() {
            let lifetime = self.deadline.saturating_duration_since(Instant::now()) + Duration::from_secs(5);
            if let Ok(stream) = self.client.open_stream(&self.url, &self.headers, lifetime) {
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { break };
                    if self.done() || lines.send(line).is_err() {
                        return;
                    }
                }
            }
            // The connection closed or could not be made. Wait before trying
            // again, in short steps so a closed question ends the thread.
            let retry_at = Instant::now() + self.reconnect_after;
            while Instant::now() < retry_at && !self.done() {
                std::thread::sleep(Duration::from_millis(20).min(self.reconnect_after));
            }
        }
    }
}

/// A question that is waiting for an answer from the user's phone.
///
/// It is answered once. The code in its buttons is random, made for this
/// question and known to nothing else; the first reply that carries it
/// within the question's time settles it, and from then on the question
/// hears nothing: a second tap, a replayed reply and a late one all go
/// nowhere.
pub struct RemoteQuestion {
    code: String,
    window: Option<Window>,
    receiver: mpsc::Receiver<String>,
    closed: Arc<AtomicBool>,
    answered: bool,
}

impl RemoteQuestion {
    /// Returns the answer if one has arrived. `None` while there is none,
    /// and for good once one was returned. A lost connection can only
    /// delay an approval, never grant one.
    pub fn poll(&mut self) -> Option<PhoneAnswer> {
        if self.answered {
            return None;
        }
        while let Ok(line) = self.receiver.try_recv() {
            if let Some(answer) = find_reply(&line, &self.code, self.window) {
                self.answered = true;
                self.closed.store(true, Ordering::Relaxed);
                return Some(answer);
            }
        }
        None
    }
}

impl Drop for RemoteQuestion {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
    }
}

/// Seconds since 1970 as an RFC 3339 timestamp in UTC.
fn rfc3339_utc(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let second_of_day = seconds.rem_euclid(86_400);
    // Days to a calendar date (Howard Hinnant's civil-from-days algorithm).
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        second_of_day / 3_600,
        second_of_day % 3_600 / 60,
        second_of_day % 60
    )
}

pub(crate) fn now_rfc3339() -> String {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs());
    rfc3339_utc(i64::try_from(seconds).unwrap_or(i64::MAX))
}

/// Where the approval log is kept, or `None` if it is turned off.
///
/// `CLAWDIVE_AUDIT_LOG` overrides the configuration. The value `off` turns
/// the log off; empty means the default place: `~/Library/Logs/ClawDive` on
/// macOS, and the XDG state directory elsewhere.
pub fn audit_log_path(config: &ApprovalConfig) -> Option<PathBuf> {
    let setting = std::env::var("CLAWDIVE_AUDIT_LOG").unwrap_or_else(|_| config.audit_log.clone());
    let setting = setting.trim();
    if setting == "off" {
        return None;
    }
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty()).map(PathBuf::from);
    if !setting.is_empty() {
        // A path written by hand in the config file may start at the home
        // directory.
        return Some(match (setting.strip_prefix("~/"), &home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(setting),
        });
    }
    let home = home?;
    if cfg!(target_os = "macos") {
        return Some(home.join("Library/Logs/ClawDive/approvals.jsonl"));
    }
    let state = std::env::var_os("XDG_STATE_HOME")
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| home.join(".local/state"), PathBuf::from);
    Some(state.join("clawdive/approvals.jsonl"))
}

/// The record of every approval prompt: when it was raised, how it was
/// settled, when, and over which channel.
///
/// One JSON object per line, appended and never rewritten. A prompt gets a
/// `requested` line when it is raised and a second line when it is settled,
/// so a prompt that was never answered still shows.
///
/// The file is plain and belongs to the user, so someone with access to the
/// account can edit it. What they cannot do is edit it unseen: every entry
/// is chained to the one before it, and the last entry's number and hash
/// are also kept in the Keychain. See [`crate::auditchain`].
pub struct AuditLog {
    path: Option<PathBuf>,
    /// Where the chain's head is kept beside the file, if anywhere.
    anchor: Option<crate::secrets::Keychain>,
}

/// The name the chain's head is kept under in the Keychain.
pub const ANCHOR_NAME: &str = "CLAWDIVE_APPROVAL_LOG_HEAD";

impl AuditLog {
    /// A log at `path`, or one that records nothing for `None`. Its head is
    /// kept nowhere but in the file.
    pub fn new(path: Option<PathBuf>) -> AuditLog {
        AuditLog { path, anchor: None }
    }

    /// A log at `path` whose head is also kept in the user's Keychain,
    /// where there is one.
    pub fn anchored(path: Option<PathBuf>) -> AuditLog {
        let anchor = crate::secrets::keychain_in_use().then(crate::secrets::Keychain::login);
        AuditLog { path, anchor }
    }

    /// A log whose head is kept in a particular keychain. For tests.
    pub fn anchored_in(path: Option<PathBuf>, keychain: crate::secrets::Keychain) -> AuditLog {
        AuditLog { path, anchor: Some(keychain) }
    }

    /// Adds an entry, chained to the one before it, and returns the
    /// chain's new head. `None` if the log is turned off.
    fn append(&self, record: &Value) -> Result<Option<Head>> {
        let Some(path) = &self.path else { return Ok(None) };
        // The log quotes actions, text to be typed included: the file is
        // the user's alone.
        let head = auditchain::append_to(path, record)?;
        if let Some(anchor) = &self.anchor {
            // The entry is written whether or not the anchor can be: a log
            // without its anchor is still a log, and `verify` says so.
            let _ = anchor.set(ANCHOR_NAME, &head.text());
        }
        Ok(Some(head))
    }

    /// The chain's head as the Keychain has it, if it has one.
    pub fn anchor(&self) -> Option<Head> {
        Head::parse(&self.anchor.as_ref()?.get(ANCHOR_NAME).ok()??)
    }

    /// Records that a task was started from outside this Mac's own terminal
    /// or app: `origin` says how (`mcp`), `client` who says they asked. The
    /// client's name is whatever it reported about itself and is not checked.
    /// `remote` is where the request came from, where that is known.
    pub fn task_started(
        &self,
        task_id: &str,
        task: &str,
        origin: &str,
        client: &Value,
        remote: Option<&Value>,
    ) -> Result<()> {
        self.append_only(&json!({
            "event": "task_started",
            "remote": remote,
            "task_id": task_id,
            "at": now_rfc3339(),
            "task": task,
            "origin": origin,
            "client": client,
        }))
    }

    fn append_only(&self, record: &Value) -> Result<()> {
        self.append(record).map(|_| ())
    }

    /// Records that a prompt was raised, and returns the head of the log's
    /// chain with that entry in it.
    fn requested(
        &self,
        id: &str,
        (task, origin): (&str, &Origin),
        step: &Step,
        reason: Reason,
        channels: &[&str],
        wait: Duration,
    ) -> Result<Option<Head>> {
        self.append(&json!({
            "event": "requested",
            "id": id,
            "at": now_rfc3339(),
            "task": task,
            // How the task was started: app, schedule, terminal or agent.
            "origin": origin.name(),
            // What the prompt on the screen showed.
            "action": step.describe_for_approval(crate::ui::PROMPT_TEXT_CHARS),
            "reason": reason.to_string(),
            "note": step.note,
            "asked_on": channels,
            "timeout_secs": wait.as_secs(),
        }))
    }

    /// Records how a prompt was settled: over which channel, and what is
    /// known of who answered. Returns the head of the log's chain with
    /// that entry in it.
    fn settled(&self, id: &str, resolution: &Resolution, waited: Duration) -> Result<Option<Head>> {
        self.append(&json!({
            "event": resolution.outcome,
            "id": id,
            "at": now_rfc3339(),
            "answered_on": resolution.channel,
            "answered_by": resolution.by,
            "waited_ms": u64::try_from(waited.as_millis()).unwrap_or(u64::MAX),
        }))
    }
}

/// What `clawdive approval verify` says about a log: a line per finding,
/// and whether everything checked out.
///
/// `anchor` is the chain's head as the Keychain has it. `expected` is a
/// head from somewhere else, such as a notification on the phone.
pub fn verify_log(text: &str, anchor: Option<&Head>, expected: Option<&Head>) -> (Vec<String>, bool) {
    use auditchain::Against;
    let report = auditchain::verify(text);
    let mut lines = Vec::new();
    let mut sound = report.intact();
    let entries = |count: u64| if count == 1 { "1 entry".to_string() } else { format!("{count} entries") };
    if report.entries == 0 && report.earlier_lines == 0 {
        lines.push("chain: the log is empty".to_string());
    } else if report.intact() {
        let mut line = format!("chain: intact, {}", entries(report.entries));
        if let Some(head) = &report.head {
            line.push_str(&format!(", the last is {}:{}", head.seq, head.short()));
        }
        lines.push(line);
    } else {
        lines.push(format!("chain: BROKEN in {} place(s)", report.problems.len()));
        lines.extend(report.problems.iter().map(|problem| format!("    {problem}")));
    }
    if report.earlier_lines > 0 {
        lines.push(format!(
            "    {} line(s) are from before the log was chained. They are covered as a whole from the first \
             chained entry on; what happened to them before that cannot be told.",
            report.earlier_lines
        ));
    }
    // A line about how the log stands against a head kept elsewhere, and
    // whether that is as it should be.
    let compare = |name: &str, head: &Head, kept_current: bool| -> (String, bool) {
        match auditchain::against(text, head) {
            Against::Matches => (format!("{name}: the log ends where it says, at entry {}", head.seq), true),
            // The Keychain is written after every entry, so a log that
            // has gone on without it was written to by something else, or
            // while the Keychain was locked.
            Against::Later(true) if kept_current => (
                format!(
                    "{name}: entry {} is in the log as recorded, but the log has gone on since without the \
                     record being kept up",
                    head.seq
                ),
                true,
            ),
            Against::Later(true) => {
                (format!("{name}: entry {} is in the log with that hash", head.seq), true)
            }
            Against::Later(false) => (
                format!(
                    "{name}: MISMATCH. Entry {} is not in the log with that hash: the log was rewritten",
                    head.seq
                ),
                false,
            ),
            Against::Missing(count) => (
                format!(
                    "{name}: MISSING. It records entry {}, and the log ends {} before that: entries were \
                     removed from its end",
                    head.seq,
                    entries(count)
                ),
                false,
            ),
            Against::Rewritten => (
                format!(
                    "{name}: MISMATCH. Entry {} has another hash in the log: the log was rewritten",
                    head.seq
                ),
                false,
            ),
        }
    };
    match anchor {
        Some(head) => {
            let (line, fine) = compare("Keychain", head, true);
            lines.push(line);
            sound &= fine;
        }
        None => lines.push(
            "Keychain: no record of the log's last entry, so a log cut off at its end would not show here"
                .to_string(),
        ),
    }
    if let Some(head) = expected {
        let (line, fine) = compare("given", head, false);
        lines.push(line);
        sound &= fine;
    }
    (lines, sound)
}

/// One prompt as read back from the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    /// When the prompt was raised.
    pub requested_at: String,
    /// `approved`, `declined`, `timed_out`, `not_delivered`, or `unsettled`
    /// if the log holds no outcome for it.
    pub outcome: String,
    /// `screen`, `phone` or `agent`, if somebody answered.
    pub answered_on: Option<String>,
    /// What is known of who answered, in a few words: the phone's name
    /// and the ntfy message, or the agent's name and address.
    pub answered_by: Option<String>,
    /// How long the prompt was open, in milliseconds.
    pub waited_ms: Option<u64>,
    /// Where the prompt was shown.
    pub asked_on: Vec<String>,
    /// The action, as shown to the user.
    pub action: String,
    /// Why approval was needed.
    pub reason: String,
    /// The task the action belonged to.
    pub task: String,
}

/// Reads the log's text into one entry per prompt, oldest first. Lines that
/// are not valid records are skipped.
pub fn read_audit_log(text: &str) -> Vec<AuditEntry> {
    let mut entries: Vec<(String, AuditEntry)> = Vec::new();
    for line in text.lines() {
        let Ok(record) = serde_json::from_str::<Value>(line) else { continue };
        let field = |key: &str| record.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        let (event, id) = (field("event"), field("id"));
        if event == "requested" {
            let asked_on =
                record.get("asked_on").and_then(Value::as_array).map_or_else(Vec::new, |channels| {
                    channels.iter().filter_map(Value::as_str).map(str::to_string).collect()
                });
            entries.push((
                id,
                AuditEntry {
                    requested_at: field("at"),
                    outcome: "unsettled".into(),
                    answered_on: None,
                    answered_by: None,
                    waited_ms: None,
                    asked_on,
                    action: field("action"),
                    reason: field("reason"),
                    task: field("task"),
                },
            ));
        } else if let Some((_, entry)) = entries.iter_mut().rev().find(|(known, _)| *known == id) {
            entry.outcome = event;
            entry.answered_on = record.get("answered_on").and_then(Value::as_str).map(str::to_string);
            entry.answered_by = record.get("answered_by").and_then(who_in_words);
            entry.waited_ms = record.get("waited_ms").and_then(Value::as_u64);
        }
    }
    entries.into_iter().map(|(_, entry)| entry).collect()
}

/// What the log holds about who answered, in a few words. `None` where
/// it holds nothing.
fn who_in_words(by: &Value) -> Option<String> {
    let text = |key: &str| by.get(key).and_then(Value::as_str).filter(|text| !text.is_empty());
    let mut parts: Vec<String> = Vec::new();
    if let Some(device) = text("device") {
        parts.push(device.to_string());
    }
    if let Some(client) = text("client") {
        parts.push(client.to_string());
    }
    if let Some(remote) = text("remote") {
        parts.push(format!("from {remote}"));
    }
    if let Some(message) = text("ntfy_message") {
        parts.push(format!("ntfy message {message}"));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// One line of `clawdive approval log`.
pub fn audit_line(entry: &AuditEntry) -> String {
    let channel = entry.answered_on.as_deref().unwrap_or("-");
    let waited = entry.waited_ms.map_or_else(|| "-".to_string(), |ms| format!("{:.1}s", ms as f64 / 1000.0));
    let by = entry.answered_by.as_deref().map(|by| format!("  [{by}]")).unwrap_or_default();
    format!(
        "{}  {:<13} {:<6} {:>7}  {}  ({}){by}",
        entry.requested_at, entry.outcome, channel, waited, entry.action, entry.reason
    )
}

/// How a prompt was settled.
struct Resolution {
    approved: bool,
    /// `approved`, `declined`, `timed_out`, `not_delivered` or
    /// `not_recorded`.
    outcome: &'static str,
    /// Where the answer came from.
    channel: Option<&'static str>,
    /// What is known of who answered there, for the log.
    by: Option<Value>,
    /// Whether the question reached the phone, so that its end is to be
    /// told there too.
    on_phone: bool,
}

impl Resolution {
    fn answered(approved: bool, channel: &'static str) -> Resolution {
        Resolution {
            approved,
            outcome: if approved { "approved" } else { "declined" },
            channel: Some(channel),
            by: None,
            on_phone: false,
        }
    }

    fn unanswered(outcome: &'static str) -> Resolution {
        Resolution { approved: false, outcome, channel: None, by: None, on_phone: false }
    }
}

/// Who answered a prompt first.
enum Winner {
    Screen(bool),
    Phone(PhoneAnswer),
    /// The side channel.
    Side(bool),
    /// Nobody, in time.
    Nobody,
}

/// A further way to answer a prompt, beside the screen and the phone: the
/// agent that started the task, where the user has allowed that.
///
/// An answer from here is only as good as whoever is behind the channel.
/// Nothing on this side can tell whether a person was asked.
pub trait SideChannel {
    /// The channel's name in the approval log.
    fn name(&self) -> &'static str;
    /// The answer, once there is one.
    fn poll(&mut self) -> Option<bool>;
    /// What is known of who gave the last answer, for the log: what the
    /// answerer says it is, and where its request came from. Whatever it
    /// says of itself is its own word.
    fn who(&mut self) -> Option<Value> {
        None
    }
}

/// The interface every approval prompt goes through. It delivers the prompt
/// to the screen, the user's phone or both, as configured, and records each
/// prompt and its outcome in the audit log. Everything else goes straight
/// to the interface it wraps.
pub struct ApprovalUi<'a> {
    inner: &'a mut dyn Ui,
    ntfy: Option<Ntfy>,
    ask: AskWhere,
    timeout: Duration,
    detail: Detail,
    audit: AuditLog,
    task: String,
    side: Option<&'a mut dyn SideChannel>,
    /// Who started the task.
    origin: Origin,
    /// The name the user gave the phone that answers, for the log.
    device: String,
    /// The saved task that runs, if one does, and how many steps it has.
    saved: Option<(String, usize)>,
    /// The steps of it being done: first, last, and what they say.
    stretch: Option<(usize, usize, String)>,
    /// The step the run is at, and the most it may take.
    number: Option<(u32, u32)>,
    /// Set when the user ended the task with a button on the phone.
    stopped: Option<String>,
    /// The last prompt ran out of time with no answer on any channel.
    unanswered: bool,
}

impl<'a> ApprovalUi<'a> {
    /// Wraps `inner` for one task.
    pub fn new(inner: &'a mut dyn Ui, config: &ApprovalConfig, task: &str) -> Result<ApprovalUi<'a>> {
        let ntfy = if config.ask == AskWhere::Screen { None } else { Some(Ntfy::new(&config.ntfy)?) };
        Ok(ApprovalUi {
            inner,
            ntfy,
            ask: config.ask,
            timeout: Duration::from_secs(config.timeout_secs),
            detail: config.ntfy.detail,
            audit: AuditLog::anchored(audit_log_path(config)),
            task: task.to_string(),
            side: None,
            origin: Origin::Unknown,
            device: config.ntfy.device.trim().to_string(),
            saved: None,
            stretch: None,
            number: None,
            stopped: None,
            unanswered: false,
        })
    }

    /// Says who started the task. It is told with every prompt that
    /// leaves the Mac, and kept in the log.
    pub fn with_origin(mut self, origin: Origin) -> ApprovalUi<'a> {
        self.origin = origin;
        self
    }

    /// Lets prompts be answered through `side` as well. The first answer
    /// from any channel counts.
    pub fn with_side_channel(mut self, side: &'a mut dyn SideChannel) -> ApprovalUi<'a> {
        self.side = Some(side);
        self
    }

    /// Replaces the ntfy connection. For tests.
    pub fn with_ntfy(mut self, ntfy: Ntfy) -> ApprovalUi<'a> {
        self.ntfy = Some(ntfy);
        self
    }

    /// Puts the prompt to the configured channels and waits for an answer.
    /// The first answer from any of them counts, and it counts once: the
    /// other channels' prompts are taken down or told that it is over.
    /// `id` names the prompt, in the log and as the notification's
    /// sequence.
    fn resolve(&mut self, step: &Step, reason: Reason, logged: Option<&Head>, id: &str) -> Resolution {
        let phone = self.ntfy.as_ref().filter(|_| self.ask != AskWhere::Screen);
        let mut remote = None;
        if let Some(ntfy) = phone {
            let until = (chrono::Local::now()
                + chrono::Duration::seconds(i64::try_from(self.timeout.as_secs()).unwrap_or(i64::MAX / 2)))
            .format("%H:%M")
            .to_string();
            let valid = valid_for(self.timeout, Some(&until));
            let (title, text) = notice(&Asked {
                step,
                reason,
                detail: self.detail,
                task: &self.task,
                origin: &self.origin,
                saved: self.saved.as_ref(),
                stretch: self.stretch.as_ref(),
                number: self.number,
                valid: &valid,
                logged,
            });
            match ntfy.ask(&title, &text, self.timeout, &sequence_of(id)) {
                Ok(question) => {
                    remote = Some(question);
                    self.inner.report(&Report::Info(format!(
                        "waiting for approval on your phone (for {}; no answer declines)",
                        valid_for(self.timeout, None)
                    )));
                }
                Err(error) => self.inner.report(&Report::Info(format!(
                    "could not send the approval request to your phone: {error:#}"
                ))),
            }
        }
        let on_phone = remote.is_some();
        let deadline = Instant::now() + self.timeout;

        let winner = {
            // On the screen, where it is asked for, with a prompt that can be
            // taken down again: when another channel answers first, or when
            // nobody answers in time.
            let mut local =
                if self.ask == AskWhere::Remote { None } else { self.inner.begin_confirm(step, reason) };
            if local.is_none() && remote.is_none() && self.side.is_none() {
                drop(local);
                // The phone was the only channel and could not be reached:
                // nobody can say yes.
                if self.ask == AskWhere::Remote {
                    return Resolution::unanswered("not_delivered");
                }
                // This interface can only ask on the screen and wait.
                return Resolution::answered(self.inner.confirm(step, reason), "screen");
            }
            let winner = loop {
                match local.as_mut() {
                    Some(local) => {
                        if let Some(answer) = local.poll(Duration::from_millis(200)) {
                            break Winner::Screen(answer);
                        }
                    }
                    None => std::thread::sleep(Duration::from_millis(100)),
                }
                // The time is looked at before the phone: an answer that
                // comes in after the question ran out does not count.
                if Instant::now() >= deadline {
                    break Winner::Nobody;
                }
                if let Some(answer) = remote.as_mut().and_then(|question| question.poll()) {
                    break Winner::Phone(answer);
                }
                if let Some(answer) = self.side.as_mut().and_then(|side| side.poll()) {
                    break Winner::Side(answer);
                }
            };
            if !matches!(winner, Winner::Screen(_)) {
                if let Some(local) = local.as_mut() {
                    local.cancel();
                }
            }
            winner
        };
        // The question is closed on the phone's side whoever answered: its
        // code is heard no more.
        drop(remote);

        let verdict = |answer: bool| if answer { "allowed" } else { "declined" };
        let mut resolution = match winner {
            Winner::Screen(answer) => Resolution::answered(answer, "screen"),
            Winner::Phone(answer) => {
                self.inner.report(&Report::Info(format!("{} from your phone", verdict(answer.approved))));
                let mut resolution = Resolution::answered(answer.approved, "phone");
                // All that ntfy says of the reply: its message and when the
                // server took it in. The phone's name is the user's own.
                resolution.by = Some(json!({
                    "device": self.device,
                    "ntfy_message": answer.message_id,
                    "ntfy_time": answer.time.map(rfc3339_utc),
                }));
                resolution
            }
            Winner::Side(answer) => {
                let name = self.side.as_ref().map_or("side", |side| side.name());
                self.inner.report(&Report::Info(format!("{} by the {name}", verdict(answer))));
                let mut resolution = Resolution::answered(answer, name);
                resolution.by = self.side.as_mut().and_then(|side| side.who());
                resolution
            }
            Winner::Nobody => {
                self.unanswered = true;
                self.inner.report(&Report::Info("no answer in time; the action is declined".into()));
                Resolution::unanswered("timed_out")
            }
        };
        resolution.on_phone = on_phone;
        resolution
    }
}

/// The name a prompt's notification goes by on the ntfy server.
fn sequence_of(id: &str) -> String {
    format!("clawdive-{id}")
}

impl Ui for ApprovalUi<'_> {
    fn confirm(&mut self, step: &Step, reason: Reason) -> bool {
        let mut channels: Vec<&str> = match self.ask {
            AskWhere::Screen => vec!["screen"],
            AskWhere::Remote => vec!["phone"],
            AskWhere::Both => vec!["phone", "screen"],
        };
        if let Some(side) = &self.side {
            channels.push(side.name());
        }
        // The log comes first. A prompt that cannot be recorded is not
        // raised, and an approval that cannot be recorded does not count:
        // with the log on, nothing is approved off the record.
        let id = match random_hex(8) {
            Ok(id) => id,
            Err(error) => {
                self.inner.report(&Report::Info(format!("{error:#}; the action is declined")));
                return false;
            }
        };
        let logged = match self.audit.requested(
            &id,
            (&self.task, &self.origin),
            step,
            reason,
            &channels,
            self.timeout,
        ) {
            Ok(logged) => logged,
            Err(error) => {
                self.inner.report(&Report::Info(format!(
                    "the approval log could not be written, so the action is declined: {error:#}"
                )));
                return false;
            }
        };
        let started = Instant::now();
        let mut resolution = self.resolve(step, reason, logged.as_ref(), &id);
        let settled = match self.audit.settled(&id, &resolution, started.elapsed()) {
            Ok(settled) => settled,
            Err(error) => {
                self.inner.report(&Report::Info(format!(
                    "the approval log could not be written, so the action is declined: {error:#}"
                )));
                resolution.approved = false;
                resolution.outcome = "not_recorded";
                None
            }
        };
        // The phone is told how it ended, whoever answered: there the
        // question otherwise stands for ever with its two buttons. The
        // answer is in the log by now, and where the log stands goes along.
        if resolution.on_phone {
            if let Some(ntfy) = &self.ntfy {
                let (title, text, tag, priority) =
                    outcome_notice(&resolution, step, self.detail, self.timeout, settled.as_ref());
                let _ = ntfy.settle(&sequence_of(&id), &title, &text, tag, priority);
            }
        }
        resolution.approved
    }

    fn context(&mut self, context: &crate::ui::Context) {
        match context {
            crate::ui::Context::SavedTask { name, steps } => {
                self.saved = Some((name.clone(), *steps));
                self.stretch = None;
            }
            crate::ui::Context::SavedSteps { from, to, about } => {
                self.stretch = Some((*from, *to, about.clone()));
            }
        }
        self.inner.context(context);
    }

    fn ask(&mut self, question: &str) -> Option<String> {
        let Some(ntfy) = self.ntfy.as_ref().filter(|_| self.ask != AskWhere::Screen) else {
            return self.inner.ask(question);
        };
        // With little detail asked for, the question's words stay on the
        // Mac, and buttons under a question nobody can read would be worse
        // than none.
        if self.detail == Detail::Minimal {
            let _ = ntfy.notify("ClawDive has a question", "Open the Mac to read it.", "question");
            return self.inner.ask(question);
        }
        // Where somebody at the Mac is asked as well, the phone is only
        // told: a typed answer cannot come from a button, and the two
        // cannot be put side by side yet.
        if self.ask == AskWhere::Both && self.inner.has_someone_to_ask() {
            let _ = ntfy.notify("ClawDive has a question", question, "question");
            return self.inner.ask(question);
        }

        // Nobody at the Mac is asked: the phone gets the question with two
        // answers that need no typing, and the task waits for one of them
        // as long as it waits for an approval.
        let until = (chrono::Local::now()
            + chrono::Duration::seconds(i64::try_from(self.timeout.as_secs()).unwrap_or(i64::MAX / 2)))
        .format("%H:%M")
        .to_string();
        let handed_back = !self.inner.has_someone_to_ask();
        let text = question_notice(&AskedQuestion {
            question,
            task: &self.task,
            origin: &self.origin,
            number: self.number,
            valid: &valid_for(self.timeout, Some(&until)),
            handed_back,
        });
        let sequence = format!(
            "clawdive-q-{}",
            random_hex(6).unwrap_or_else(|_| chrono::Utc::now().timestamp().to_string())
        );
        let asked = ntfy.ask_with(
            "ClawDive has a question",
            &text,
            self.timeout,
            &sequence,
            QUESTION_BUTTONS,
            "question",
        );
        let mut remote = match asked {
            Ok(remote) => remote,
            Err(error) => {
                self.inner
                    .report(&Report::Info(format!("could not send the question to your phone: {error:#}")));
                return self.inner.ask(question);
            }
        };
        self.inner.report(&Report::Info(format!(
            "waiting for an answer to a question on your phone (for {})",
            valid_for(self.timeout, None)
        )));
        let deadline = Instant::now() + self.timeout;
        let answer = loop {
            std::thread::sleep(Duration::from_millis(200));
            // The time is looked at before the phone, as for an approval.
            if Instant::now() >= deadline {
                break None;
            }
            if let Some(answer) = remote.poll() {
                break Some(answer.approved);
            }
        };
        drop(remote);

        let shown = clip(question, 200);
        let spent = "The buttons of the question do nothing any more.";
        match answer {
            Some(true) => {
                self.inner.report(&Report::Info("answered on your phone: done, carry on".into()));
                let _ = ntfy.settle(
                    &sequence,
                    "Answered from your phone: done, carry on",
                    &format!("{shown}\n\n{spent}"),
                    "white_check_mark",
                    2,
                );
                Some(QUESTION_DONE.to_string())
            }
            Some(false) => {
                self.inner.report(&Report::Info("stopped from your phone".into()));
                let _ = ntfy.settle(
                    &sequence,
                    "Stopped from your phone",
                    &format!("{shown}\n\n{spent} The task ends."),
                    "octagonal_sign",
                    2,
                );
                self.stopped = Some("stopped by the user on their phone".into());
                None
            }
            None => {
                self.inner.report(&Report::Info("no answer to the question in time".into()));
                let next = if handed_back {
                    "The question goes back to the agent that started the task, and the task ends."
                } else {
                    "The question is asked at the Mac."
                };
                let _ = ntfy.settle(
                    &sequence,
                    &format!("Expired: nobody answered in {}", valid_for(self.timeout, None)),
                    &format!("{shown}\n\n{spent} {next}"),
                    "hourglass",
                    3,
                );
                self.inner.ask(question)
            }
        }
    }

    fn has_someone_to_ask(&self) -> bool {
        self.inner.has_someone_to_ask()
    }

    fn stopped(&mut self) -> Option<String> {
        self.stopped.take().or_else(|| self.inner.stopped())
    }

    fn unanswered(&mut self) -> bool {
        // Both are asked, so that neither keeps a note for a later prompt.
        let here = std::mem::take(&mut self.unanswered);
        self.inner.unanswered() || here
    }

    fn report(&mut self, report: &Report) {
        // Which step the run is at, for a prompt read away from the Mac.
        if let Report::Step { number, max, .. } = report {
            self.number = Some((*number, *max));
        }
        self.inner.report(report);
    }
}

/// Tells the phone how a task ended, if the configuration asks for that.
pub fn notify_finished(config: &ApprovalConfig, outcome: &Outcome) {
    if config.ask == AskWhere::Screen || !config.ntfy.notify_finished {
        return;
    }
    let Ok(ntfy) = Ntfy::new(&config.ntfy) else { return };
    let (title, text, tag) = match outcome {
        Outcome::Done { summary, .. } => ("ClawDive finished", summary.clone(), "white_check_mark"),
        Outcome::StepLimit { steps } => {
            ("ClawDive stopped", format!("It reached the limit of {steps} steps."), "warning")
        }
        Outcome::Stopped { reason, .. } => ("ClawDive stopped", reason.clone(), "octagonal_sign"),
        Outcome::Failed { error, .. } => ("ClawDive failed", error.clone(), "x"),
    };
    let text = if config.ntfy.detail == Detail::Minimal || text.is_empty() {
        "Open the Mac for details.".to_string()
    } else {
        text.chars().take(1500).collect()
    };
    let _ = ntfy.notify(title, &text, tag);
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawdive_core::action::{Button, ModelPoint};

    fn step(action: Action, note: Option<&str>) -> Step {
        Step {
            action,
            declared_consequential: false,
            note: note.map(str::to_string),
            lands_on: None,
            off_site: None,
            off_app: None,
            caution: None,
        }
    }

    #[test]
    fn answers_need_the_exact_code() {
        let code = "0123abcd";
        let line =
            |text: &str| json!({"id": "x", "time": 1, "event": "message", "message": text}).to_string();
        assert_eq!(find_answer(&line("allow 0123abcd"), code), Some(true));
        assert_eq!(find_answer(&line("deny 0123abcd"), code), Some(false));
        assert_eq!(find_answer(&line("  allow 0123abcd\n"), code), Some(true));
        // Wrong code, no code, extra text, wrong case: not an answer.
        for text in
            ["allow 0123abce", "allow", "allow 0123abcd please", "ALLOW 0123abcd", "yes", "allow0123abcd"]
        {
            assert_eq!(find_answer(&line(text), code), None, "{text}");
        }
        // Only real messages count, and junk lines are skipped.
        let open = json!({"event": "open", "message": "allow 0123abcd"}).to_string();
        assert_eq!(find_answer(&open, code), None);
        let mixed = format!("not json\n{}\n{}\n", line("allow ffff"), line("deny 0123abcd"));
        assert_eq!(find_answer(&mixed, code), Some(false));
        assert_eq!(find_answer("", code), None);
    }

    #[test]
    fn the_first_matching_answer_wins() {
        let line = |text: &str| json!({"event": "message", "message": text}).to_string();
        let both = format!("{}\n{}\n", line("deny abc"), line("allow abc"));
        assert_eq!(find_answer(&both, "abc"), Some(false));
    }

    #[test]
    fn full_text_names_the_action_and_minimal_text_does_not() {
        let typed = step(Action::Type { text: "my secret plan".into() }, Some("Draft the reply"));
        let full = approval_text(&typed, Reason::DeclaredByModel, Detail::Full);
        assert!(full.contains("my secret plan"));
        assert!(full.contains("the model marked this action as consequential"));
        assert!(full.contains("Draft the reply"));

        let minimal = approval_text(&typed, Reason::DeclaredByModel, Detail::Minimal);
        assert!(!minimal.contains("secret"));
        assert!(!minimal.contains("Draft"));
        assert_eq!(
            minimal,
            "ClawDive wants to do typing text.\n\nAsked because the model marked this action as consequential."
        );

        let click =
            step(Action::Click { at: ModelPoint { x: 1, y: 2 }, button: Button::Left, count: 1 }, None);
        assert!(approval_text(&click, Reason::EveryAction, Detail::Minimal).contains("a click"));
    }

    #[test]
    fn timestamps() {
        assert_eq!(rfc3339_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339_utc(1_700_000_000), "2023-11-14T22:13:20Z");
        // A leap day, and the last second of a year.
        assert_eq!(rfc3339_utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339_utc(1_735_689_599), "2024-12-31T23:59:59Z");
        assert_eq!(rfc3339_utc(-1), "1969-12-31T23:59:59Z");
    }

    #[cfg(unix)]
    #[test]
    fn the_log_is_chained_and_a_change_to_it_shows() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("approvals.jsonl");
        let log = AuditLog::anchored_in(Some(path.clone()), crate::secrets::tests::stand_in(folder.path()));
        for task in ["first", "second", "third"] {
            log.task_started(task, "do the thing", "mcp", &json!({"name": "tester"}), None).unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        // Still one JSON object per line, now numbered and chained.
        for (index, line) in text.lines().enumerate() {
            let record: Value = serde_json::from_str(line).unwrap();
            assert_eq!(record["seq"], index as u64 + 1);
            assert_eq!(record["chain"].as_str().unwrap().len(), 64);
        }
        let anchor = log.anchor().expect("the head is kept in the keychain");
        assert_eq!(anchor.seq, 3);
        let (lines, sound) = verify_log(&text, Some(&anchor), None);
        assert!(sound, "{lines:?}");
        assert!(lines[0].starts_with("chain: intact, 3 entries"), "{lines:?}");
        assert!(
            lines.iter().any(|line| line == "Keychain: the log ends where it says, at entry 3"),
            "{lines:?}"
        );

        // An entry changed in the middle.
        let changed = text.replacen("\"task_id\":\"second\"", "\"task_id\":\"harmless\"", 1);
        let (lines, sound) = verify_log(&changed, Some(&anchor), None);
        assert!(!sound);
        assert!(lines[0].starts_with("chain: BROKEN"), "{lines:?}");

        // The last entry cut off: the chain that is left is sound, and
        // the keychain shows that there was more.
        let cut: String = text.lines().take(2).map(|line| format!("{line}\n")).collect();
        let (lines, sound) = verify_log(&cut, Some(&anchor), None);
        assert!(!sound);
        assert!(lines[0].starts_with("chain: intact"), "{lines:?}");
        assert!(
            lines.iter().any(|line| line.contains("MISSING") && line.contains("1 entry before that")),
            "{lines:?}"
        );
        // Without an anchor that cannot be told, and the report says so.
        let (lines, sound) = verify_log(&cut, None, None);
        assert!(sound);
        assert!(lines.iter().any(|line| line.contains("would not show here")), "{lines:?}");

        // What a phone notification shows is checked the same way.
        let second = auditchain::verify(&cut).head.unwrap();
        let shown = Head { seq: 2, chain: second.short().to_string() };
        let (lines, sound) = verify_log(&text, Some(&anchor), Some(&shown));
        assert!(
            sound && lines.iter().any(|line| line == "given: entry 2 is in the log with that hash"),
            "{lines:?}"
        );
        let wrong = Head { seq: 2, chain: "0123456789ab".into() };
        assert!(!verify_log(&text, Some(&anchor), Some(&wrong)).1);
    }

    #[test]
    fn a_log_begun_before_the_chain_goes_on_chained() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("approvals.jsonl");
        // Two lines as an earlier version wrote them, the second cut short
        // by a crash, with no line break at its end.
        std::fs::write(&path, "{\"event\":\"requested\",\"id\":\"old\"}\n{\"event\":\"appro").unwrap();
        let log = AuditLog::new(Some(path.clone()));
        log.task_started("new", "do the thing", "mcp", &json!({}), None).unwrap();
        log.task_started("newer", "do the thing", "mcp", &json!({}), None).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 4);
        let report = auditchain::verify(&text);
        assert!(report.intact(), "{report:?}");
        assert_eq!((report.entries, report.earlier_lines), (2, 2));
        // The old prompts are still read.
        assert_eq!(read_audit_log(&text).len(), 1);
        // And a change to an old line now shows.
        assert!(!auditchain::verify(&text.replacen("old", "new", 1)).intact());
    }

    #[test]
    fn the_log_pairs_each_prompt_with_its_outcome() {
        let text = concat!(
            r#"{"event":"requested","id":"a1","at":"2026-12-19T08:00:00Z","task":"send mail","action":"press cmd+return","reason":"r1","asked_on":["phone","screen"],"timeout_secs":300}"#,
            "\n",
            r#"{"event":"requested","id":"b2","at":"2026-12-19T08:05:00Z","task":"tidy","action":"press cmd+delete","reason":"r2","asked_on":["phone"],"timeout_secs":300}"#,
            "\n",
            "not json\n",
            r#"{"event":"approved","id":"a1","at":"2026-12-19T08:00:02Z","answered_on":"phone","waited_ms":1800}"#,
            "\n",
            r#"{"event":"timed_out","id":"b2","at":"2026-12-19T08:10:00Z","answered_on":null,"waited_ms":300000}"#,
            "\n",
            r#"{"event":"requested","id":"c3","at":"2026-12-19T09:00:00Z","task":"t","action":"click at (1, 2)","reason":"r3","asked_on":["screen"],"timeout_secs":300}"#,
            "\n",
            r#"{"event":"approved","id":"zz","at":"2026-12-19T09:00:01Z","answered_on":"screen","waited_ms":5}"#,
            "\n",
        );
        let entries = read_audit_log(text);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].outcome, "approved");
        assert_eq!(entries[0].answered_on.as_deref(), Some("phone"));
        assert_eq!(entries[0].waited_ms, Some(1800));
        assert_eq!(entries[0].asked_on, vec!["phone", "screen"]);
        assert_eq!(entries[1].outcome, "timed_out");
        assert_eq!(entries[1].answered_on, None);
        // Raised but never settled, and an outcome for an unknown id is ignored.
        assert_eq!(entries[2].outcome, "unsettled");

        assert_eq!(
            audit_line(&entries[0]),
            "2026-12-19T08:00:00Z  approved      phone     1.8s  press cmd+return  (r1)"
        );
        assert_eq!(
            audit_line(&entries[2]),
            "2026-12-19T09:00:00Z  unsettled     -            -  click at (1, 2)  (r3)"
        );
    }

    #[test]
    fn topics_and_codes_are_random_and_well_formed() {
        let a = new_topic().unwrap();
        let b = new_topic().unwrap();
        assert_ne!(a, b);
        assert!(crate::config::is_topic_name(&a));
        assert!(a.len() >= crate::config::MIN_SECRET_TOPIC);
        let code = random_hex(16).unwrap();
        assert_eq!(code.len(), 32);
        assert!(code.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn a_question_is_answered_once() {
        // Two replies with the question's code arrive, an allow and then a
        // deny: a second tap, or the first one sent again by somebody who
        // read the topic. The first settles it. After that the question
        // hears nothing, whatever is sent.
        let (lines, receiver) = mpsc::channel::<String>();
        let closed = Arc::new(AtomicBool::new(false));
        let mut question = RemoteQuestion {
            code: "0123abcd".into(),
            window: None,
            receiver,
            closed: closed.clone(),
            answered: false,
        };
        let reply =
            |text: &str| json!({"id": "r1", "time": 50, "event": "message", "message": text}).to_string();
        assert_eq!(question.poll(), None);
        lines.send(reply("allow 0123abcd")).unwrap();
        lines.send(reply("deny 0123abcd")).unwrap();
        let first = question.poll().unwrap();
        assert!(first.approved);
        assert_eq!((first.message_id.as_deref(), first.time), (Some("r1"), Some(50)));
        // The listener is told to stop, and nothing more is taken.
        assert!(closed.load(Ordering::Relaxed));
        assert_eq!(question.poll(), None);
        lines.send(reply("allow 0123abcd")).unwrap();
        assert_eq!(question.poll(), None);
    }

    #[test]
    fn a_reply_counts_only_within_the_questions_time() {
        let reply = |time: i64| {
            json!({"id": "r", "time": time, "event": "message", "message": "allow c0de"}).to_string()
        };
        let window = Some(Window { from: 98, until: 402 });
        for time in [98, 100, 402] {
            assert!(find_reply(&reply(time), "c0de", window).is_some_and(|answer| answer.approved), "{time}");
        }
        // Before the question was put, and after it ran out.
        for time in [0, 97, 403, 90_000] {
            assert_eq!(find_reply(&reply(time), "c0de", window), None, "{time}");
        }
        // A later reply inside the span still counts when an earlier one
        // was outside it.
        let both = format!("{}\n{}", reply(5), reply(120));
        assert_eq!(find_reply(&both, "c0de", window).and_then(|answer| answer.time), Some(120));
        // Another question's code is no answer, whenever it comes.
        assert_eq!(find_reply(&reply(120), "other", window), None);
    }

    #[test]
    fn a_prompt_says_what_a_yes_brings_about() {
        use clawdive_core::action::OffApp;
        use clawdive_core::apps::Right;
        let click =
            step(Action::Click { at: ModelPoint { x: 1, y: 2 }, button: Button::Left, count: 1 }, None);
        // Every reason has its own sentence, and none is empty.
        for reason in [
            Reason::DeclaredByModel,
            Reason::DeleteShortcut,
            Reason::SendShortcut,
            Reason::SessionShortcut,
            Reason::ShellCommand,
            Reason::LineBreak,
            Reason::EveryAction,
            Reason::Command,
            Reason::Control,
            Reason::Site,
            Reason::App,
            Reason::Credential,
            Reason::Private,
        ] {
            let said = consequence(&click, reason, true);
            assert!(said.len() > 20 && said.ends_with('.'), "{reason:?}: {said}");
        }
        // An app or a site that is asked about is named, and how far the
        // yes goes: for the rest of the task.
        let mut in_notes = click.clone();
        in_notes.off_app = Some(OffApp {
            name: "Notes".into(),
            id: String::new(),
            needs: Right::Full,
            listed: Some(Right::Read),
        });
        let said = consequence(&in_notes, Reason::App, true);
        assert!(
            said.contains("may use Notes for the rest of this task, typing and changing things included"),
            "{said}"
        );
        let mut on_site = click.clone();
        on_site.off_site = Some("example.com".into());
        assert!(consequence(&on_site, Reason::Site, true)
            .contains("may use example.com for the rest of this task"));
        // With little detail, neither is named.
        assert!(!consequence(&in_notes, Reason::App, false).contains("Notes"));
        assert!(!consequence(&on_site, Reason::Site, false).contains("example.com"));
    }

    #[test]
    fn the_end_of_a_question_is_told_by_who_answered() {
        let typed = step(Action::Type { text: "hi".into() }, None);
        let told = |resolution: &Resolution| {
            outcome_notice(resolution, &typed, Detail::Full, Duration::from_secs(300), None)
        };
        let (title, text, _, priority) = told(&Resolution::answered(true, "phone"));
        assert_eq!((title.as_str(), priority), ("Allowed from your phone", 2));
        assert!(
            text.starts_with("type \"hi\"\n\nThe buttons of the question do nothing any more."),
            "{text}"
        );
        assert_eq!(told(&Resolution::answered(false, "screen")).0, "Declined on the Mac");
        let (title, _, tag, priority) = told(&Resolution::answered(true, "agent"));
        assert_eq!(title, "Allowed by the agent that started the task, not by you");
        assert_eq!((tag, priority), ("warning", 4));
        assert_eq!(
            told(&Resolution::unanswered("timed_out")).0,
            "Expired and declined: nobody answered in 5 min"
        );
        // Where the log stood goes along, for the phone to keep.
        let head = Head { seq: 59, chain: "abcdef0123456789".into() };
        let (_, text, _, _) = outcome_notice(
            &Resolution::answered(true, "phone"),
            &typed,
            Detail::Full,
            Duration::from_secs(300),
            Some(&head),
        );
        assert!(text.ends_with("Log entry 59:abcdef012345"), "{text}");
        assert_eq!(valid_for(Duration::from_secs(45), None), "45 s");
        assert_eq!(valid_for(Duration::from_secs(300), Some("22:41")), "5 min, until 22:41");
    }

    #[test]
    fn the_log_says_who_answered_as_far_as_it_is_known() {
        let text = [
            json!({"event": "requested", "id": "a", "at": "t1", "action": "press return", "reason": "r", "task": "x"}),
            json!({"event": "approved", "id": "a", "answered_on": "phone", "waited_ms": 4200,
                   "answered_by": {"device": "Sam's iPhone", "ntfy_message": "m9", "ntfy_time": "t2"}}),
            json!({"event": "requested", "id": "b", "at": "t3", "action": "press return", "reason": "r", "task": "x"}),
            json!({"event": "declined", "id": "b", "answered_on": "agent", "waited_ms": 900,
                   "answered_by": {"client": "OpenClaw 2026.12.4", "remote": "127.0.0.1:53122"}}),
            json!({"event": "requested", "id": "c", "at": "t4", "action": "press return", "reason": "r", "task": "x"}),
            json!({"event": "approved", "id": "c", "answered_on": "screen", "waited_ms": 100, "answered_by": null}),
        ]
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
        let entries = read_audit_log(&text);
        assert_eq!(entries[0].answered_by.as_deref(), Some("Sam's iPhone, ntfy message m9"));
        assert_eq!(entries[1].answered_by.as_deref(), Some("OpenClaw 2026.12.4, from 127.0.0.1:53122"));
        assert_eq!(entries[2].answered_by, None);
        assert!(
            audit_line(&entries[0]).ends_with("[Sam's iPhone, ntfy message m9]"),
            "{}",
            audit_line(&entries[0])
        );
        assert!(!audit_line(&entries[2]).contains('['));
    }
}
