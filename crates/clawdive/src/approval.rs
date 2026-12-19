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
use crate::config::{ApprovalConfig, AskWhere, Detail, NtfyConfig};
use crate::llm::http::{join_url, key_from_env, JsonClient};
use crate::ui::{Report, Ui};
use anyhow::{anyhow, Context, Result};
use clawdive_core::action::{Action, Step};
use clawdive_core::policy::Reason;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// How long to wait before listening again after the connection to the
/// reply topic closes or fails. Public ntfy servers limit how often a client
/// may connect, so this must not be short.
const RECONNECT_AFTER: Duration = Duration::from_secs(10);

/// Random bytes as lowercase hex.
fn random_hex(bytes: usize) -> Result<String> {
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
        Action::Wait { .. } => "a wait",
        Action::Ask { .. } => "a question",
        Action::Done { .. } => "finishing",
    }
}

/// The text of an approval notification.
pub fn approval_text(step: &Step, reason: Reason, detail: Detail) -> String {
    match detail {
        Detail::Full => {
            let note =
                step.note.as_deref().map(|note| format!("\n\nThe model says: {note}")).unwrap_or_default();
            format!("{}\n\nAsked because {reason}.{note}", step.action.describe())
        }
        Detail::Minimal => {
            format!("ClawDive wants to do {}.\n\nAsked because {reason}.", kind_of(&step.action))
        }
    }
}

/// Reads the reply topic's messages and returns the answer carried by the
/// first one that has this question's code. Everything else is ignored:
/// other questions' answers, stray messages, and anything malformed.
pub fn find_answer(replies: &str, code: &str) -> Option<bool> {
    let allow = format!("allow {code}");
    let deny = format!("deny {code}");
    replies.lines().find_map(|line| {
        let message: Value = serde_json::from_str(line).ok()?;
        if message.get("event").and_then(Value::as_str) != Some("message") {
            return None;
        }
        let text = message.get("message").and_then(Value::as_str)?.trim();
        if text == allow {
            Some(true)
        } else if text == deny {
            Some(false)
        } else {
            None
        }
    })
}

/// A connection to an ntfy server.
pub struct Ntfy {
    server: String,
    topic: String,
    reply_topic: String,
    token: Option<String>,
    client: Arc<JsonClient>,
    reconnect_after: Duration,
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

    fn publish(&self, mut message: Value) -> Result<Value> {
        message["topic"] = json!(self.topic);
        // ntfy takes a JSON message at the server's root, not the topic's URL.
        let url = format!("{}/", self.server);
        Ok(self.client.post(&url, &self.headers(), &message)?)
    }

    /// Sends a plain notification.
    pub fn notify(&self, title: &str, text: &str, tag: &str) -> Result<()> {
        self.publish(json!({"title": title, "message": text, "priority": 3, "tags": [tag]}))?;
        Ok(())
    }

    /// Sends a question with Allow and Deny buttons and returns a handle to
    /// wait for the answer on. The question stays open for `open_for`.
    pub fn ask(&self, title: &str, text: &str, open_for: Duration) -> Result<RemoteQuestion> {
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
        let sent = self.publish(json!({
            "title": title,
            "message": text,
            "priority": 4,
            "tags": ["warning"],
            "actions": [button("Allow", "allow"), button("Deny", "deny")],
        }))?;
        // Replies are read from just before the question was accepted, by the
        // server's own clock, so one that arrives before the listener
        // connects is not missed.
        let since = sent
            .get("time")
            .and_then(Value::as_i64)
            .map_or_else(|| "1m".to_string(), |time| (time - 2).max(0).to_string());
        let url = format!("{reply_url}/json?since={since}");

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
        Ok(RemoteQuestion { code, receiver, closed })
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
pub struct RemoteQuestion {
    code: String,
    receiver: mpsc::Receiver<String>,
    closed: Arc<AtomicBool>,
}

impl RemoteQuestion {
    /// Returns the answer if one has arrived. `None` while there is none. A
    /// lost connection can only delay an approval, never grant one.
    pub fn poll(&mut self) -> Option<bool> {
        while let Ok(line) = self.receiver.try_recv() {
            if let Some(answer) = find_answer(&line, &self.code) {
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

/// How a question put to the screen and the phone at once was settled.
enum Race {
    /// Answered on the screen.
    Screen(bool),
    /// Answered on the phone.
    Phone(bool),
    /// Nobody answered in time.
    TimedOut,
    /// The screen's prompt cannot be raced; wait for the phone alone.
    PhoneOnly,
}

/// A user interface that also, or only, asks for approval on the phone.
/// Everything else goes to the interface it wraps.
pub struct ApprovalUi<'a> {
    inner: &'a mut dyn Ui,
    ntfy: Ntfy,
    ask: AskWhere,
    timeout: Duration,
    detail: Detail,
}

impl<'a> ApprovalUi<'a> {
    /// Wraps `inner`. `config.ask` must not be `screen`; for that, use
    /// `inner` as it is.
    pub fn new(inner: &'a mut dyn Ui, config: &ApprovalConfig) -> Result<ApprovalUi<'a>> {
        Ok(ApprovalUi {
            inner,
            ntfy: Ntfy::new(&config.ntfy)?,
            ask: config.ask,
            timeout: Duration::from_secs(config.timeout_secs),
            detail: config.ntfy.detail,
        })
    }

    /// Replaces the ntfy connection. For tests.
    pub fn with_ntfy(mut self, ntfy: Ntfy) -> ApprovalUi<'a> {
        self.ntfy = ntfy;
        self
    }
}

impl Ui for ApprovalUi<'_> {
    fn confirm(&mut self, step: &Step, reason: Reason) -> bool {
        if self.ask == AskWhere::Screen {
            return self.inner.confirm(step, reason);
        }
        let text = approval_text(step, reason, self.detail);
        let mut remote = match self.ntfy.ask("ClawDive: allow this action?", &text, self.timeout) {
            Ok(remote) => remote,
            Err(error) => {
                self.inner.report(&Report::Info(format!(
                    "could not send the approval request to your phone: {error:#}"
                )));
                // With the screen as a second channel the question can still
                // be asked there. Without it, nobody can say yes.
                return self.ask == AskWhere::Both && self.inner.confirm(step, reason);
            }
        };
        let minutes = self.timeout.as_secs().div_ceil(60);
        self.inner.report(&Report::Info(format!(
            "waiting for approval on your phone (up to {minutes} min; no answer declines)"
        )));
        let deadline = Instant::now() + self.timeout;

        // On the screen as well, if this interface's prompt can be taken
        // down again. The first answer counts.
        let race = if self.ask == AskWhere::Both {
            match self.inner.begin_confirm(step, reason) {
                Some(mut local) => loop {
                    if let Some(answer) = local.poll(Duration::from_millis(200)) {
                        break Race::Screen(answer);
                    }
                    if let Some(answer) = remote.poll() {
                        local.cancel();
                        break Race::Phone(answer);
                    }
                    if Instant::now() >= deadline {
                        local.cancel();
                        break Race::TimedOut;
                    }
                },
                None => Race::PhoneOnly,
            }
        } else {
            Race::PhoneOnly
        };

        let answer = match race {
            Race::Screen(answer) => {
                // Tell the phone, so a stale notification is not acted on.
                let _ = self.ntfy.notify(
                    "ClawDive: answered on the Mac",
                    if answer { "The action was allowed." } else { "The action was declined." },
                    "information_source",
                );
                return answer;
            }
            Race::Phone(answer) => answer,
            Race::TimedOut => {
                self.inner.report(&Report::Info("no answer in time; the action is declined".into()));
                return false;
            }
            Race::PhoneOnly => loop {
                if let Some(answer) = remote.poll() {
                    break answer;
                }
                if Instant::now() >= deadline {
                    self.inner.report(&Report::Info("no answer in time; the action is declined".into()));
                    return false;
                }
                std::thread::sleep(Duration::from_millis(100));
            },
        };
        let verdict = if answer { "allowed" } else { "declined" };
        self.inner.report(&Report::Info(format!("{verdict} from your phone")));
        answer
    }

    fn ask(&mut self, question: &str) -> Option<String> {
        if self.ask != AskWhere::Screen {
            // ntfy buttons cannot carry a typed answer, so the question can
            // only be announced; it is answered at the Mac or not at all.
            let _ = self.ntfy.notify("ClawDive has a question", question, "question");
        }
        self.inner.ask(question)
    }

    fn report(&mut self, report: &Report) {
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
        Step { action, declared_consequential: false, note: note.map(str::to_string) }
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
}
