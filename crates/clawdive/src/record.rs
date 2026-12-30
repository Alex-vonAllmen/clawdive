//! The task record: what each task did, written down as it happens.
//!
//! The approval log says what the user was asked and what they answered.
//! It does not say what else a task did. This does: every model call,
//! every action and its result, what was read and what was kept back, as
//! structured events, one file per task.
//!
//! The shape follows AgentTrace (AlSayyad, Huang and Pal, 2026): every
//! event has the same envelope, and belongs to one of three surfaces.
//!
//! ```text
//! {"id":"…","at":"2026-12-21T19:36:02.123Z","surface":"operational",
//!  "trace":"…","span":"…","event":"action","level":"info",
//!  "body":{"step":2,"action":"press cmd+s"},"seq":7,"chain":"9f2c…"}
//! ```
//!
//! * **operational**: what the agent did and what came of it;
//! * **cognitive**: what a model was asked and what it answered;
//! * **contextual**: what was read from outside the agent, a screenshot,
//!   a window, a tool's output.
//!
//! `trace` is the task and `span` a step of it, in the sizes OpenTelemetry
//! uses, so the record can be turned into spans by whoever wants that.
//! Nothing here sends it anywhere.
//!
//! Three things the paper leaves open are settled here:
//!
//! * **A change shows.** Every event is chained to the one before it, as
//!   in the approval log ([`crate::auditchain`]). When a task ends, the
//!   last entry of its file is written into an index, which is chained
//!   too and whose own last entry is kept in the Keychain.
//! * **What is private stays out by default.** At the usual detail an
//!   event says that a screenshot was sent, how large it was and what its
//!   hash is, not what it showed; that a tool printed so many characters,
//!   not which. `detail = "full"` records the content. A password from
//!   the credential store is in neither: no model and no event gets it.
//! * **A task that must have a record does not run without one.** Where
//!   the user requires it, a record that cannot be written stops the task.
//!
//! It is the engine's own account of itself, in files of the user's own.
//! Someone with the user's account who knows how this works can rewrite
//! the files and the Keychain item together.

use crate::auditchain::{self, Against, Head};
use crate::config::{RecordConfig, RecordDetail};
use crate::secrets::Keychain;
use crate::ui::{PendingConfirm, Report, Ui};
use anyhow::{anyhow, Context, Result};
use clawdive_core::action::Step;
use clawdive_core::policy::Reason;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The name the index's head is kept under in the Keychain.
pub const ANCHOR_NAME: &str = "CLAWDIVE_TASK_RECORD_HEAD";
/// The file that lists the tasks and seals each one's record.
pub const INDEX: &str = "index.jsonl";
/// The most of a result or a status line that goes into an event.
const TEXT_CHARS: usize = 300;

/// Where an event belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// What the agent did and what came of it.
    Operational,
    /// What a model was asked and what it answered.
    Cognitive,
    /// What was read from outside the agent.
    Contextual,
}

impl Surface {
    fn name(self) -> &'static str {
        match self {
            Surface::Operational => "operational",
            Surface::Cognitive => "cognitive",
            Surface::Contextual => "contextual",
        }
    }
}

/// Where the record is kept, or `None` if it is turned off.
///
/// `CLAWDIVE_RECORD` overrides the configuration: `off` turns the record
/// off, anything else is the folder.
pub fn record_dir(config: &RecordConfig) -> Option<PathBuf> {
    let from_env = std::env::var("CLAWDIVE_RECORD").ok().filter(|value| !value.trim().is_empty());
    if from_env.is_none() && !config.enabled {
        return None;
    }
    let setting = from_env.unwrap_or_else(|| config.path.clone());
    let setting = setting.trim();
    if setting == "off" {
        return None;
    }
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty()).map(PathBuf::from);
    if !setting.is_empty() {
        return Some(match (setting.strip_prefix("~/"), &home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(setting),
        });
    }
    let home = home?;
    if cfg!(target_os = "macos") {
        return Some(home.join("Library/Logs/ClawDive/record"));
    }
    let state = std::env::var_os("XDG_STATE_HOME")
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| home.join(".local/state"), PathBuf::from);
    Some(state.join("clawdive/record"))
}

fn now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

fn random(bytes: usize) -> Result<Vec<u8>> {
    let mut buffer = vec![0u8; bytes];
    getrandom::getrandom(&mut buffer).map_err(|error| anyhow!("no source of randomness: {error}"))?;
    Ok(buffer)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A random UUID, version 4.
fn uuid() -> Result<String> {
    let mut bytes = random(16)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = hex(&bytes);
    Ok(format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]))
}

/// Text cut to what an event holds of it.
pub fn cut(text: &str, chars: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= chars {
        return text.to_string();
    }
    let mut short: String = text.chars().take(chars).collect();
    short.push('…');
    short
}

/// The SHA-256 of some bytes, as events name what they do not hold.
pub fn fingerprint(bytes: &[u8]) -> String {
    format!("sha256:{}", auditchain::hash(bytes))
}

/// The open file of a task that is running, and where its chain stands.
struct Writer {
    file: std::fs::File,
    path: PathBuf,
    previous: String,
    seq: u64,
}

impl Writer {
    fn append(&mut self, mut event: Value) -> Result<()> {
        let seq = clawdive_core::chain::number_after(Some(self.seq));
        if let Some(fields) = event.as_object_mut() {
            fields.insert("seq".into(), json!(seq));
        }
        let body = event.to_string();
        let chain = auditchain::link(&self.previous, &body);
        let line = auditchain::seal(&body, &chain).context("an event has to be a JSON object")?;
        writeln!(self.file, "{line}").with_context(|| format!("writing {}", self.path.display()))?;
        self.previous = chain;
        self.seq = seq;
        Ok(())
    }
}

/// The record of one task.
pub struct TaskRecord {
    /// The folder, or `None` if no record is kept.
    dir: Option<PathBuf>,
    /// Where the index's head is kept beside the file, if anywhere.
    anchor: Option<Keychain>,
    detail: RecordDetail,
    /// How the task was started: `terminal`, `app`, `mcp`.
    origin: String,
    writer: Option<Writer>,
    trace: String,
    span: String,
    /// Why the record stopped being written, if it did.
    broken: Option<String>,
}

impl TaskRecord {
    /// No record.
    pub fn off() -> TaskRecord {
        TaskRecord::in_folder(None, RecordDetail::Actions, "")
    }

    /// A record in `dir`, for a task started from `origin`. Nothing is
    /// written before [`TaskRecord::begin`]. Its index is anchored nowhere
    /// but in the file.
    pub fn in_folder(dir: Option<PathBuf>, detail: RecordDetail, origin: &str) -> TaskRecord {
        TaskRecord {
            dir,
            anchor: None,
            detail,
            origin: origin.to_string(),
            writer: None,
            trace: String::new(),
            span: String::new(),
            broken: None,
        }
    }

    /// The record the user's settings ask for, with its index's head also
    /// kept in the Keychain where there is one.
    pub fn from_config(config: &RecordConfig, origin: &str) -> TaskRecord {
        let mut record = TaskRecord::in_folder(record_dir(config), config.detail, origin);
        record.anchor = crate::secrets::keychain_in_use().then(Keychain::login);
        record
    }

    /// Keeps the index's head in `keychain` as well. For tests.
    pub fn anchored_in(mut self, keychain: Keychain) -> TaskRecord {
        self.anchor = Some(keychain);
        self
    }

    /// Whether a record is kept at all.
    pub fn wanted(&self) -> bool {
        self.dir.is_some()
    }

    /// Whether content is recorded, not only that there was some.
    pub fn full(&self) -> bool {
        self.detail == RecordDetail::Full
    }

    /// The task's id in the record, once it has begun. It stays after
    /// the task has ended.
    pub fn trace(&self) -> Option<&str> {
        (!self.trace.is_empty()).then_some(self.trace.as_str())
    }

    /// Why the record is no longer written, if it is not.
    pub fn broken(&self) -> Option<&str> {
        self.broken.as_deref()
    }

    /// The folder the record is kept in, if one is kept.
    pub fn folder(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// How the task was started: `terminal`, `app`, `mcp`.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Starts the task's file, lists the task in the index, and writes the
    /// first event with `body`. An error means that there is no record.
    pub fn begin(&mut self, body: Value) -> Result<()> {
        let Some(dir) = self.dir.clone() else { return Ok(()) };
        let begun = self.begin_in(&dir, body);
        if let Err(error) = &begun {
            self.writer = None;
            self.trace.clear();
            self.broken = Some(format!("{error:#}"));
        }
        begun
    }

    fn begin_in(&mut self, dir: &Path, body: Value) -> Result<()> {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        #[cfg(unix)]
        {
            // What tasks did is the user's alone to read.
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
        self.trace = hex(&random(16)?);
        self.span = hex(&random(8)?);
        let started = now();
        let stamp: String = started.chars().filter(|c| c.is_ascii_alphanumeric()).take(15).collect();
        let name = format!("{stamp}Z-{}.jsonl", &self.trace[..8]);
        let path = dir.join(&name);
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&path).with_context(|| format!("creating {}", path.display()))?;
        // In the index first: a task file that the index does not know is
        // one that somebody else put there.
        self.seal(&json!({
            "event": "task_started",
            "at": started,
            "trace": self.trace,
            "file": name,
            "origin": self.origin,
        }))?;
        self.writer = Some(Writer { file, path, previous: auditchain::GENESIS.to_string(), seq: 0 });
        self.broken = None;
        let mut body = body;
        if let Some(fields) = body.as_object_mut() {
            fields.insert("origin".into(), json!(self.origin));
            fields.insert("detail".into(), json!(if self.full() { "full" } else { "actions" }));
        }
        self.write(Surface::Operational, "task_started", "info", body)
    }

    /// Adds an entry to the index and moves the anchor to it.
    fn seal(&self, entry: &Value) -> Result<Head> {
        let dir = self.dir.as_ref().context("no record is kept")?;
        let head = auditchain::append_to(&dir.join(INDEX), entry)?;
        if let Some(anchor) = &self.anchor {
            // The entry stands whether or not the anchor can be moved: an
            // index without its anchor is still an index, and a check of
            // the record says so.
            let _ = anchor.set(ANCHOR_NAME, &head.text());
        }
        Ok(head)
    }

    /// A new step begins: the events that follow belong together.
    pub fn step(&mut self) {
        if self.writer.is_some() {
            if let Ok(span) = random(8) {
                self.span = hex(&span);
            }
        }
    }

    fn write(&mut self, surface: Surface, event: &str, level: &str, body: Value) -> Result<()> {
        let Some(writer) = self.writer.as_mut() else { return Ok(()) };
        writer.append(json!({
            "id": uuid()?,
            "at": now(),
            "surface": surface.name(),
            "trace": self.trace,
            "span": self.span,
            "event": event,
            "level": level,
            "body": body,
        }))
    }

    /// Records an event. Once writing has failed, nothing more is written
    /// and [`TaskRecord::broken`] says why: a record with a hole in it
    /// would pass for a whole one.
    pub fn note(&mut self, surface: Surface, event: &str, level: &str, body: Value) {
        if self.broken.is_some() {
            return;
        }
        if let Err(error) = self.write(surface, event, level, body) {
            self.broken = Some(format!("{error:#}"));
            self.writer = None;
        }
    }

    /// Records what the agent reported to the user.
    fn report(&mut self, report: &Report) {
        match report {
            Report::Step { number, note, action, .. } => self.note(
                Surface::Operational,
                "action",
                "info",
                json!({"step": number, "action": action, "note": note}),
            ),
            Report::Result { ok, text } => self.note(
                Surface::Operational,
                "result",
                if *ok { "info" } else { "warn" },
                json!({"ok": ok, "text": cut(text, TEXT_CHARS)}),
            ),
            Report::Skipped { action, reason } => self.note(
                Surface::Operational,
                "skipped",
                "warn",
                json!({"action": action, "reason": reason}),
            ),
            // The call itself is recorded where it is made, with the model
            // that answered.
            Report::Call { .. } => {}
            Report::ModelText(text) => {
                if self.full() && !text.trim().is_empty() {
                    self.note(Surface::Cognitive, "model_text", "info", json!({"text": text}));
                }
            }
            Report::Info(text) => {
                self.note(Surface::Operational, "info", "info", json!({"text": cut(text, TEXT_CHARS * 2)}));
            }
        }
    }

    /// Writes the last event with `body`, and seals the task's record into
    /// the index: how many entries it has, and the hash of the last.
    pub fn finish(&mut self, outcome: &str, body: Value) {
        if self.writer.is_none() {
            return;
        }
        self.note(Surface::Operational, "task_finished", "info", body);
        let Some(writer) = self.writer.take() else { return };
        let sealed =
            writer.file.sync_data().with_context(|| format!("saving {}", writer.path.display())).and_then(
                |()| {
                    self.seal(&json!({
                        "event": "task_finished",
                        "at": now(),
                        "trace": self.trace,
                        "outcome": outcome,
                        "entries": writer.seq,
                        "head": writer.previous,
                    }))
                },
            );
        if let Err(error) = sealed {
            self.broken = Some(format!("{error:#}"));
        }
    }
}

/// The interface the agent talks to the user through, with everything
/// that passes written into the task's record on the way.
pub struct Recorder<'a> {
    inner: &'a mut dyn Ui,
    /// The record of the task that is running.
    pub record: TaskRecord,
    /// The last prompt came back as a no because nobody answered it.
    unanswered: bool,
}

impl<'a> Recorder<'a> {
    /// Passes everything on to `inner` and records nothing, until a
    /// record is put in.
    pub fn new(inner: &'a mut dyn Ui) -> Recorder<'a> {
        Recorder { inner, record: TaskRecord::off(), unanswered: false }
    }
}

impl Ui for Recorder<'_> {
    fn context(&mut self, context: &crate::ui::Context) {
        self.inner.context(context);
    }

    fn confirm(&mut self, step: &Step, reason: Reason) -> bool {
        let asked = std::time::Instant::now();
        let allowed = self.inner.confirm(step, reason);
        // A no that nobody gave: the question ran out of time.
        self.unanswered = !allowed && self.inner.unanswered();
        let action = if self.record.full() {
            step.describe_for_approval(crate::ui::PROMPT_TEXT_CHARS)
        } else {
            step.describe()
        };
        self.record.note(
            Surface::Operational,
            "approval",
            if allowed { "info" } else { "warn" },
            json!({
                "action": action,
                "reason": reason.to_string(),
                "allowed": allowed,
                "unanswered": self.unanswered,
                "waited_ms": asked.elapsed().as_millis() as u64,
            }),
        );
        allowed
    }

    fn ask(&mut self, question: &str) -> Option<String> {
        let answer = self.inner.ask(question);
        let mut body = json!({"question": cut(question, TEXT_CHARS * 2), "answered": answer.is_some()});
        if self.record.full() {
            body["answer"] = json!(answer);
        }
        self.record.note(Surface::Operational, "question", "info", body);
        answer
    }

    fn has_someone_to_ask(&self) -> bool {
        self.inner.has_someone_to_ask()
    }

    fn stopped(&mut self) -> Option<String> {
        self.inner.stopped()
    }

    fn unanswered(&mut self) -> bool {
        std::mem::take(&mut self.unanswered)
    }

    fn report(&mut self, report: &Report) {
        self.record.report(report);
        self.inner.report(report);
    }

    fn begin_confirm<'b>(&'b mut self, step: &Step, reason: Reason) -> Option<Box<dyn PendingConfirm + 'b>> {
        self.inner.begin_confirm(step, reason)
    }
}

/// A task as the index lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// The task's id.
    pub trace: String,
    /// Its file in the record's folder.
    pub file: String,
    /// When it started.
    pub at: String,
    /// How it was started.
    pub origin: String,
    /// How it ended, if the index says it did.
    pub outcome: Option<String>,
    /// How many entries its record had when it was sealed, and the hash
    /// of the last.
    pub sealed: Option<(u64, String)>,
}

fn entry(line: &str) -> Option<Value> {
    serde_json::from_str(line.trim()).ok()
}

/// The tasks in the index, oldest first.
pub fn tasks(dir: &Path) -> Result<Vec<Listed>> {
    let path = dir.join(INDEX);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    };
    let mut listed: Vec<Listed> = Vec::new();
    for value in text.lines().filter_map(entry) {
        let word = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        match value.get("event").and_then(Value::as_str) {
            Some("task_started") => listed.push(Listed {
                trace: word("trace"),
                file: word("file"),
                at: word("at"),
                origin: word("origin"),
                outcome: None,
                sealed: None,
            }),
            Some("task_finished") => {
                let trace = word("trace");
                if let Some(task) = listed.iter_mut().rev().find(|task| task.trace == trace) {
                    task.outcome = Some(word("outcome"));
                    task.sealed =
                        Some((value.get("entries").and_then(Value::as_u64).unwrap_or(0), word("head")));
                }
            }
            _ => {}
        }
    }
    Ok(listed)
}

/// The events of one task: the one whose id begins with `which`, or the
/// last one.
pub fn events(dir: &Path, which: Option<&str>) -> Result<(Listed, Vec<Value>)> {
    let listed = tasks(dir)?;
    let task = match which.map(str::trim).filter(|which| !which.is_empty()) {
        None => listed.last().cloned().context("no task has been recorded yet")?,
        Some(which) => {
            let matching: Vec<&Listed> = listed.iter().filter(|task| task.trace.starts_with(which)).collect();
            match matching.as_slice() {
                [] => return Err(anyhow!("no recorded task has an id that begins with {which:?}")),
                [one] => (*one).clone(),
                several => {
                    return Err(anyhow!(
                        "{} recorded tasks have an id that begins with {which:?}",
                        several.len()
                    ))
                }
            }
        }
    };
    let path = dir.join(&task.file);
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    Ok((task, text.lines().filter_map(entry).collect()))
}

/// What a check of the whole record found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Checked {
    /// Tasks in the index.
    pub tasks: u64,
    /// Events in their files.
    pub events: u64,
    /// Tasks whose record was never sealed: they were cut short, or are
    /// running now. Their last events are vouched for by nothing.
    pub open: Vec<String>,
    /// What is wrong, in words.
    pub problems: Vec<String>,
    /// What is worth knowing and is not a fault.
    pub remarks: Vec<String>,
}

impl Checked {
    /// Whether everything that is there is as it was written.
    pub fn intact(&self) -> bool {
        self.problems.is_empty()
    }
}

/// Checks the record in `dir`: the index's chain, against `anchor` where
/// one is given, and every task's own chain against what the index sealed.
pub fn check(dir: &Path, anchor: Option<&Head>) -> Result<Checked> {
    let mut found = Checked::default();
    let index_path = dir.join(INDEX);
    let index = match std::fs::read_to_string(&index_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| format!("reading {}", index_path.display())),
    };
    let chain = auditchain::verify(&index);
    for problem in &chain.problems {
        found.problems.push(format!("the index: {problem}"));
    }
    if chain.earlier_lines > 0 {
        found.problems.push(format!(
            "the index: {} line(s) at its start are not part of the chain",
            chain.earlier_lines
        ));
    }
    match anchor {
        Some(anchor) => match auditchain::against(&index, anchor) {
            Against::Matches => found.remarks.push("the index ends where the Keychain says it does".into()),
            Against::Later(true) => found.remarks.push(format!(
                "the index has gone on since the Keychain's copy of its end was written (entry {}); the \
                 entries after that are vouched for by the chain alone",
                anchor.seq
            )),
            Against::Later(false) | Against::Rewritten => found.problems.push(
                "the index does not hold the entry the Keychain names as its last: it was rewritten".into(),
            ),
            Against::Missing(count) => found.problems.push(format!(
                "the index ends {count} entries before the one the Keychain names as its last: entries were \
                 removed from its end"
            )),
        },
        None => {
            found.remarks.push("there is no copy of the index's end in a Keychain to compare with".into())
        }
    }

    let listed = tasks(dir)?;
    found.tasks = listed.len() as u64;
    for task in &listed {
        let short = &task.trace[..task.trace.len().min(8)];
        let path = dir.join(&task.file);
        // A name from the index is a file in this folder, and nothing else.
        if task.file.is_empty() || task.file.contains('/') || task.file.contains("..") {
            found.problems.push(format!("task {short}: the index names no file of this folder for it"));
            continue;
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(_) => {
                found.problems.push(format!("task {short}: its record, {}, is missing", task.file));
                continue;
            }
        };
        let report = auditchain::verify(&text);
        found.events += report.entries;
        for problem in &report.problems {
            found.problems.push(format!("task {short}: {problem}"));
        }
        if report.earlier_lines > 0 {
            found.problems.push(format!("task {short}: lines at its start are not part of its chain"));
        }
        let strangers = text
            .lines()
            .filter_map(entry)
            .filter(|event| event.get("trace").and_then(Value::as_str) != Some(task.trace.as_str()))
            .count();
        if strangers > 0 {
            found.problems.push(format!("task {short}: {strangers} of its events belong to another task"));
        }
        match (&task.sealed, &report.head) {
            (Some((entries, head)), Some(last)) if *entries == last.seq && *head == last.chain => {}
            (Some((entries, _)), last) => found.problems.push(format!(
                "task {short}: its record was sealed with {entries} entries and now ends differently ({}): \
                 entries were changed, removed or added",
                last.as_ref().map_or("with none".to_string(), |last| format!("at entry {}", last.seq))
            )),
            (None, _) => found.open.push(task.trace.clone()),
        }
    }
    // A file that the index does not know was not written by a task.
    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut unknown: Vec<String> = entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| name.ends_with(".jsonl") && name != INDEX)
            .filter(|name| !listed.iter().any(|task| &task.file == name))
            .collect();
        unknown.sort();
        for name in unknown {
            found.problems.push(format!("{name} is in the folder and not in the index"));
        }
    }
    Ok(found)
}

/// An event in a line, for a person: the time, the surface, what happened.
pub fn line(event: &Value) -> String {
    let word =
        |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let number = |value: &Value, key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
    let flag = |value: &Value, key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    let short = |hash: String| hash.trim_start_matches("sha256:").chars().take(12).collect::<String>();
    let at = word(event, "at");
    let time = at.get(11..23).unwrap_or(&at).to_string();
    let surface = match word(event, "surface").as_str() {
        "operational" => "did  ",
        "cognitive" => "model",
        "contextual" => "read ",
        _ => "?    ",
    };
    let kind = word(event, "event");
    let body = event.get("body").cloned().unwrap_or(Value::Null);
    let told = match kind.as_str() {
        "task_started" => format!(
            "task started from {}: {:?} (model {}{})",
            word(&body, "origin"),
            word(&body, "task"),
            word(&body["models"], "main"),
            if flag(&body, "dry_run") { ", dry run" } else { "" }
        ),
        "action" => {
            let note = word(&body, "note");
            let note = if note.is_empty() { String::new() } else { format!("  ({note})") };
            format!("step {}: {}{note}", number(&body, "step"), word(&body, "action"))
        }
        "result" => {
            format!("  {} {}", if flag(&body, "ok") { "ok:" } else { "FAILED:" }, word(&body, "text"))
        }
        "skipped" => format!("  not run: {} ({})", word(&body, "action"), word(&body, "reason")),
        "approval" => format!(
            "  asked, {}: {} ({})",
            if flag(&body, "allowed") { "allowed" } else { "DECLINED" },
            word(&body, "action"),
            word(&body, "reason")
        ),
        "question" => format!(
            "  asked the user: {} ({})",
            word(&body, "question"),
            if flag(&body, "answered") { "answered" } else { "no answer" }
        ),
        "info" => format!("  {}", word(&body, "text")),
        "model_call" => {
            let mut said = format!("{} answered in {} ms", word(&body, "model"), number(&body, "ms"));
            if let Some(tokens) = body.get("tokens") {
                let read =
                    number(tokens, "input") + number(tokens, "cache_read") + number(tokens, "cache_write");
                said.push_str(&format!(", {read} tokens in, {} out", number(tokens, "output")));
            }
            if let Some(cost) = body.get("cost_usd").and_then(Value::as_f64) {
                said.push_str(&format!(", ${cost:.4}"));
            }
            if number(&body, "picture_bytes_sent") > 0 {
                said.push_str(&format!(
                    ", {} KB of pictures sent",
                    number(&body, "picture_bytes_sent") / 1024
                ));
            }
            let error = word(&body, "error");
            if !error.is_empty() {
                said = format!("{} FAILED after {} ms: {error}", word(&body, "model"), number(&body, "ms"));
            }
            said
        }
        "model_text" => format!("  said: {}", cut(&word(&body, "text"), TEXT_CHARS)),
        "screenshot" => {
            let kept = word(&body, "kept_back");
            format!(
                "screenshot {}x{}, {} KB, {}{}  [{}]",
                number(&body, "width"),
                number(&body, "height"),
                number(&body, "bytes") / 1024,
                if flag(&body, "sent") { "for the model" } else { "kept here, not sent" },
                if kept.is_empty() { String::new() } else { format!(", kept back: {kept}") },
                short(word(&body, "sha256"))
            )
        }
        "outline" => format!(
            "outline of the window in front, {} lines, {} characters  [{}]",
            number(&body, "lines"),
            number(&body, "chars"),
            short(word(&body, "sha256"))
        ),
        "command" => format!(
            "{} printed {} characters{}{}  [{}]",
            word(&body, "program"),
            number(&body, "chars"),
            if flag(&body, "succeeded") { "" } else { ", and failed" },
            if flag(&body, "kept_from_the_model") { ", kept from the model" } else { "" },
            short(word(&body, "sha256"))
        ),
        "privacy_check" => {
            let held: Vec<String> = body["not_cleared"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| format!("{} ({})", word(item, "source"), word(item, "why")))
                .collect();
            format!(
                "privacy check of the {} by {}: {}",
                word(&body, "what"),
                word(&body, "by"),
                if held.is_empty() {
                    "nothing private".to_string()
                } else {
                    format!("not cleared: {}", held.join(", "))
                }
            )
        }
        "completion_check" => {
            format!(
                "result checked by {}: {} {}",
                word(&body, "by"),
                word(&body, "verdict"),
                word(&body, "note")
            )
        }
        "task_finished" => format!(
            "task ended: {} after {} step(s), {} model call(s). {}",
            word(&body, "outcome"),
            number(&body, "steps"),
            number(&body, "model_calls"),
            cut(&word(&body, "text"), TEXT_CHARS)
        ),
        _ => format!("{kind}: {body}"),
    };
    format!("{time}  {surface}  {}", told.trim_end())
}

/// The task as it was worded, from the first event of its record.
pub fn task_words(dir: &Path, task: &Listed) -> String {
    std::fs::read_to_string(dir.join(&task.file))
        .ok()
        .and_then(|text| text.lines().next().and_then(entry))
        .and_then(|first| first["body"]["task"].as_str().map(str::to_string))
        .unwrap_or_default()
}

/// A field of an event that is text, or nothing.
fn text_of(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn is_set(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn count_of(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// How far back a task may lie to be told to the one that follows it.
pub const EARLIER_WITHIN_HOURS: i64 = 12;
/// Most of the last task's steps that are told.
const EARLIER_STEPS: usize = 60;
/// Most of one step, and of how a task ended, that is told.
const EARLIER_STEP_CHARS: usize = 220;
const EARLIER_END_CHARS: usize = 1500;

/// Whose earlier tasks a task is told about. A task the user starts, at
/// the Mac or in a terminal, is told about the user's own. A task another
/// agent starts is told about none: what it learned of them would go back
/// to that agent in its result.
pub fn tells_of_earlier(origin: &str) -> bool {
    matches!(origin, "app" | "terminal")
}

/// What a task is told of the tasks before it, so that "the previous
/// task" means something: for each of the last `want`, how it was worded
/// and how it ended, and for the most recent one also what it did, step
/// by step. `None` if there is nothing to tell.
///
/// Only tasks are told that the user started themselves, that ended, that
/// began within the last [`EARLIER_WITHIN_HOURS`] hours before `now`, and
/// that `model` took part in, as the main model or the one that decides
/// on command-line tools: what a task did with a model on this Mac is not
/// handed to a model elsewhere because a later task uses one. Everything
/// told was already sent to that model or written by it. It comes from
/// the record as it is kept by default; nothing more is kept for this.
///
/// Returns the text and how many tasks it tells of.
pub fn earlier_tasks(
    dir: &Path,
    want: usize,
    model: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<(String, usize)> {
    if want == 0 {
        return None;
    }
    let since = now - chrono::Duration::hours(EARLIER_WITHIN_HOURS);
    let mut told: Vec<String> = Vec::new();
    let listed = tasks(dir).ok()?;
    for task in listed.iter().rev() {
        if told.len() >= want {
            break;
        }
        if !tells_of_earlier(&task.origin) || task.outcome.is_none() {
            continue;
        }
        let Ok(at) = chrono::DateTime::parse_from_rfc3339(&task.at) else { continue };
        let at = at.with_timezone(&chrono::Utc);
        if at < since || at > now {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(dir.join(&task.file)) else { continue };
        let events: Vec<Value> = text.lines().filter_map(entry).collect();
        let Some(first) = events.first().map(|event| &event["body"]) else { continue };
        let took_part = ["main", "commander"].iter().any(|role| text_of(&first["models"], role) == model);
        if !took_part || is_set(first, "dry_run") {
            continue;
        }
        let ended = events.iter().rev().find(|event| text_of(event, "event") == "task_finished");
        let Some(ended) = ended.map(|event| &event["body"]) else { continue };
        let minutes = (now - at).num_minutes();
        let ago = match minutes {
            0 => "just now".to_string(),
            1..=89 => format!("{minutes} min ago"),
            _ => format!("{} h ago", (minutes + 30) / 60),
        };
        let mut lines = vec![
            format!("Task ({ago}): {}", cut(text_of(first, "task").trim(), EARLIER_END_CHARS)),
            format!(
                "It ended as {} after {} step(s){}",
                text_of(ended, "outcome"),
                count_of(ended, "steps"),
                match cut(text_of(ended, "text").trim(), EARLIER_END_CHARS) {
                    text if text.is_empty() => ".".to_string(),
                    text => format!(": {text}"),
                }
            ),
        ];
        // What the most recent one did. Model calls, screenshots and the
        // like say nothing a later task can use.
        if told.is_empty() {
            let mut steps: Vec<String> = Vec::new();
            for event in &events {
                let body = &event["body"];
                // What an action led to stands under it, set in.
                let (lead, said) = match text_of(event, "event").as_str() {
                    "action" => {
                        let note = text_of(body, "note");
                        let note = if note.is_empty() { String::new() } else { format!(" ({note})") };
                        ("- ", format!("{}{note}", text_of(body, "action")))
                    }
                    "result" if !is_set(body, "ok") => {
                        ("  ", format!("did not work: {}", text_of(body, "text")))
                    }
                    "skipped" => ("  ", format!("not run: {}", text_of(body, "action"))),
                    // A question that ran out of time was not refused,
                    // and a later task must not read it as a refusal.
                    "approval" if !is_set(body, "allowed") && is_set(body, "unanswered") => {
                        ("  ", "nobody answered the question about it in time, so it was not run".to_string())
                    }
                    "approval" if !is_set(body, "allowed") => ("  ", "the user said no to it".to_string()),
                    "question" => ("  ", format!("it asked the user: {}", text_of(body, "question"))),
                    _ => continue,
                };
                steps.push(format!("{lead}{}", cut(&said, EARLIER_STEP_CHARS)));
            }
            if !steps.is_empty() {
                let left_out = steps.len().saturating_sub(EARLIER_STEPS);
                lines.push("What it did:".to_string());
                if left_out > 0 {
                    lines.push(format!("  ({left_out} earlier steps left out)"));
                }
                lines.extend(steps.into_iter().skip(left_out));
            }
        }
        told.push(lines.join("\n"));
    }
    if told.is_empty() {
        return None;
    }
    // Oldest first, so that the last one read is the previous task.
    told.reverse();
    let count = told.len();
    Some((told.join("\n\n"), count))
}

/// The index's head as `keychain` has it, if it has one.
pub fn anchor_in(keychain: &Keychain) -> Option<Head> {
    Head::parse(&keychain.get(ANCHOR_NAME).ok()??)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(dir: &Path, detail: RecordDetail) -> TaskRecord {
        TaskRecord::in_folder(Some(dir.to_path_buf()), detail, "terminal")
    }

    /// Writes a finished task as the agent does: how it was worded, what
    /// it did, how it ended.
    fn finished_task(dir: &Path, origin: &str, model: &str, words: &str, ending: (&str, &str)) {
        let mut record = TaskRecord::in_folder(Some(dir.to_path_buf()), RecordDetail::Actions, origin);
        record
            .begin(json!({"task": words, "dry_run": false, "models": {"main": model, "commander": "small"}}))
            .unwrap();
        record.step();
        record.note(Surface::Cognitive, "model_call", "info", json!({"model": model, "ms": 12}));
        record.note(
            Surface::Operational,
            "action",
            "info",
            json!({"action": "open app \"Google Chrome\"", "note": "Open the browser", "step": 1}),
        );
        record.note(Surface::Operational, "result", "info", json!({"ok": true, "text": "Done."}));
        record.note(
            Surface::Operational,
            "action",
            "info",
            json!({"action": "click at (304, 871)", "step": 2}),
        );
        record.note(Surface::Operational, "approval", "info", json!({"allowed": false, "action": "click"}));
        record.note(
            Surface::Operational,
            "result",
            "warn",
            json!({"ok": false, "text": "declined by the user"}),
        );
        record.finish(ending.0, json!({"outcome": ending.0, "steps": 2, "text": ending.1}));
    }

    #[test]
    fn a_task_is_told_about_the_users_tasks_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let soon = || chrono::Utc::now() + chrono::Duration::seconds(5);
        // Nothing recorded, nothing told.
        assert_eq!(earlier_tasks(dir.path(), 3, "big", soon()), None);

        finished_task(
            dir.path(),
            "app",
            "big",
            "Create the alert rule",
            ("not_achieved", "Not saved: declined."),
        );
        finished_task(dir.path(), "mcp", "big", "An agent's task", ("done", "Done for the agent."));
        finished_task(dir.path(), "terminal", "other", "With another model", ("done", "Done elsewhere."));
        finished_task(dir.path(), "app", "big", "Export the five rules", ("done", "Wrote five files."));
        // One that is still running, as the task that asks is.
        let mut running = record(dir.path(), RecordDetail::Actions);
        running.begin(json!({"task": "the one that asks", "models": {"main": "big"}})).unwrap();

        let (told, count) = earlier_tasks(dir.path(), 3, "big", soon()).unwrap();
        assert_eq!(count, 2, "{told}");
        // Oldest first, each with how it was worded and how it ended.
        let first = told.find("Create the alert rule").unwrap();
        let second = told.find("Export the five rules").unwrap();
        assert!(first < second, "{told}");
        assert!(told.contains("It ended as not_achieved after 2 step(s): Not saved: declined."), "{told}");
        assert!(told.contains("It ended as done after 2 step(s): Wrote five files."), "{told}");
        // Only the most recent one with what it did, and of that what a
        // later task can use: the actions, what failed, what was refused.
        assert_eq!(told.matches("What it did:").count(), 1, "{told}");
        let did = &told[told.find("What it did:").unwrap()..];
        assert!(did.contains("- open app \"Google Chrome\" (Open the browser)"), "{told}");
        assert!(
            did.contains(
                "- click at (304, 871)\n  the user said no to it\n  did not work: declined by the user"
            ),
            "{told}"
        );
        assert!(!told.contains("answered in"), "{told}");
        // Not another agent's task, not one of another model, not the one
        // that is running.
        for kept_back in ["An agent's task", "With another model", "the one that asks"] {
            assert!(!told.contains(kept_back), "{told}");
        }

        // The model that decides on commands took part in those tasks too.
        assert_eq!(earlier_tasks(dir.path(), 3, "small", soon()).unwrap().1, 3);
        // A model that took part in none is told of none.
        assert_eq!(earlier_tasks(dir.path(), 3, "new", soon()), None);
        // As many as asked for, the latest ones; none when none are wanted.
        let (one, count) = earlier_tasks(dir.path(), 1, "big", soon()).unwrap();
        assert!(
            count == 1 && one.contains("Export the five rules") && !one.contains("Create the alert"),
            "{one}"
        );
        assert_eq!(earlier_tasks(dir.path(), 0, "big", soon()), None);
        // Yesterday's tasks are not what "the previous task" means.
        let tomorrow = chrono::Utc::now() + chrono::Duration::hours(EARLIER_WITHIN_HOURS + 1);
        assert_eq!(earlier_tasks(dir.path(), 3, "big", tomorrow), None);
        // Only a task the user starts is told about earlier ones.
        assert!(tells_of_earlier("app") && tells_of_earlier("terminal") && !tells_of_earlier("mcp"));
    }

    /// Runs a small task into the record.
    fn one_task(dir: &Path) -> String {
        let mut record = record(dir, RecordDetail::Actions);
        record.begin(json!({"task": "write a list"})).unwrap();
        let trace = record.trace().unwrap().to_string();
        record.step();
        record.note(Surface::Cognitive, "model_call", "info", json!({"model": "m", "ms": 12}));
        record.report(&Report::Step {
            number: 1,
            max: 40,
            note: Some("Type it".into()),
            action: "type \"milk\"".into(),
        });
        record.report(&Report::Result { ok: true, text: "typed".into() });
        record.finish("done", json!({"outcome": "done", "steps": 1}));
        assert!(record.broken().is_none());
        trace
    }

    #[test]
    fn a_task_is_written_as_chained_events_in_one_envelope_and_sealed_into_the_index() {
        let folder = tempfile::tempdir().unwrap();
        let trace = one_task(folder.path());
        let (listed, events) = events(folder.path(), None).unwrap();
        assert_eq!(listed.trace, trace);
        assert_eq!((listed.origin.as_str(), listed.outcome.as_deref()), ("terminal", Some("done")));
        let names: Vec<&str> = events.iter().map(|event| event["event"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["task_started", "model_call", "action", "result", "task_finished"]);
        // The envelope: an id of its own, the time, the surface, the task
        // and the step, and the place in the chain.
        for (index, event) in events.iter().enumerate() {
            assert_eq!(event["id"].as_str().unwrap().len(), 36);
            assert!(event["at"].as_str().unwrap().ends_with('Z'));
            assert_eq!(event["trace"], trace.as_str());
            assert_eq!((trace.len(), event["span"].as_str().unwrap().len()), (32, 16));
            assert_eq!(event["seq"], index as u64 + 1);
            assert_eq!(event["chain"].as_str().unwrap().len(), 64);
        }
        assert_eq!(events[0]["body"]["task"], "write a list");
        assert_eq!(events[0]["body"]["origin"], "terminal");
        assert_eq!(events[1]["surface"], "cognitive");
        assert_eq!(events[2]["surface"], "operational");
        assert_eq!(events[2]["body"], json!({"step": 1, "action": "type \"milk\"", "note": "Type it"}));
        // The step's events share a span; the start of the task has another.
        assert_eq!(events[1]["span"], events[3]["span"]);
        assert_ne!(events[0]["span"], events[1]["span"]);
        assert_eq!(listed.sealed, Some((5, events[4]["chain"].as_str().unwrap().to_string())));

        let checked = check(folder.path(), None).unwrap();
        assert!(checked.intact(), "{checked:?}");
        assert_eq!((checked.tasks, checked.events, checked.open.len()), (1, 5, 0));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |name: &str| std::fs::metadata(folder.path().join(name)).unwrap().permissions().mode();
            assert_eq!(mode(INDEX) & 0o777, 0o600);
            assert_eq!(mode(&listed.file) & 0o777, 0o600);
        }
    }

    #[test]
    fn a_change_to_the_record_shows() {
        let rewrite = |dir: &Path, name: &str, change: &dyn Fn(String) -> String| {
            let path = dir.join(name);
            std::fs::write(&path, change(std::fs::read_to_string(&path).unwrap())).unwrap();
        };
        let problems = |dir: &Path| check(dir, None).unwrap().problems.join("\n");

        // An event changed.
        let folder = tempfile::tempdir().unwrap();
        one_task(folder.path());
        let file = tasks(folder.path()).unwrap()[0].file.clone();
        rewrite(folder.path(), &file, &|text| text.replace("type \\\"milk\\\"", "type \\\"wine\\\""));
        assert!(
            problems(folder.path()).contains("does not follow on the entry before it"),
            "{}",
            problems(folder.path())
        );

        // The last event taken off: the chain still holds, the seal does not.
        let folder = tempfile::tempdir().unwrap();
        one_task(folder.path());
        let file = tasks(folder.path()).unwrap()[0].file.clone();
        rewrite(folder.path(), &file, &|text| {
            let lines: Vec<&str> = text.lines().collect();
            format!("{}\n", lines[..lines.len() - 1].join("\n"))
        });
        assert!(problems(folder.path()).contains("was sealed with 5 entries and now ends differently"));

        // The task's file gone, and a file nobody listed put in.
        let folder = tempfile::tempdir().unwrap();
        one_task(folder.path());
        let file = tasks(folder.path()).unwrap()[0].file.clone();
        std::fs::rename(folder.path().join(&file), folder.path().join("stranger.jsonl")).unwrap();
        let found = problems(folder.path());
        assert!(
            found.contains("is missing")
                && found.contains("stranger.jsonl is in the folder and not in the index")
        );

        // The task taken out of the index.
        let folder = tempfile::tempdir().unwrap();
        one_task(folder.path());
        one_task(folder.path());
        rewrite(folder.path(), INDEX, &|text| text.lines().skip(2).map(|line| format!("{line}\n")).collect());
        let found = problems(folder.path());
        assert!(
            found.contains("the index:") && found.contains("is in the folder and not in the index"),
            "{found}"
        );
    }

    #[test]
    fn the_end_of_the_index_is_compared_with_the_copy_kept_elsewhere() {
        let folder = tempfile::tempdir().unwrap();
        one_task(folder.path());
        let index = std::fs::read_to_string(folder.path().join(INDEX)).unwrap();
        let head = auditchain::verify(&index).head.unwrap();
        assert!(check(folder.path(), Some(&head)).unwrap().intact());
        // A second task: the old copy is behind, which is not a fault.
        one_task(folder.path());
        let later = check(folder.path(), Some(&head)).unwrap();
        assert!(later.intact() && later.remarks.iter().any(|remark| remark.contains("has gone on since")));
        // The index cut back to before the copy: entries are missing.
        let longer =
            auditchain::verify(&std::fs::read_to_string(folder.path().join(INDEX)).unwrap()).head.unwrap();
        std::fs::write(folder.path().join(INDEX), &index).unwrap();
        let cut = check(folder.path(), Some(&longer)).unwrap();
        assert!(
            cut.problems.iter().any(|problem| problem.contains("entries were removed from its end")),
            "{cut:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_end_of_the_index_is_kept_in_the_keychain_and_a_shortened_index_shows() {
        let folder = tempfile::tempdir().unwrap();
        let tools = tempfile::tempdir().unwrap();
        let keychain = || crate::secrets::tests::stand_in(tools.path());
        let run = |dir: &Path| {
            let mut record = record(dir, RecordDetail::Actions).anchored_in(keychain());
            record.begin(json!({"task": "x"})).unwrap();
            record.finish("done", json!({}));
        };
        run(folder.path());
        let after_one = std::fs::read_to_string(folder.path().join(INDEX)).unwrap();
        run(folder.path());
        // The Keychain names the index's last entry: two tasks, four entries.
        let anchor = anchor_in(&keychain()).unwrap();
        assert_eq!(anchor.seq, 4);
        let checked = check(folder.path(), Some(&anchor)).unwrap();
        assert!(checked.intact(), "{checked:?}");
        assert!(checked.remarks.iter().any(|remark| remark.contains("ends where the Keychain says")));
        // The second task taken out, file and index entries both: the
        // chain that is left holds, and the Keychain says it is too short.
        let second = tasks(folder.path()).unwrap()[1].file.clone();
        std::fs::remove_file(folder.path().join(second)).unwrap();
        std::fs::write(folder.path().join(INDEX), after_one).unwrap();
        let checked = check(folder.path(), Some(&anchor)).unwrap();
        assert_eq!(checked.problems.len(), 1, "{checked:?}");
        assert!(checked.problems[0].contains("ends 2 entries before the one the Keychain names"));
        // Without the Keychain's copy that removal would not show.
        assert!(check(folder.path(), None).unwrap().intact());
    }

    #[test]
    fn a_task_that_was_cut_short_is_listed_as_open_and_its_chain_still_checked() {
        let folder = tempfile::tempdir().unwrap();
        let mut record = record(folder.path(), RecordDetail::Actions);
        record.begin(json!({"task": "x"})).unwrap();
        record.report(&Report::Info("working".into()));
        let trace = record.trace().unwrap().to_string();
        drop(record);
        let checked = check(folder.path(), None).unwrap();
        assert!(checked.intact(), "{checked:?}");
        assert_eq!(checked.open, vec![trace]);
        assert_eq!(tasks(folder.path()).unwrap()[0].outcome, None);
    }

    #[test]
    fn a_record_that_cannot_be_written_says_so_and_writes_nothing_more() {
        // A folder that cannot be made: a file is in its place.
        let folder = tempfile::tempdir().unwrap();
        let blocked = folder.path().join("record");
        std::fs::write(&blocked, "in the way").unwrap();
        let mut record = record(&blocked, RecordDetail::Actions);
        assert!(record.begin(json!({"task": "x"})).is_err());
        assert!(record.broken().is_some() && record.trace().is_none());
        record.report(&Report::Info("nothing happens".into()));
        record.finish("done", json!({}));

        // No record wanted: nothing is written and nothing is wrong.
        let mut off = TaskRecord::off();
        off.begin(json!({"task": "x"})).unwrap();
        off.report(&Report::Info("x".into()));
        off.finish("done", json!({}));
        assert!(!off.wanted() && off.broken().is_none() && off.trace().is_none());
    }

    #[test]
    fn content_is_recorded_only_at_full_detail() {
        let text = |dir: &Path| {
            let (listed, _) = events(dir, None).unwrap();
            std::fs::read_to_string(dir.join(listed.file)).unwrap()
        };
        for (detail, shows) in [(RecordDetail::Actions, false), (RecordDetail::Full, true)] {
            let folder = tempfile::tempdir().unwrap();
            let mut record = record(folder.path(), detail);
            record.begin(json!({"task": "x"})).unwrap();
            record.report(&Report::ModelText("I will read the diary now".into()));
            record.report(&Report::Result { ok: true, text: "r".repeat(1000) });
            record.finish("done", json!({}));
            let written = text(folder.path());
            assert_eq!(written.contains("read the diary"), shows);
            assert!(!written.contains(&"r".repeat(TEXT_CHARS + 2)), "a result is cut at either detail");
            assert_eq!(record.full(), shows);
        }
    }

    #[test]
    fn an_event_reads_as_a_line() {
        let folder = tempfile::tempdir().unwrap();
        one_task(folder.path());
        let (listed, events) = events(folder.path(), None).unwrap();
        let lines: Vec<String> = events.iter().map(line).collect();
        assert!(
            lines[0].ends_with("did    task started from terminal: \"write a list\" (model )"),
            "{}",
            lines[0]
        );
        assert!(lines[1].ends_with("model  m answered in 12 ms"), "{}", lines[1]);
        assert!(lines[2].ends_with("did    step 1: type \"milk\"  (Type it)"), "{}", lines[2]);
        assert!(lines[3].ends_with("did      ok: typed"), "{}", lines[3]);
        assert!(lines[4].contains("task ended: done after 1 step(s)"), "{}", lines[4]);
        assert_eq!(task_words(folder.path(), &listed), "write a list");
        let shot = json!({"at": "2026-12-21T19:36:02.123Z", "surface": "contextual", "event": "screenshot",
            "body": {"sha256": "sha256:0123456789abcdef0123", "bytes": 40960, "width": 1372, "height": 891,
                     "kept_back": "the windows of 1Password", "sent": true}});
        assert_eq!(
            line(&shot),
            "19:36:02.123  read   screenshot 1372x891, 40 KB, for the model, kept back: the windows of \
             1Password  [0123456789ab]"
        );
    }

    #[test]
    fn where_the_record_is_kept_follows_the_settings() {
        let config = RecordConfig { path: "/var/tmp/clawdive-record".into(), ..RecordConfig::default() };
        if std::env::var_os("CLAWDIVE_RECORD").is_none() {
            assert_eq!(record_dir(&config), Some(PathBuf::from("/var/tmp/clawdive-record")));
            assert_eq!(record_dir(&RecordConfig { enabled: false, ..config.clone() }), None);
            assert_eq!(record_dir(&RecordConfig { path: "off".into(), ..config }), None);
        }
        assert_eq!(uuid().unwrap().len(), 36);
        assert_eq!(uuid().unwrap().as_bytes()[14], b'4');
        assert_eq!(cut("abcdef", 3), "abc…");
        assert!(fingerprint(b"x").starts_with("sha256:2d71"));
    }
}
