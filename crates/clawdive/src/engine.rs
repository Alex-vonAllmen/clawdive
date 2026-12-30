//! Engine mode: the agent driven by a host application over JSON Lines.
//!
//! `clawdive engine` runs the same agent loop as `clawdive run`, but it has
//! no screen, keyboard or dialogs of its own. A host, such as the Swift app,
//! starts it as a child process and exchanges one JSON object per line over
//! the child's standard input and output:
//!
//! * The host sends `run` and `stop`.
//! * The engine asks the host to `capture` the screen, `perform` an action,
//!   `confirm` an action with the user and `ask` the user a question. Each
//!   such request carries an `id`, and the host answers with a `reply`
//!   carrying the same `id`.
//! * The engine also sends events that need no answer: `step`, `result`,
//!   `skipped`, `call`, `info`, and `finished` when a task ends.
//!
//! The division of labour is what keeps the safety properties: the approval
//! gate and the batching rules run here, in checked Rust. The engine only
//! sends a `perform` for an action that has passed the gate, so a host that
//! executes nothing but the `perform` requests it receives cannot act on an
//! unapproved action. See `docs/engine-protocol.md` for every message.

use crate::agent::{Agent, Outcome, RunOptions, Timings};
use crate::approval::{notify_finished, ApprovalUi};
use crate::config::{Config, Typing};
use crate::desktop::keymap;
use crate::desktop::{Area, Desktop, Frame, RawCapture, TextLine, Window, WindowTree};
use crate::llm::pricing::{Cost, Totals};
use crate::llm::Model;
use crate::ui::{PendingConfirm, Report, Ui};
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use clawdive_core::action::{before_final_break, Action, Button, Step};
use clawdive_core::control::Control;
use clawdive_core::geometry::{ScreenPoint, Size};
use clawdive_core::keys::{Key, KeyCombo, NamedKey};
use clawdive_core::policy::{Approved, Reason};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::io::{BufRead, Write};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Version of the message format. Raised on any incompatible change.
pub const PROTOCOL_VERSION: u32 = 1;

/// How long the host has to capture the screen or perform an action.
const HOST_TIMEOUT: Duration = Duration::from_secs(60);
/// How long the user has to answer a confirmation or a question. An
/// unanswered confirmation declines the action.
const USER_TIMEOUT: Duration = Duration::from_secs(600);

/// What a task from another agent is told when the Mac is busy.
const BUSY: &str = "ClawDive is busy with a task that was started at the Mac. Try again when it has ended.";

/// How long the app has to say whether a task from another agent may
/// begin. It only looks at its own state.
const BEGIN_TIMEOUT: Duration = Duration::from_secs(10);

/// What the loop does next.
enum Next {
    /// A message from the host.
    Message(Value),
    /// A task from another agent.
    Job(crate::mcp::HostedJob),
}

/// What arrived from the host.
enum Incoming {
    Message(Value),
    /// A task from another agent, handed over by the server for other
    /// agents that runs beside this loop.
    Job(crate::mcp::HostedJob),
    /// A line that was not a JSON object.
    Garbage(String),
    /// The host closed its end.
    Closed,
}

/// The connection to the host: one writer, and a thread feeding its lines
/// into a channel so the engine can wait with a timeout and notice `stop`
/// while it is busy.
struct Host {
    output: Box<dyn Write>,
    inbox: Receiver<Incoming>,
    /// The other end of `inbox`, for whoever else has something for the
    /// loop: the server for other agents.
    door: mpsc::Sender<Incoming>,
    next_id: u64,
    stop_requested: bool,
    closed: bool,
    /// The optional requests the host said it answers, in its `hello`.
    can: Vec<String>,
    /// The host has reported that the user used the mouse or keyboard
    /// themselves, and nobody has asked since.
    user_input: bool,
}

/// How long the host gets to say what is under the pointer. It is asked
/// before a click, so a slow answer is given up on: the click is then
/// judged as it was before this check existed.
const INSPECT_TIMEOUT: Duration = Duration::from_secs(2);

/// How long the host gets to list the windows on the screen. It happens
/// with every screenshot.
const LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the host gets to read the text in its last capture. Usually a
/// fraction of a second. The first read by a newly installed program is
/// another matter: macOS prepares its text recognition then, which took 43
/// to 47 seconds on an M2 MacBook Air with macOS 27. A screenshot that is
/// late is better than a task that fails, or a screenshot sent unread.
const READ_TEXT_TIMEOUT: Duration = Duration::from_secs(150);

impl Host {
    fn new(input: Box<dyn BufRead + Send>, output: Box<dyn Write>) -> Host {
        let (sender, inbox) = mpsc::channel();
        let door = sender.clone();
        std::thread::spawn(move || {
            for line in input.lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let incoming = match serde_json::from_str::<Value>(&line) {
                    Ok(value) if value.is_object() => Incoming::Message(value),
                    _ => Incoming::Garbage(line),
                };
                if sender.send(incoming).is_err() {
                    return;
                }
            }
            let _ = sender.send(Incoming::Closed);
        });
        Host {
            output,
            inbox,
            door,
            next_id: 1,
            stop_requested: false,
            closed: false,
            can: Vec::new(),
            user_input: false,
        }
    }

    /// Writes one message. A host that has gone away is noticed on the next
    /// read, so a failed write is not reported here.
    fn send(&mut self, message: Value) {
        if writeln!(self.output, "{message}").and_then(|()| self.output.flush()).is_err() {
            self.closed = true;
        }
    }

    /// Handles a message that is not the reply being waited for.
    fn note(&mut self, message: &Value) {
        match message.get("type").and_then(Value::as_str) {
            Some("stop") => self.stop_requested = true,
            Some("hello") => self.greet(message),
            Some("user_input") => self.user_input = true,
            Some("run") => self.send(json!({
                "type": "info",
                "text": "a task is already running; send \"stop\" first",
            })),
            // A reply to a request that has already timed out, or anything
            // unknown: nothing to do.
            _ => {}
        }
    }

    /// Takes in the host's `hello`: the optional requests it answers.
    fn greet(&mut self, message: &Value) {
        self.can = message
            .get("can")
            .and_then(Value::as_array)
            .map(|names| names.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
    }

    /// Takes in whatever has arrived without waiting.
    fn drain(&mut self) {
        while let Ok(incoming) = self.inbox.try_recv() {
            match incoming {
                Incoming::Message(message) => self.note(&message),
                Incoming::Job(job) => job.refuse(BUSY),
                Incoming::Garbage(_) => {}
                Incoming::Closed => self.closed = true,
            }
        }
    }

    /// Sends a request without waiting for its reply, and returns its id.
    fn begin(&mut self, mut message: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        message["id"] = json!(id);
        self.send(message);
        id
    }

    /// Waits up to `wait` for the reply to request `id`. `Ok(None)` if it
    /// has not arrived by then.
    fn poll_reply(&mut self, id: u64, wait: Duration) -> Result<Option<Value>> {
        let deadline = Instant::now() + wait;
        loop {
            if self.closed {
                bail!("the host closed the connection");
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.inbox.recv_timeout(remaining) {
                Ok(Incoming::Message(reply))
                    if reply.get("type").and_then(Value::as_str) == Some("reply")
                        && reply.get("id").and_then(Value::as_u64) == Some(id) =>
                {
                    return Ok(Some(reply));
                }
                Ok(Incoming::Message(other)) => self.note(&other),
                Ok(Incoming::Job(job)) => job.refuse(BUSY),
                Ok(Incoming::Garbage(_)) => {}
                Ok(Incoming::Closed) | Err(RecvTimeoutError::Disconnected) => {
                    self.closed = true;
                    bail!("the host closed the connection");
                }
                Err(RecvTimeoutError::Timeout) => return Ok(None),
            }
        }
    }

    /// Sends a request and waits for the reply with the same id.
    fn request(&mut self, message: Value, timeout: Duration) -> Result<Value> {
        let kind = message["type"].as_str().unwrap_or("request").to_string();
        let id = self.begin(message);
        match self.poll_reply(id, timeout)? {
            Some(reply) => Ok(reply),
            None => bail!("the host did not answer the \"{kind}\" request in {} s", timeout.as_secs()),
        }
    }

    /// Waits for the next thing to do: a message from the host, or a task
    /// from another agent. `None` when the host has closed.
    fn next(&mut self) -> Option<Next> {
        loop {
            match self.inbox.recv() {
                Ok(Incoming::Message(message)) => return Some(Next::Message(message)),
                Ok(Incoming::Job(job)) => return Some(Next::Job(job)),
                Ok(Incoming::Garbage(line)) => {
                    let shown: String = line.chars().take(80).collect();
                    self.send(
                        json!({"type": "info", "text": format!("ignored a line that is not JSON: {shown}")}),
                    );
                }
                Ok(Incoming::Closed) | Err(_) => {
                    self.closed = true;
                    return None;
                }
            }
        }
    }
}

/// The error text of a failed reply, if it failed.
fn reply_error(reply: &Value) -> Option<String> {
    if reply.get("ok").and_then(Value::as_bool) == Some(false) {
        let error = reply.get("error").and_then(Value::as_str).unwrap_or("the host reported a failure");
        return Some(error.to_string());
    }
    None
}

fn button_name(button: Button) -> &'static str {
    match button {
        Button::Left => "left",
        Button::Right => "right",
        Button::Middle => "middle",
    }
}

fn named_key(key: NamedKey) -> String {
    match key {
        NamedKey::Return => "return".into(),
        NamedKey::Tab => "tab".into(),
        NamedKey::Space => "space".into(),
        NamedKey::Escape => "escape".into(),
        NamedKey::Delete => "delete".into(),
        NamedKey::ForwardDelete => "forward_delete".into(),
        NamedKey::Up => "up".into(),
        NamedKey::Down => "down".into(),
        NamedKey::Left => "left".into(),
        NamedKey::Right => "right".into(),
        NamedKey::Home => "home".into(),
        NamedKey::End => "end".into(),
        NamedKey::PageUp => "page_up".into(),
        NamedKey::PageDown => "page_down".into(),
        NamedKey::F(n) => format!("f{n}"),
    }
}

/// The action as the host receives it: positions already mapped to screen
/// points, key combinations already parsed.
pub fn wire_action(action: &Action, frame: &Frame, typing: Typing) -> Result<Value> {
    Ok(match action {
        Action::Click { at, button, count } => {
            let point = frame.to_screen(*at);
            json!({"action": "click", "x": point.x, "y": point.y, "button": button_name(*button), "count": count})
        }
        Action::Move { at } => {
            let point = frame.to_screen(*at);
            json!({"action": "move", "x": point.x, "y": point.y})
        }
        Action::Drag { from, to } => {
            let (from, to) = (frame.to_screen(*from), frame.to_screen(*to));
            json!({"action": "drag", "x": from.x, "y": from.y, "to_x": to.x, "to_y": to.y})
        }
        Action::Scroll { at, dx, dy } => {
            let point = frame.to_screen(*at);
            json!({"action": "scroll", "x": point.x, "y": point.y, "dx": dx, "dy": dy})
        }
        Action::Type { text } => json!({
            "action": "type",
            "text": text,
            "method": match typing {
                Typing::Paste => "paste",
                Typing::Keys => "keys",
            },
        }),
        Action::Key { keys } => wire_keys(keys)?,
        Action::OpenApp { app } => json!({"action": "open_app", "app": app}),
        // What a fill types is not in the action; it goes to the host
        // through `fill`, marked as a secret.
        Action::Fill { .. } => bail!("a stored credential is filled in through its own request"),
        Action::Wait { .. }
        | Action::Ask { .. }
        | Action::Done { .. }
        | Action::Run { .. }
        | Action::Save { .. }
        | Action::UseScreen { .. }
        | Action::Send { .. } => {
            bail!("this action is handled by the engine and is never sent to the host")
        }
    })
}

/// A desktop that lives in the host process.
struct RemoteDesktop {
    host: Rc<RefCell<Host>>,
    typing: Typing,
    /// The apps whose windows the host is asked to leave out of captures.
    keep_out: Vec<String>,
}

/// An area as the host writes it: `x`, `y`, `w` and `h` in screen units.
fn wire_area(value: &Value) -> Option<Area> {
    let whole = |key: &str| value.get(key).and_then(Value::as_f64).filter(|n| n.is_finite());
    let (x, y, w, h) = (whole("x")?, whole("y")?, whole("w")?, whole("h")?);
    if w < 0.0 || h < 0.0 {
        return None;
    }
    // Grown to whole units, so that nothing shows at an edge.
    let (left, top) = (x.floor(), y.floor());
    let (right, bottom) = ((x + w).ceil(), (y + h).ceil());
    Some(Area { x: left as i64, y: top as i64, w: (right - left) as u32, h: (bottom - top) as u32 })
}

impl RemoteDesktop {
    /// Sends an optional request and returns the list its reply carries
    /// under `key`. `Ok(None)` when the host never said it answers such a
    /// request; an error, with the reason, when it said so and did not.
    fn optional_list(&mut self, request: &str, key: &str, wait: Duration) -> Result<Option<Vec<Value>>> {
        let mut host = self.host.borrow_mut();
        host.drain();
        if !host.can.iter().any(|name| name == request) {
            return Ok(None);
        }
        let reply = host.request(json!({"type": request}), wait)?;
        if let Some(error) = reply_error(&reply) {
            bail!("{error}");
        }
        match reply.get(key).and_then(Value::as_array) {
            Some(list) => Ok(Some(list.clone())),
            None => bail!("the reply to \"{request}\" has no \"{key}\""),
        }
    }
}

impl Desktop for RemoteDesktop {
    fn capture(&mut self) -> Result<RawCapture> {
        let mut request = json!({"type": "capture"});
        if !self.keep_out.is_empty() {
            request["without_apps"] = json!(self.keep_out);
        }
        let reply = self.host.borrow_mut().request(request, HOST_TIMEOUT)?;
        if let Some(error) = reply_error(&reply) {
            bail!("the host could not capture the screen: {error}");
        }
        let image =
            reply.get("image").and_then(Value::as_str).context("the capture reply has no \"image\"")?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(image)
            .context("the capture reply's \"image\" is not base64")?;
        let side = |key: &str| {
            reply
                .pointer(&format!("/screen/{key}"))
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
        };
        let (Some(w), Some(h)) = (side("w"), side("h")) else {
            bail!("the capture reply has no \"screen\" size");
        };
        Ok(RawCapture { bytes, screen: Size { w, h } })
    }

    fn perform(&mut self, approved: &Approved, frame: &Frame) -> Result<()> {
        // Only an approved action can reach this point: `Approved` cannot be
        // built outside the gate.
        // Pasted text that ends in a line break: the text, then Return.
        // See `before_final_break`.
        let mut actions = Vec::new();
        match approved.action() {
            Action::Type { text } if self.typing == Typing::Paste => match before_final_break(text) {
                Some(before) => {
                    if !before.is_empty() {
                        actions.push(wire_action(
                            &Action::Type { text: before.to_string() },
                            frame,
                            self.typing,
                        )?);
                    }
                    actions.push(wire_keys("return")?);
                }
                None => actions.push(wire_action(approved.action(), frame, self.typing)?),
            },
            action => actions.push(wire_action(action, frame, self.typing)?),
        }
        for action in actions {
            let reply =
                self.host.borrow_mut().request(json!({"type": "perform", "action": action}), HOST_TIMEOUT)?;
            if let Some(error) = reply_error(&reply) {
                return Err(anyhow!("{error}"));
            }
        }
        Ok(())
    }

    fn fill(&mut self, approved: &Approved, text: &crate::credentials::Secret) -> Result<()> {
        if !matches!(approved.action(), Action::Fill { .. }) {
            bail!("not a fill");
        }
        // Typed key by key, never pasted, and marked so that the host
        // keeps it out of anything it records.
        let action = json!({"action": "type", "text": text.expose(), "method": "keys", "secret": true});
        let reply =
            self.host.borrow_mut().request(json!({"type": "perform", "action": action}), HOST_TIMEOUT)?;
        if let Some(error) = reply_error(&reply) {
            return Err(anyhow!("{error}"));
        }
        Ok(())
    }

    fn keep_out(&mut self, apps: &[String]) {
        self.keep_out = apps.to_vec();
    }

    fn private_left_out(&mut self) -> bool {
        // The app takes its screenshots without them.
        true
    }

    fn password_field_focused(&mut self) -> Option<bool> {
        let mut host = self.host.borrow_mut();
        host.drain();
        if !host.can.iter().any(|name| name == "focus") {
            return None;
        }
        let reply = host.request(json!({"type": "focus"}), INSPECT_TIMEOUT).ok()?;
        if reply_error(&reply).is_some() {
            return None;
        }
        reply.get("secure").and_then(Value::as_bool)
    }

    fn key_targets(&mut self) -> clawdive_core::control::KeyTargets {
        let mut targets = clawdive_core::control::KeyTargets::default();
        let mut host = self.host.borrow_mut();
        host.drain();
        if !host.can.iter().any(|name| name == "focus") {
            return targets;
        }
        let Ok(reply) = host.request(json!({"type": "focus"}), INSPECT_TIMEOUT) else { return targets };
        // A host from before this was asked for sends neither field, and
        // nothing is known then.
        let control = |name: &str| {
            let found = reply.get(name)?;
            let text = |key: &str| found.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
            let control = Control { role: text("role"), label: text("label") };
            (!control.label.trim().is_empty()).then_some(control)
        };
        targets.focused = control("focused");
        targets.default_button = control("default_button");
        targets
    }

    fn user_input_seen(&mut self) -> bool {
        let mut host = self.host.borrow_mut();
        host.drain();
        std::mem::take(&mut host.user_input)
    }

    fn window_tree(&mut self) -> Option<WindowTree> {
        let mut host = self.host.borrow_mut();
        host.drain();
        if !host.can.iter().any(|name| name == "tree") {
            return None;
        }
        let reply = host.request(json!({"type": "tree"}), LIST_TIMEOUT).ok()?;
        if reply_error(&reply).is_some() {
            return None;
        }
        WindowTree::from_wire(&reply)
    }

    fn page_address(&mut self) -> Option<String> {
        let mut host = self.host.borrow_mut();
        host.drain();
        if !host.can.iter().any(|name| name == "page") {
            return None;
        }
        let reply = host.request(json!({"type": "page"}), INSPECT_TIMEOUT).ok()?;
        if reply_error(&reply).is_some() {
            return None;
        }
        reply.get("address").and_then(Value::as_str).filter(|address| !address.is_empty()).map(str::to_string)
    }

    fn app_id(&mut self, app: &str) -> Option<String> {
        let mut host = self.host.borrow_mut();
        host.drain();
        if !host.can.iter().any(|name| name == "app") {
            return None;
        }
        let reply = host.request(json!({"type": "app", "name": app}), INSPECT_TIMEOUT).ok()?;
        if reply_error(&reply).is_some() {
            return None;
        }
        reply
            .get("bundle")
            .and_then(Value::as_str)
            .filter(|id| crate::desktop::is_bundle_id(id))
            .map(str::to_string)
    }

    fn windows(&mut self) -> Option<Vec<Window>> {
        // A window the host describes badly makes the whole list unusable:
        // leaving it out could leave a private window unblanked.
        let windows = match self.optional_list("windows", "windows", LIST_TIMEOUT) {
            Ok(windows) => windows?,
            Err(error) => {
                // The caller only learns that the list is missing. Why it
                // is missing is said here, where it is still known.
                let text = format!("the list of windows could not be read: {error:#}");
                self.host.borrow_mut().send(json!({"type": "info", "text": text}));
                return None;
            }
        };
        windows
            .iter()
            .map(|window| {
                Some(Window {
                    app: window.get("app").and_then(Value::as_str)?.to_string(),
                    // Left empty when the host gives none, or something
                    // that is not an identifier.
                    id: window
                        .get("bundle")
                        .and_then(Value::as_str)
                        .filter(|id| crate::desktop::is_bundle_id(id))
                        .unwrap_or_default()
                        .to_string(),
                    area: wire_area(window)?,
                    covers: window.get("covers").and_then(Value::as_bool).unwrap_or(false),
                    ordinary: window.get("layer").and_then(Value::as_i64) == Some(0),
                })
            })
            .collect()
    }

    fn read_text(&mut self) -> Result<Option<Vec<TextLine>>> {
        // A host that said it can read and does not manage to has not
        // checked the capture: that is an error, and the caller does not
        // send the screenshot.
        let Some(lines) = self.optional_list("read_text", "lines", READ_TEXT_TIMEOUT)? else {
            return Ok(None);
        };
        lines
            .iter()
            .map(|line| {
                Some(TextLine {
                    text: line.get("text").and_then(Value::as_str)?.to_string(),
                    area: wire_area(line)?,
                })
            })
            .collect::<Option<Vec<_>>>()
            .map(Some)
            .context("the host described a line of text without its place on the screen")
    }

    fn control_at(&mut self, at: ScreenPoint) -> Option<Control> {
        let mut host = self.host.borrow_mut();
        // A host that has not said it answers this is not asked: it would
        // leave the request unanswered and every click would wait for it.
        host.drain();
        if !host.can.iter().any(|name| name == "inspect") {
            return None;
        }
        let reply = host.request(json!({"type": "inspect", "x": at.x, "y": at.y}), INSPECT_TIMEOUT).ok()?;
        if reply_error(&reply).is_some() {
            return None;
        }
        let text = |key: &str| reply.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        let control = Control { role: text("role"), label: text("label") };
        (!control.label.trim().is_empty()).then_some(control)
    }

    fn stop_requested(&mut self) -> bool {
        let mut host = self.host.borrow_mut();
        host.drain();
        host.stop_requested || host.closed
    }

    fn clipboard_text(&mut self) -> Option<Vec<u8>> {
        // The clipboard is the Mac's, not the host's: the engine reads it
        // as it would from a terminal.
        #[cfg(target_os = "macos")]
        {
            crate::desktop::macos::clipboard_text()
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    fn default_browser(&mut self) -> Option<String> {
        // The engine runs on the same Mac as its host, and this is in the
        // user's settings, not something only the app can see.
        #[cfg(target_os = "macos")]
        {
            crate::desktop::macos::default_browser()
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    fn stop_watch(&mut self) -> Option<crate::llm::interrupt::StopWatch> {
        // The host's `stop` waits in the inbox until somebody looks, and
        // while the model is waited for nobody else does.
        let host = self.host.clone();
        Some(Box::new(move || {
            // Asked from under a request, where the connection is not in
            // use. Were it ever, the question waits for the next moment.
            let Ok(mut host) = host.try_borrow_mut() else { return false };
            host.drain();
            host.stop_requested || host.closed
        }))
    }
}

/// A user who is reached through the host.
struct RemoteUi {
    host: Rc<RefCell<Host>>,
}

/// The `confirm` request sent to the host.
fn confirm_request(step: &Step, reason: Reason) -> Value {
    let mut request = json!({
        "type": "confirm",
        "action": step.describe_for_approval(crate::ui::PROMPT_TEXT_CHARS),
        "reason": reason.to_string(),
        "note": step.note,
    });
    // What the user's lists do not cover, so that the host can offer to
    // put it on the list for good.
    if let Some(site) = &step.off_site {
        request["site"] = json!(site);
    }
    if let Some(app) = &step.off_app {
        request["app"] = json!({"name": app.name, "right": app.needs.name()});
        if !app.id.is_empty() {
            request["app"]["bundle"] = json!(app.id);
        }
    }
    request
}

/// A `confirm` request the host has not answered yet.
struct HostConfirm {
    host: Rc<RefCell<Host>>,
    id: u64,
}

impl PendingConfirm for HostConfirm {
    fn poll(&mut self, wait: Duration) -> Option<bool> {
        match self.host.borrow_mut().poll_reply(self.id, wait) {
            Ok(Some(reply)) => Some(reply.get("approved").and_then(Value::as_bool) == Some(true)),
            Ok(None) => None,
            // A host that has gone away cannot approve anything.
            Err(_) => Some(false),
        }
    }

    fn cancel(&mut self) {
        // The host should take its prompt down. A reply that still arrives
        // is ignored, since nothing waits for this id any more.
        self.host.borrow_mut().send(json!({"type": "cancel", "id": self.id}));
    }
}

impl Ui for RemoteUi {
    fn begin_confirm<'a>(&'a mut self, step: &Step, reason: Reason) -> Option<Box<dyn PendingConfirm + 'a>> {
        let id = self.host.borrow_mut().begin(confirm_request(step, reason));
        Some(Box::new(HostConfirm { host: self.host.clone(), id }))
    }

    fn confirm(&mut self, step: &Step, reason: Reason) -> bool {
        let request = confirm_request(step, reason);
        // Only an explicit yes approves. A timeout, a closed connection or a
        // malformed reply all decline.
        match self.host.borrow_mut().request(request, USER_TIMEOUT) {
            Ok(reply) => reply.get("approved").and_then(Value::as_bool) == Some(true),
            Err(_) => false,
        }
    }

    fn ask(&mut self, question: &str) -> Option<String> {
        let reply = self
            .host
            .borrow_mut()
            .request(json!({"type": "ask", "question": question}), USER_TIMEOUT)
            .ok()?;
        reply.get("answer").and_then(Value::as_str).map(str::to_string)
    }

    fn report(&mut self, report: &Report) {
        let message = match report {
            Report::Step { number, max, note, action } => {
                json!({"type": "step", "number": number, "max": max, "action": action, "note": note})
            }
            Report::Result { ok, text } => json!({"type": "result", "ok": ok, "text": text}),
            Report::Skipped { action, reason } => {
                json!({"type": "skipped", "action": action, "reason": reason})
            }
            Report::Call { usage, model_time, request_bytes } => json!({
                "type": "call",
                "model_ms": model_time.as_millis() as u64,
                "request_bytes": request_bytes,
                "tokens": usage.map(|usage| json!({
                    "input": usage.tokens.input,
                    "cache_read": usage.tokens.cache_read,
                    "cache_write": usage.tokens.cache_write,
                    "output": usage.tokens.output,
                })),
                "cost": usage.and_then(|usage| cost_json(usage.cost)),
            }),
            Report::ModelText(text) => {
                if text.trim().is_empty() {
                    return;
                }
                json!({"type": "model_text", "text": text})
            }
            Report::Info(text) => json!({"type": "info", "text": text}),
        };
        self.host.borrow_mut().send(message);
    }
}

fn cost_json(cost: Cost) -> Option<Value> {
    let source = match cost {
        Cost::Reported(_) => "reported",
        Cost::Configured(_) => "configured",
        Cost::ListPrice(_) => "list_price",
        Cost::Unknown => return None,
    };
    Some(json!({"dollars": cost.dollars(), "source": source}))
}

fn finished(
    outcome: &Outcome,
    totals: &Totals,
    timings: &Timings,
    check: Option<&crate::completion::Completion>,
) -> Value {
    let (kind, steps, text) = match outcome {
        Outcome::Done { summary, steps } => ("done", *steps, summary.clone()),
        Outcome::StepLimit { steps } => {
            ("step_limit", *steps, format!("Reached the limit of {steps} steps."))
        }
        Outcome::Stopped { reason, steps } => ("stopped", *steps, reason.clone()),
        Outcome::Failed { error, steps } => ("failed", *steps, error.clone()),
    };
    let ms = |duration: Duration| duration.as_millis() as u64;
    json!({
        "type": "finished",
        "outcome": kind,
        "steps": steps,
        "text": text,
        "check": check.map(|check| json!({"verdict": check.verdict.name(), "note": check.note, "by": check.by})),
        "usage": {
            "calls": totals.calls,
            "input": totals.tokens.prompt(),
            "cache_read": totals.tokens.cache_read,
            "cache_write": totals.tokens.cache_write,
            "output": totals.tokens.output,
            "dollars": totals.dollars,
            "summary": totals.summary(),
        },
        "timings_ms": {
            "total": ms(timings.total),
            "model": ms(timings.model),
            "slowest_call": ms(timings.slowest_call),
            "capture": ms(timings.capture),
            "action": ms(timings.action),
            "pauses": ms(timings.settle),
            "decision": ms(timings.decision),
            "user": ms(timings.user),
            "check": ms(timings.check),
            // The same in a line, for a host that keeps a record of tasks.
            "summary": timings.summary(totals.calls),
        },
    })
}

/// A key combination as the host receives it: parsed, so that the host
/// needs no parser of its own.
fn wire_keys(keys: &str) -> Result<Value> {
    let combo = KeyCombo::parse(keys).map_err(|error| anyhow!("{error}"))?;
    let m = combo.modifiers;
    let modifiers: Vec<&str> =
        [(m.cmd, "cmd"), (m.shift, "shift"), (m.alt, "alt"), (m.ctrl, "ctrl"), (m.function, "fn")]
            .into_iter()
            .filter_map(|(held, name)| held.then_some(name))
            .collect();
    let key = match combo.key {
        Key::Char(character) => json!({"char": character.to_string()}),
        // The virtual key code is the same on every Mac keyboard, so the
        // host needs no table for named keys.
        Key::Named(named) => json!({"named": named_key(named), "mac_key_code": keymap::named(named)}),
    };
    Ok(json!({"action": "key", "keys": keys, "modifiers": modifiers, "key": key}))
}

/// Starts the server for other agents inside this engine. Its tasks come
/// in through `door`, like the host's messages.
fn serve_agents(
    config: &Config,
    options: &RunOptions,
    door: mpsc::Sender<Incoming>,
) -> Result<std::net::SocketAddr> {
    // The tasks come from another program, which may itself be acting on
    // text it read somewhere. The approval gate stays on for them.
    if config.agent.confirm == crate::config::Confirm::Never {
        bail!("it does not run with confirm = \"never\"; use \"risky\" or \"always\"");
    }
    // A token is what stands between this port and any program on the Mac.
    let token = match crate::mcp::read_token() {
        Ok(token) => token,
        Err(_) => crate::mcp::new_token()?.0,
    };
    let http = crate::mcp::HttpOptions {
        listen: config.mcp.listen.clone(),
        token,
        allow_lan: config.mcp.allow_lan,
        abandon_after: (config.mcp.abandon_after_secs > 0)
            .then(|| Duration::from_secs(config.mcp.abandon_after_secs)),
    };
    let served = crate::mcp::Options { run: options.clone(), wait_secs: crate::mcp::DEFAULT_WAIT_SECS };
    let dispatch: crate::mcp::Dispatch = std::sync::Arc::new(move |job| {
        // With the loop gone there is nobody to run it.
        if let Err(mpsc::SendError(Incoming::Job(job))) = door.send(Incoming::Job(job)) {
            job.refuse("ClawDive is shutting down.");
        }
    });
    crate::mcp::start_hosted(config, served, &http, dispatch)
}

/// Runs a task that another agent handed over, through the host: on its
/// screen, with its permissions, and stopped from there like its own. The
/// agent hears how it ended from the server it called; the host is told
/// like after a task of its own.
fn run_for_agent(
    job: crate::mcp::HostedJob,
    host: &Rc<RefCell<Host>>,
    config: &Config,
    model: &dyn Model,
    options: &RunOptions,
    lock: Option<&std::path::Path>,
) {
    if !host.borrow().can.iter().any(|name| name == "agent_tasks") {
        job.refuse("This version of the ClawDive app cannot run tasks from other agents.");
        return;
    }
    // The settings are read again before every task. With the gate
    // switched off since, there is nothing between the caller and the Mac.
    if config.agent.confirm == crate::config::Confirm::Never {
        job.refuse("ClawDive is set to confirm = \"never\", and takes no tasks from other agents that way.");
        return;
    }
    // One task at a time on the screen, whoever starts it.
    let held = lock.map(|path| crate::desktop::lock::DesktopLock::acquire(path, "a task from another agent"));
    let _held = match held.transpose() {
        Ok(held) => held,
        Err(error) => {
            job.refuse(&format!("{error:#}"));
            return;
        }
    };
    // The app says whether it is free: it may be recording, or the user
    // may be in the middle of something of theirs.
    let asked = host
        .borrow_mut()
        .request(json!({"type": "begin", "task": job.task(), "origin": "agent"}), BEGIN_TIMEOUT);
    match asked {
        Ok(reply) => {
            if let Some(error) = reply_error(&reply) {
                job.refuse(&format!("The ClawDive app did not start the task: {error}"));
                return;
            }
        }
        Err(error) => {
            job.refuse(&format!("The ClawDive app did not start the task: {error:#}"));
            return;
        }
    }
    host.borrow_mut().stop_requested = false;
    host.borrow_mut().send(models_message(model, config));
    let desktop = RemoteDesktop { host: host.clone(), typing: config.agent.typing, keep_out: Vec::new() };
    let mut screen = RemoteUi { host: host.clone() };
    let message = match job.run(config, options.clone(), model, Box::new(desktop), &mut screen) {
        Ok(came) => {
            let mut message = finished(&came.outcome, &came.totals, &came.timings, came.check.as_ref());
            message["record"] = json!(came.record);
            message
        }
        Err(error) => {
            json!({"type": "finished", "outcome": "failed", "steps": 0, "text": format!("{error:#}")})
        }
    };
    host.borrow_mut().send(message);
}

/// Sees to it that the model for the next task is the one the settings
/// name now. `started_with` are the settings of the model the engine was
/// started with, and `rebuilt` holds a model built since, with its
/// settings; it is emptied when the file names the first one again.
/// Returns what to tell the user if the model named now cannot be built;
/// the one in use stays then.
fn model_for_task(
    now: &crate::config::ModelConfig,
    started_with: &crate::config::ModelConfig,
    rebuilt: &mut Option<(crate::config::ModelConfig, Box<dyn Model>)>,
) -> Option<String> {
    let same = |a: &crate::config::ModelConfig, b: &crate::config::ModelConfig| {
        serde_json::to_value(a).ok() == serde_json::to_value(b).ok()
    };
    let in_use = rebuilt.as_ref().map_or(started_with, |(settings, _)| settings);
    if same(now, in_use) {
        return None;
    }
    if same(now, started_with) {
        *rebuilt = None;
        return None;
    }
    match crate::llm::build(now) {
        Ok(model) => {
            *rebuilt = Some((now.clone(), model));
            None
        }
        Err(error) => Some(format!(
            "the model the settings name now, {}, cannot be used ({error:#}); this task is worked by {}",
            crate::llm::describe(now),
            crate::llm::describe(in_use)
        )),
    }
}

/// What the host is told at the start of a task about the models that
/// work it: the main one, for it to show, and a line for the task's log.
fn models_message(model: &dyn Model, config: &Config) -> Value {
    let main = model.describe();
    json!({"type": "models", "text": crate::llm::jobs_line(&main, &config.models), "model": main})
}

/// Serves a host until it closes its end. `input` is read on its own thread.
///
/// `reload` reads the configuration afresh, and is asked before every
/// task: the lists of sites and apps, the private apps and the rest of
/// what a task goes by are then the ones in the file now, not the ones
/// from when the engine was started. A site blocked from a terminal while
/// the app was running was otherwise not blocked until the app restarted.
/// So is the model: if the file names another one than the one in use,
/// that one is built for the task, and the host is told which models the
/// task is worked by. A model that cannot be built leaves the one in use,
/// and the host is told why. `None` from `reload`, for a file that cannot
/// be used, keeps the last good one.
pub fn serve(
    config: &Config,
    reload: &dyn Fn() -> Option<Config>,
    model: &dyn Model,
    options: RunOptions,
    lock: Option<std::path::PathBuf>,
    input: Box<dyn BufRead + Send>,
    output: Box<dyn Write>,
) -> Result<()> {
    let host = Rc::new(RefCell::new(Host::new(input, output)));
    // The settings read again for the latest task, once there are any.
    let mut fresh: Option<Config> = None;
    // The model built since, where the file came to name another one than
    // the engine was started with, and the settings it was built from.
    let mut rebuilt: Option<(crate::config::ModelConfig, Box<dyn Model>)> = None;
    host.borrow_mut().send(json!({
        "type": "ready",
        "protocol": PROTOCOL_VERSION,
        "version": env!("CARGO_PKG_VERSION"),
        // The version with the commit it was built from, for the host to
        // show, and whether the host is to look for a newer release by
        // itself: "off", "check" or "install".
        "build": env!("CLAWDIVE_VERSION"),
        "updates": match config.app.updates {
            crate::config::Updates::Off => "off",
            crate::config::Updates::Check => "check",
            crate::config::Updates::Install => "install",
        },
        "model": model.describe(),
        "max_steps": config.agent.max_steps,
        // Whether the host is to draw a frame around the screen while a
        // task works on it.
        "screen_frame": config.app.screen_frame,
        // The shortcut the user chose for the host's task window, in the
        // form of a `key` action. Null if it does not parse.
        "shortcut": wire_keys(&config.app.shortcut).ok(),
        // The shortcut for a spoken task, in the same form. Null for none.
        "voice_shortcut": wire_keys(&config.app.voice_shortcut).ok(),
        // How a spoken task becomes text: by the host with the system's
        // own speech recognition, or by `clawdive transcribe`.
        "voice": {
            "engine": match config.voice.engine {
                crate::config::VoiceEngine::Apple => "apple",
                crate::config::VoiceEngine::Model => "model",
            },
            "language": config.voice.language,
            "on_device_only": config.voice.on_device_only,
        },
    }));

    // Where the user asked for it, other agents are served from here, so
    // that their tasks run through the app like its own.
    if config.mcp.in_app {
        let door = host.borrow().door.clone();
        // The host is told either way: an open port is something the
        // user should be able to see, and so is one that did not open.
        let message = match serve_agents(config, &options, door) {
            Ok(address) => {
                json!({"type": "agents", "serving": true, "address": format!("http://{address}/mcp")})
            }
            Err(error) => json!({"type": "agents", "serving": false, "error": format!("{error:#}")}),
        };
        host.borrow_mut().send(message);
    }

    loop {
        // Taken first: what follows uses the host itself.
        let next = host.borrow_mut().next();
        let message = match next {
            None => return Ok(()),
            Some(Next::Message(message)) => message,
            Some(Next::Job(job)) => {
                if let Some(now) = reload() {
                    fresh = Some(now);
                }
                let started_with = &config.model;
                let config = fresh.as_ref().unwrap_or(config);
                if let Some(problem) = model_for_task(&config.model, started_with, &mut rebuilt) {
                    host.borrow_mut().send(json!({"type": "info", "text": problem}));
                }
                let model = rebuilt.as_ref().map_or(model, |(_, model)| model.as_ref());
                run_for_agent(job, &host, config, model, &options, lock.as_deref());
                continue;
            }
        };
        match message.get("type").and_then(Value::as_str) {
            Some("hello") => host.borrow_mut().greet(&message),
            // Between tasks the user's own input is nobody's business.
            Some("user_input") => {}
            Some("run") => {
                let task = message.get("task").and_then(Value::as_str).unwrap_or_default().trim().to_string();
                if task.is_empty() {
                    host.borrow_mut()
                        .send(json!({"type": "info", "text": "\"run\" needs a non-empty \"task\""}));
                    continue;
                }
                host.borrow_mut().stop_requested = false;
                // The settings as they are in the file now.
                if let Some(now) = reload() {
                    fresh = Some(now);
                }
                let started_with = &config.model;
                let config = fresh.as_ref().unwrap_or(config);
                if let Some(problem) = model_for_task(&config.model, started_with, &mut rebuilt) {
                    host.borrow_mut().send(json!({"type": "info", "text": problem}));
                }
                let model = rebuilt.as_ref().map_or(model, |(_, model)| model.as_ref());
                host.borrow_mut().send(models_message(model, config));
                let mut desktop =
                    RemoteDesktop { host: host.clone(), typing: config.agent.typing, keep_out: Vec::new() };
                let mut screen = RemoteUi { host: host.clone() };
                // One task at a time on the screen, whoever starts it: a
                // task from a terminal or from another agent holds the same
                // lock. It is given back when this task is over.
                let held = lock
                    .as_deref()
                    .map(|path| crate::desktop::lock::DesktopLock::acquire(path, "a task from the Mac app"))
                    .transpose();
                let _held = match held {
                    Ok(held) => held,
                    Err(error) => {
                        host.borrow_mut().send(json!({
                            "type": "finished", "outcome": "failed", "steps": 0, "text": format!("{error:#}"),
                        }));
                        continue;
                    }
                };
                // Every approval prompt goes through the approval interface,
                // which delivers it to the host, the user's phone or both,
                // and records it. Everything else still goes to the host.
                // A task the app started on its schedule says so in every
                // prompt that leaves the Mac: nobody asked for it just now.
                let origin = if message.get("unwatched").and_then(Value::as_bool) == Some(true) {
                    crate::approval::Origin::Schedule
                } else {
                    crate::approval::Origin::App
                };
                let mut approvals = match ApprovalUi::new(&mut screen, &config.approval, &task) {
                    Ok(approvals) => approvals.with_origin(origin),
                    Err(error) => {
                        let text = format!("approvals are not available: {error:#}");
                        host.borrow_mut()
                            .send(json!({"type": "finished", "outcome": "failed", "steps": 0, "text": text}));
                        continue;
                    }
                };
                let ui: &mut dyn Ui = &mut approvals;
                // Commands run here, in the engine, not in the host: they
                // need no window, and this is where the gate is.
                let mut commands = match crate::commands::Setup::from_config(config) {
                    Ok(commands) => commands,
                    Err(error) => {
                        let text = format!("the commander's model is not available: {error:#}");
                        host.borrow_mut()
                            .send(json!({"type": "finished", "outcome": "failed", "steps": 0, "text": text}));
                        continue;
                    }
                };
                for notice in commands.notices() {
                    ui.report(&Report::Info(notice));
                }
                let commander = commands.commander.as_deref().unwrap_or(model);
                // A task the host says nobody is watching, a scheduled one
                // for instance, has its result checked.
                let options = RunOptions {
                    unwatched: message.get("unwatched").and_then(Value::as_bool) == Some(true),
                    ..options.clone()
                };
                let mut agent = Agent::new(model, &mut desktop, ui, config, options)
                    .with_commands(commander, commands.mode, &mut commands.tools)
                    .with_record(crate::record::TaskRecord::from_config(&config.record, "app"));
                let outcome = agent.run_words(&task);
                let mut message =
                    finished(&outcome, &agent.totals, &agent.timings, agent.completion.as_ref());
                // The task's id in the record, for whoever wants to look it up.
                message["record"] = json!(agent.record_trace());
                notify_finished(&config.approval, &outcome);
                host.borrow_mut().send(message);
            }
            // A stop with nothing running, or a stray reply: nothing to do.
            Some("stop") | Some("reply") => {}
            other => {
                let text = format!("unknown message type {other:?}; expected \"run\" or \"stop\"");
                host.borrow_mut().send(json!({"type": "info", "text": text}));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawdive_core::action::ModelPoint;
    use clawdive_core::geometry::CoordSpace;

    fn frame() -> Frame {
        Frame {
            space: CoordSpace::ImagePixels,
            image: Size { w: 1000, h: 500 },
            screen: Size { w: 2000, h: 1000 },
        }
    }

    fn wire(action: Action) -> Value {
        wire_action(&action, &frame(), Typing::Paste).unwrap()
    }

    #[test]
    fn the_model_for_a_task_is_the_one_the_settings_name_now() {
        use crate::config::{ModelConfig, Provider};
        let named = |model: &str| ModelConfig {
            provider: Provider::Openai,
            base_url: "http://127.0.0.1:9/v1".into(),
            model: model.into(),
            ..ModelConfig::default()
        };
        let started_with = named("first");
        let mut rebuilt = None;
        // Unchanged: nothing is built.
        assert_eq!(model_for_task(&named("first"), &started_with, &mut rebuilt), None);
        assert!(rebuilt.is_none());
        // Another model is built, once.
        assert_eq!(model_for_task(&named("second"), &started_with, &mut rebuilt), None);
        let (settings, model) = rebuilt.as_ref().unwrap();
        assert_eq!(settings.model, "second");
        assert_eq!(model.describe(), "openai-compatible:second at http://127.0.0.1:9/v1");
        let first_build = std::ptr::from_ref(model.as_ref()).cast::<()>();
        assert_eq!(model_for_task(&named("second"), &started_with, &mut rebuilt), None);
        assert_eq!(std::ptr::from_ref(rebuilt.as_ref().unwrap().1.as_ref()).cast::<()>(), first_build);
        // One that cannot be built leaves the one in use, and says so.
        let broken =
            ModelConfig { api_key_env: "CLAWDIVE_TEST_KEY_THAT_IS_NOT_SET".into(), ..named("third") };
        if crate::llm::build(&broken).is_err() {
            let problem = model_for_task(&broken, &started_with, &mut rebuilt).unwrap();
            assert!(
                problem.contains("openai-compatible:third") && problem.contains("cannot be used"),
                "{problem}"
            );
            assert!(
                problem.ends_with("this task is worked by openai-compatible:second at http://127.0.0.1:9/v1")
            );
            assert_eq!(rebuilt.as_ref().unwrap().0.model, "second");
        }
        // The first one again: the engine's own, and nothing is kept.
        assert_eq!(model_for_task(&named("first"), &started_with, &mut rebuilt), None);
        assert!(rebuilt.is_none());
    }

    #[test]
    fn pointer_actions_are_sent_in_screen_points() {
        let at = ModelPoint { x: 100, y: 50 };
        assert_eq!(
            wire(Action::Click { at, button: Button::Right, count: 2 }),
            json!({"action": "click", "x": 201, "y": 101, "button": "right", "count": 2})
        );
        assert_eq!(wire(Action::Move { at }), json!({"action": "move", "x": 201, "y": 101}));
        assert_eq!(
            wire(Action::Drag { from: at, to: ModelPoint { x: 0, y: 0 } }),
            json!({"action": "drag", "x": 201, "y": 101, "to_x": 1, "to_y": 1})
        );
        assert_eq!(
            wire(Action::Scroll { at, dx: 0, dy: -3 }),
            json!({"action": "scroll", "x": 201, "y": 101, "dx": 0, "dy": -3})
        );
    }

    #[test]
    fn keys_are_sent_parsed() {
        assert_eq!(
            wire(Action::Key { keys: "Command+Shift+4".into() }),
            json!({"action": "key", "keys": "Command+Shift+4", "modifiers": ["cmd", "shift"], "key": {"char": "4"}})
        );
        assert_eq!(
            wire(Action::Key { keys: "ctrl+Page_Down".into() }),
            json!({
                "action": "key", "keys": "ctrl+Page_Down", "modifiers": ["ctrl"],
                "key": {"named": "page_down", "mac_key_code": 0x79}
            })
        );
        assert_eq!(wire(Action::Key { keys: "f5".into() })["key"]["named"], "f5");
    }

    #[test]
    fn text_carries_the_typing_method() {
        assert_eq!(
            wire(Action::Type { text: "hé".into() }),
            json!({"action": "type", "text": "hé", "method": "paste"})
        );
        let keys = wire_action(&Action::Type { text: "a".into() }, &frame(), Typing::Keys).unwrap();
        assert_eq!(keys["method"], "keys");
        assert_eq!(
            wire(Action::OpenApp { app: "Notes".into() }),
            json!({"action": "open_app", "app": "Notes"})
        );
    }

    #[test]
    fn engine_only_actions_are_never_sent() {
        for action in [
            Action::Wait { ms: 1 },
            Action::Ask { question: "q".into() },
            Action::Done { summary: "s".into(), achieved: true },
        ] {
            assert!(wire_action(&action, &frame(), Typing::Paste).is_err());
        }
    }

    #[test]
    fn reply_errors() {
        assert_eq!(reply_error(&json!({"ok": true})), None);
        assert_eq!(reply_error(&json!({})), None);
        assert_eq!(reply_error(&json!({"ok": false, "error": "no window"})), Some("no window".into()));
        assert!(reply_error(&json!({"ok": false})).is_some());
    }
}
