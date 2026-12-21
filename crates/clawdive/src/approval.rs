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
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long to wait before listening again after the connection to the
/// reply topic closes or fails. Public ntfy servers limit how often a client
/// may connect, so this must not be short.
const RECONNECT_AFTER: Duration = Duration::from_secs(10);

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
        Action::UseScreen { .. } => "moving to the screen",
        Action::Send { .. } => "sending something the privacy check did not clear",
    }
}

/// The text of an approval notification.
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
        use std::io::Read;
        let Some(path) = &self.path else { return Ok(None) };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.create(true).read(true).append(true);
        #[cfg(unix)]
        {
            // The log quotes actions, text to be typed included.
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path).with_context(|| format!("opening {}", path.display()))?;
        // One writer at a time: an entry follows on the one before it, so
        // two written at once would both follow on the same one.
        file.lock().with_context(|| format!("locking {}", path.display()))?;
        let mut so_far = String::new();
        file.read_to_string(&mut so_far).with_context(|| format!("reading {}", path.display()))?;
        if !so_far.is_empty() && !so_far.ends_with('\n') {
            // A line cut short by a crash. It stays, on a line of its own.
            file.write_all(b"\n").with_context(|| format!("writing {}", path.display()))?;
            so_far.push('\n');
        }
        let (previous, seq) = auditchain::next_after(&so_far);
        let mut record = record.clone();
        if let Some(fields) = record.as_object_mut() {
            fields.insert("seq".into(), json!(seq));
        }
        let body = record.to_string();
        let chain = auditchain::link(&previous, &body);
        let line =
            auditchain::seal(&body, &chain).context("an entry of the approval log is not an object")?;
        writeln!(file, "{line}").with_context(|| format!("writing {}", path.display()))?;
        file.sync_data().with_context(|| format!("saving {}", path.display()))?;
        drop(file);
        let head = Head { seq, chain };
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
    pub fn task_started(&self, task_id: &str, task: &str, origin: &str, client: &Value) -> Result<()> {
        self.append_only(&json!({
            "event": "task_started",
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
        task: &str,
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
            // What the prompt on the screen showed.
            "action": step.describe_for_approval(crate::ui::PROMPT_TEXT_CHARS),
            "reason": reason.to_string(),
            "note": step.note,
            "asked_on": channels,
            "timeout_secs": wait.as_secs(),
        }))
    }

    /// Records how a prompt was settled.
    fn settled(&self, id: &str, resolution: &Resolution, waited: Duration) -> Result<()> {
        self.append_only(&json!({
            "event": resolution.outcome,
            "id": id,
            "at": now_rfc3339(),
            "answered_on": resolution.channel,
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
    /// `screen` or `phone`, if somebody answered.
    pub answered_on: Option<String>,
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
            entry.waited_ms = record.get("waited_ms").and_then(Value::as_u64);
        }
    }
    entries.into_iter().map(|(_, entry)| entry).collect()
}

/// One line of `clawdive approval log`.
pub fn audit_line(entry: &AuditEntry) -> String {
    let channel = entry.answered_on.as_deref().unwrap_or("-");
    let waited = entry.waited_ms.map_or_else(|| "-".to_string(), |ms| format!("{:.1}s", ms as f64 / 1000.0));
    format!(
        "{}  {:<13} {:<6} {:>7}  {}  ({})",
        entry.requested_at, entry.outcome, channel, waited, entry.action, entry.reason
    )
}

/// How a prompt was settled.
struct Resolution {
    approved: bool,
    /// `approved`, `declined`, `timed_out` or `not_delivered`.
    outcome: &'static str,
    /// Where the answer came from.
    channel: Option<&'static str>,
}

impl Resolution {
    fn answered(approved: bool, channel: &'static str) -> Resolution {
        Resolution {
            approved,
            outcome: if approved { "approved" } else { "declined" },
            channel: Some(channel),
        }
    }

    fn unanswered(outcome: &'static str) -> Resolution {
        Resolution { approved: false, outcome, channel: None }
    }
}

/// Who answered a prompt first.
enum Winner {
    Screen(bool),
    Phone(bool),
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
        })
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
    /// The first answer from any of them counts.
    fn resolve(&mut self, step: &Step, reason: Reason, logged: Option<&Head>) -> Resolution {
        let phone = self.ntfy.as_ref().filter(|_| self.ask != AskWhere::Screen);
        let mut remote = None;
        if let Some(ntfy) = phone {
            let mut text = approval_text(step, reason, self.detail);
            if let Some(head) = logged {
                // The phone keeps what the Mac cannot rewrite: where the
                // log stood when this was asked.
                text.push_str(&format!("\n\nLog entry {}:{}", head.seq, head.short()));
            }
            match ntfy.ask("ClawDive: allow this action?", &text, self.timeout) {
                Ok(question) => {
                    remote = Some(question);
                    let minutes = self.timeout.as_secs().div_ceil(60);
                    self.inner.report(&Report::Info(format!(
                        "waiting for approval on your phone (up to {minutes} min; no answer declines)"
                    )));
                }
                Err(error) => self.inner.report(&Report::Info(format!(
                    "could not send the approval request to your phone: {error:#}"
                ))),
            }
        }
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
                if let Some(answer) = remote.as_mut().and_then(|question| question.poll()) {
                    break Winner::Phone(answer);
                }
                if let Some(answer) = self.side.as_mut().and_then(|side| side.poll()) {
                    break Winner::Side(answer);
                }
                if Instant::now() >= deadline {
                    break Winner::Nobody;
                }
            };
            if !matches!(winner, Winner::Screen(_)) {
                if let Some(local) = local.as_mut() {
                    local.cancel();
                }
            }
            winner
        };

        // Tell the phone when the answer came from elsewhere: a stale
        // notification is then not acted on, and the owner sees it when the
        // agent answered in their place.
        if let Some(ntfy) = phone.filter(|_| remote.is_some()) {
            let outcome =
                |answer: bool| if answer { "The action was allowed" } else { "The action was declined" };
            match winner {
                Winner::Screen(answer) => {
                    let text = format!("{}.", outcome(answer));
                    let _ = ntfy.notify("ClawDive: answered on the Mac", &text, "information_source");
                }
                Winner::Side(answer) => {
                    let text = format!("{} by the agent that started the task, not by you.", outcome(answer));
                    let _ = ntfy.notify("ClawDive: answered by the agent", &text, "warning");
                }
                Winner::Phone(_) | Winner::Nobody => {}
            }
        }
        let verdict = |answer: bool| if answer { "allowed" } else { "declined" };
        match winner {
            Winner::Screen(answer) => Resolution::answered(answer, "screen"),
            Winner::Phone(answer) => {
                self.inner.report(&Report::Info(format!("{} from your phone", verdict(answer))));
                Resolution::answered(answer, "phone")
            }
            Winner::Side(answer) => {
                let name = self.side.as_ref().map_or("side", |side| side.name());
                self.inner.report(&Report::Info(format!("{} by the {name}", verdict(answer))));
                Resolution::answered(answer, name)
            }
            Winner::Nobody => {
                self.inner.report(&Report::Info("no answer in time; the action is declined".into()));
                Resolution::unanswered("timed_out")
            }
        }
    }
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
        let logged = match self.audit.requested(&id, &self.task, step, reason, &channels, self.timeout) {
            Ok(logged) => logged,
            Err(error) => {
                self.inner.report(&Report::Info(format!(
                    "the approval log could not be written, so the action is declined: {error:#}"
                )));
                return false;
            }
        };
        let started = Instant::now();
        let resolution = self.resolve(step, reason, logged.as_ref());
        if let Err(error) = self.audit.settled(&id, &resolution, started.elapsed()) {
            self.inner.report(&Report::Info(format!(
                "the approval log could not be written, so the action is declined: {error:#}"
            )));
            return false;
        }
        resolution.approved
    }

    fn ask(&mut self, question: &str) -> Option<String> {
        if let Some(ntfy) = &self.ntfy {
            // ntfy buttons cannot carry a typed answer, so the question can
            // only be announced; it is answered at the Mac or not at all.
            let _ = ntfy.notify("ClawDive has a question", question, "question");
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
        Step {
            action,
            declared_consequential: false,
            note: note.map(str::to_string),
            lands_on: None,
            off_site: None,
            off_app: None,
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
            log.task_started(task, "do the thing", "mcp", &json!({"name": "tester"})).unwrap();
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
        log.task_started("new", "do the thing", "mcp", &json!({})).unwrap();
        log.task_started("newer", "do the thing", "mcp", &json!({})).unwrap();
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
}
