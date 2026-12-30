//! The actions a model may request, and their parser.
//!
//! Models send one flat JSON object per step, either as the arguments of the
//! `computer` tool or as bare JSON in their reply. [`Action::from_json`] is the
//! single place that turns that object into a typed [`Action`]. Coordinates
//! stay in the model's own coordinate space here; [`crate::geometry`] maps
//! them to the screen.

use crate::apps::Right;
use serde_json::Value;
use std::fmt;

/// Longest text a single `type` action may carry.
pub const MAX_TYPE_CHARS: usize = 4000;
/// Longest pause a single `wait` action may request, in milliseconds.
pub const MAX_WAIT_MS: u64 = 30_000;
/// Largest scroll distance per action, in lines.
pub const MAX_SCROLL_LINES: i32 = 50;

/// A point in the model's coordinate space (not yet mapped to the screen).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelPoint {
    /// Horizontal coordinate as the model wrote it.
    pub x: i64,
    /// Vertical coordinate as the model wrote it.
    pub y: i64,
}

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    /// Primary button.
    Left,
    /// Secondary button.
    Right,
    /// Middle button.
    Middle,
}

/// One step the model wants to take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Click at a point. `count` is 1, 2 or 3.
    Click {
        /// Where to click.
        at: ModelPoint,
        /// Which button.
        button: Button,
        /// Single, double or triple click.
        count: u8,
    },
    /// Move the pointer without clicking.
    Move {
        /// Where to move.
        at: ModelPoint,
    },
    /// Press at `from`, drag to `to`, release.
    Drag {
        /// Start of the drag.
        from: ModelPoint,
        /// End of the drag.
        to: ModelPoint,
    },
    /// Scroll with the pointer at a point. Positive `dy` scrolls down,
    /// positive `dx` scrolls right; both are in lines.
    Scroll {
        /// Where the pointer should be.
        at: ModelPoint,
        /// Horizontal distance in lines.
        dx: i32,
        /// Vertical distance in lines.
        dy: i32,
    },
    /// Type text into the focused control.
    Type {
        /// The text to type.
        text: String,
    },
    /// Press a key or a key combination such as `cmd+shift+4`.
    Key {
        /// The combination, as written by the model.
        keys: String,
    },
    /// Launch or focus an application by name.
    OpenApp {
        /// The application's name, such as `Safari`.
        app: String,
    },
    /// Pause before the next screenshot.
    Wait {
        /// How long to wait, in milliseconds.
        ms: u64,
    },
    /// Ask the user a question and wait for the answer.
    Ask {
        /// The question to show.
        question: String,
    },
    /// Finish the task.
    Done {
        /// What was accomplished, or why the task stopped.
        summary: String,
        /// Whether the model says the task was achieved. `false` only when
        /// it says so itself; a reply that leaves it out counts as achieved.
        achieved: bool,
    },
    /// Run a command-line program the user has listed. It is started
    /// directly with these arguments, never through a shell.
    Run {
        /// The program's name, as the user listed it.
        program: String,
        /// Its arguments, one per element.
        args: Vec<String>,
    },
    /// Give up on command-line tools for this task and continue on the
    /// screen.
    UseScreen {
        /// Why the screen is needed, and what was done so far.
        reason: String,
    },
    /// Fill in a part of a credential the user has stored, into the field
    /// that has the keyboard's focus. The action names the credential; it
    /// never holds what is filled in, and the model never learns it.
    Fill {
        /// The name the user stored the credential under.
        credential: String,
        /// Which part of it.
        part: FillPart,
    },
    /// Write the text on the clipboard to a file. The text goes from the
    /// clipboard to the file on the machine; it is not sent to a model.
    Save {
        /// Where to, as the model wrote it: `~/Downloads/alerts/a.yaml`.
        path: String,
    },
    /// Send to a model what the privacy check on this machine did not
    /// clear. Never part of a model's reply: the engine puts it to the
    /// user, as a question, before anything is sent.
    Send {
        /// What would be sent, in words: "what Messages shows on the
        /// screen", with what the check said about it.
        what: String,
        /// The model it would go to.
        to: String,
    },
}

/// A part of a stored credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillPart {
    /// The user name. Not a secret: it shows on the screen once filled in.
    Username,
    /// The password. Filled into a password field only.
    Password,
}

impl FillPart {
    /// The part as the model writes it and as prompts name it.
    pub fn name(self) -> &'static str {
        match self {
            FillPart::Username => "username",
            FillPart::Password => "password",
        }
    }
}

/// Whether `name` can name a stored credential: 1 to 40 lower-case
/// letters, digits and dashes, not starting or ending with a dash.
pub fn is_credential_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

/// Most arguments one command may have.
pub const MAX_RUN_ARGS: usize = 64;
/// Most characters in one command, program and arguments together.
pub const MAX_RUN_CHARS: usize = 16_000;

/// One word of a command as a person would write it: bare where that is
/// unambiguous, quoted otherwise.
fn shown(word: &str) -> String {
    let plain =
        !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c));
    if plain {
        word.to_string()
    } else {
        format!("{word:?}")
    }
}

/// A command as a person would write it.
fn command_line(program: &str, args: &[String]) -> String {
    let mut line = shown(program);
    for arg in args {
        line.push(' ');
        line.push_str(&shown(arg));
    }
    line
}

impl Action {
    /// Whether executing this action changes anything outside the agent.
    ///
    /// `Wait`, `Ask` and `Done` never reach the desktop, and `Move` only moves
    /// the pointer.
    pub fn touches_desktop(&self) -> bool {
        !matches!(
            self,
            Action::Wait { .. }
                | Action::Ask { .. }
                | Action::Done { .. }
                | Action::UseScreen { .. }
                | Action::Send { .. }
        )
    }

    /// A one-line description for logs and confirmation prompts.
    pub fn describe(&self) -> String {
        match self {
            Action::Click { at, button, count } => {
                let kind = match count {
                    2 => "double-click",
                    3 => "triple-click",
                    _ => "click",
                };
                let button = match button {
                    Button::Left => "",
                    Button::Right => " (right button)",
                    Button::Middle => " (middle button)",
                };
                format!("{kind}{button} at ({}, {})", at.x, at.y)
            }
            Action::Move { at } => format!("move pointer to ({}, {})", at.x, at.y),
            Action::Drag { from, to } => {
                format!("drag from ({}, {}) to ({}, {})", from.x, from.y, to.x, to.y)
            }
            Action::Scroll { at, dx, dy } => {
                format!("scroll dx={dx} dy={dy} at ({}, {})", at.x, at.y)
            }
            Action::Type { text } => format!("type {:?}", truncate(text, 120)),
            Action::Key { keys } => format!("press {keys}"),
            Action::OpenApp { app } => format!("open app {app:?}"),
            Action::Fill { credential, part } => {
                format!("fill in the {} of the stored credential {credential:?}", part.name())
            }
            Action::Wait { ms } => format!("wait {ms} ms"),
            Action::Ask { question } => format!("ask the user: {}", truncate(question, 200)),
            Action::Done { summary, .. } => format!("done: {}", truncate(summary, 200)),
            Action::Run { program, args } => format!("run {}", truncate(&command_line(program, args), 160)),
            Action::UseScreen { reason } => format!("continue on the screen: {}", truncate(reason, 200)),
            Action::Save { path } => format!("save the clipboard as {:?}", truncate(path, 200)),
            Action::Send { what, to } => format!("send {} to {}", truncate(what, 400), truncate(to, 80)),
        }
    }

    /// The action as an approval prompt shows it.
    ///
    /// [`Action::describe`] cuts typed text short, which suits a progress
    /// line. Someone asked to allow the text must see it: here it is shown
    /// whole up to `max_chars`, and when it is longer the description says
    /// how much is left out, so that nobody allows text they believe they
    /// have read in full.
    pub fn describe_for_approval(&self, max_chars: usize) -> String {
        match self {
            Action::Type { text } => {
                // One line break at the end is the Return key. It is said
                // in words: spelt out as two characters after the text, it
                // is not read as "and then it is submitted".
                let line = text
                    .strip_suffix("\r\n")
                    .or_else(|| text.strip_suffix('\n'))
                    .or_else(|| text.strip_suffix('\r'))
                    .filter(|line| !line.contains(['\n', '\r']));
                let (body, then) = match line {
                    Some(line) => (line, ", then press Return"),
                    None => (text.as_str(), ""),
                };
                let total = body.chars().count();
                if total <= max_chars {
                    return format!("type {body:?}{then}");
                }
                let shown: String = body.chars().take(max_chars).collect();
                format!(
                    "type {shown:?} and {} more characters that are NOT shown here{then}",
                    total - max_chars
                )
            }
            Action::Run { program, args } => {
                // A script of several lines is shown as it is written. On
                // one line, with its line breaks and quotes spelt out, it
                // cannot be read, and this is what the user approves.
                if let Some((script, before)) = args.split_last().filter(|(last, _)| last.contains('\n')) {
                    let head = command_line(program, before);
                    let total = script.chars().count();
                    if total <= max_chars {
                        return format!("run {head} with this script:\n{script}\n");
                    }
                    let shown: String = script.chars().take(max_chars).collect();
                    return format!(
                        "run {head} with this script:\n{shown}\n… and {} more characters that are NOT \
                         shown here\n",
                        total - max_chars
                    );
                }
                let line = command_line(program, args);
                let total = line.chars().count();
                if total <= max_chars {
                    return format!("run {line}");
                }
                let shown: String = line.chars().take(max_chars).collect();
                format!("run {shown} and {} more characters that are NOT shown here", total - max_chars)
            }
            other => other.describe(),
        }
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// A parsed model step: the action plus what the model said about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// The action to take.
    pub action: Action,
    /// The model declared this action consequential (sends, deletes, pays,
    /// posts, changes settings and the like).
    pub declared_consequential: bool,
    /// The model's short explanation, shown to the user.
    pub note: Option<String>,
    /// What the desktop says a click lands on, such as `the button "Send"`,
    /// for the approval prompt. Filled in by the agent from the desktop's
    /// answer, never from the model's reply.
    pub lands_on: Option<String>,
    /// The web site the step would use, if the user's lists of sites do not
    /// cover it, for the approval prompt. Filled in by the agent.
    pub off_site: Option<String>,
    /// The app the step would be done in, if the user's list of apps does
    /// not cover that use, for the approval prompt. Filled in by the agent.
    pub off_app: Option<OffApp>,
    /// Something the user should know before they answer, said on a line
    /// of its own at the end of the prompt: that a script holds a word
    /// which sends or deletes, for one. Filled in by the agent.
    pub caution: Option<String>,
}

/// An app, and a use of it that the user's list does not cover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffApp {
    /// The app's name.
    pub name: String,
    /// The app's bundle identifier, or empty where it is not known. The
    /// prompt names the app; a host that offers to list it for good lists
    /// it by this.
    pub id: String,
    /// The right the step needs there.
    pub needs: Right,
    /// The right the user's list gives the app. `None` if it is not listed.
    pub listed: Option<Right>,
}

/// Splits typed text that ends in a line break into the text before it.
///
/// Typed key by key, a final line break is the Return key: it submits a
/// search, loads an address, sends a message. Pasted, it is a character
/// that most single-line fields drop, and nothing is submitted. A desktop
/// that pastes therefore enters the text before the break and then presses
/// Return, so that the same action does the same thing either way, and
/// does what the approval gate assumed when it let it through.
///
/// `None` if the text does not end in a line break.
pub fn before_final_break(text: &str) -> Option<&str> {
    text.strip_suffix("\r\n").or_else(|| text.strip_suffix('\n')).or_else(|| text.strip_suffix('\r'))
}

/// Why a model's JSON could not be turned into an [`Action`].
///
/// The message is sent back to the model, so it says what to fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub String);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ParseError {}

fn err<T>(message: impl Into<String>) -> Result<T, ParseError> {
    Err(ParseError(message.into()))
}

/// Most actions accepted in one call before the call is rejected outright.
/// Far above what runs (see [`crate::batch::MAX_BATCH`]); this only bounds
/// the work done on a runaway reply.
const MAX_LISTED: usize = 32;

impl Step {
    /// The action as an approval prompt shows it: [`Action::describe_for_approval`],
    /// followed by what the desktop says a click lands on, where it could tell.
    pub fn describe_for_approval(&self, max_chars: usize) -> String {
        self.with_target(self.action.describe_for_approval(max_chars))
    }

    /// The action in a line, [`Action::describe`], followed by what the
    /// desktop says a click lands on.
    pub fn describe(&self) -> String {
        self.with_target(self.action.describe())
    }

    fn with_target(&self, action: String) -> String {
        let mut text = match &self.lands_on {
            // A key does not land on anything; it presses what has the
            // focus, or the window's default button.
            Some(target) if !matches!(self.action, Action::Click { .. }) => {
                format!("{action}, which presses {target}")
            }
            Some(target) => format!("{action}, on {target}"),
            None => action,
        };
        if let Some(app) = &self.off_app {
            // An action that opens the app has named it already.
            if !matches!(self.action, Action::OpenApp { .. }) {
                text.push_str(&format!(", in {}", app.name));
            }
            text.push_str(match app.listed {
                Some(Right::Read) => ", which your list of apps allows for reading only",
                // Listed for everything, nothing goes beyond it; said for
                // completeness.
                Some(Right::Full) => ", which is on your list of apps",
                None => ", which is not on your list of apps",
            });
        }
        if let Some(site) = &self.off_site {
            text.push_str(&format!(", at {site}, which is not on your list of sites"));
        }
        // After a script shown on lines of its own, what the lists say
        // stands on a line of its own too.
        if let Some((script, about)) = text.rsplit_once("\n, ") {
            text = format!("{script}\n({about})");
        }
        if let Some(caution) = &self.caution {
            text = format!("{}\n{caution}", text.trim_end());
        }
        text
    }

    /// Parses what a model sends in one call: either `{"actions": [...]}`
    /// with one object per action, or a single action object.
    ///
    /// If any action is malformed the whole call is rejected, so a plan is
    /// never run in part because of a typo in the middle of it.
    pub fn list_from_json(value: &Value) -> Result<Vec<Step>, ParseError> {
        let Some(actions) = value.get("actions") else {
            return Step::from_json(value).map(|step| vec![step]);
        };
        let Some(actions) = actions.as_array() else {
            return err("\"actions\" must be an array of action objects");
        };
        if actions.is_empty() {
            return err("\"actions\" must contain at least one action");
        }
        if actions.len() > MAX_LISTED {
            return err(format!("too many actions in one call ({}); send a few at a time", actions.len()));
        }
        actions
            .iter()
            .enumerate()
            .map(|(index, action)| {
                Step::from_json(action)
                    .map_err(|error| ParseError(format!("action {}: {}", index + 1, error.0)))
            })
            .collect()
    }

    /// Parses the flat JSON object a model sends for one action.
    pub fn from_json(value: &Value) -> Result<Step, ParseError> {
        let Some(object) = value.as_object() else {
            return err("expected a JSON object with an \"action\" field");
        };
        let Some(name) = object.get("action").and_then(Value::as_str) else {
            return err("missing string field \"action\"");
        };
        let name = name.trim().to_ascii_lowercase();

        let action = match name.as_str() {
            "click" | "left_click" => {
                Action::Click { at: point(value, "x", "y")?, button: button(value)?, count: count(value)? }
            }
            "double_click" => Action::Click { at: point(value, "x", "y")?, button: Button::Left, count: 2 },
            "triple_click" => Action::Click { at: point(value, "x", "y")?, button: Button::Left, count: 3 },
            "right_click" => Action::Click { at: point(value, "x", "y")?, button: Button::Right, count: 1 },
            "move" | "mouse_move" => Action::Move { at: point(value, "x", "y")? },
            "drag" => Action::Drag { from: point(value, "x", "y")?, to: point(value, "to_x", "to_y")? },
            "scroll" => {
                let dx = lines(value, "dx")?;
                let dy = lines(value, "dy")?;
                if dx == 0 && dy == 0 {
                    return err("scroll needs a non-zero \"dy\" (or \"dx\"), in lines");
                }
                Action::Scroll { at: point(value, "x", "y")?, dx, dy }
            }
            "type" => {
                let text = string(value, "text")?;
                if text.is_empty() {
                    return err("\"text\" must not be empty");
                }
                if text.chars().count() > MAX_TYPE_CHARS {
                    return err(format!("\"text\" is longer than {MAX_TYPE_CHARS} characters; split it up"));
                }
                Action::Type { text }
            }
            "key" | "keypress" => {
                let keys = string(value, "keys")?;
                crate::keys::KeyCombo::parse(&keys).map_err(|e| ParseError(e.to_string()))?;
                Action::Key { keys }
            }
            "open_app" => {
                let app = string(value, "app")?;
                let app = app.trim().to_string();
                if app.is_empty() {
                    return err("\"app\" must not be empty");
                }
                // The name is passed to a launcher as an argument. Refusing a
                // leading dash and control characters keeps it a plain name.
                if app.starts_with('-') || app.chars().any(char::is_control) || app.len() > 200 {
                    return err("\"app\" must be a plain application name such as \"Safari\"");
                }
                Action::OpenApp { app }
            }
            "wait" => {
                let ms = match value.get("ms") {
                    None | Some(Value::Null) => 1000,
                    Some(v) => match integer(v) {
                        Some(ms) if ms >= 0 => ms as u64,
                        _ => return err("\"ms\" must be a non-negative integer"),
                    },
                };
                Action::Wait { ms: ms.min(MAX_WAIT_MS) }
            }
            "ask" => Action::Ask { question: string(value, "question")? },
            "done" => Action::Done {
                summary: match value.get("summary") {
                    Some(Value::String(s)) => s.clone(),
                    _ => String::new(),
                },
                achieved: value.get("achieved") != Some(&Value::Bool(false)),
            },
            "run" => {
                let (program, args) = command(value)?;
                Action::Run { program, args }
            }
            "fill" => {
                let credential = string(value, "credential")?.trim().to_lowercase();
                if !is_credential_name(&credential) {
                    return err("\"credential\" must be the name of a stored credential, as it was listed");
                }
                let part = match string(value, "part")?.trim().to_lowercase().as_str() {
                    "username" | "user" | "user name" | "login" | "email" => FillPart::Username,
                    "password" => FillPart::Password,
                    _ => return err("\"part\" must be \"username\" or \"password\""),
                };
                Action::Fill { credential, part }
            }
            "save" => {
                let path = string(value, "path")?.trim().to_string();
                if path.is_empty() {
                    return err("\"path\" must name the file to write, such as ~/Downloads/notes.txt");
                }
                Action::Save { path }
            }
            "use_screen" => Action::UseScreen {
                reason: match value.get("reason") {
                    Some(Value::String(s)) => s.clone(),
                    _ => String::new(),
                },
            },
            other => {
                return err(format!(
                    "unknown action {other:?}; use one of: click, move, drag, scroll, type, key, \
                     open_app, fill, save, wait, ask, done, run, use_screen"
                ))
            }
        };

        let declared_consequential = match value.get("consequential") {
            Some(Value::Bool(flag)) => *flag,
            // Weak models write "true" or 1. Anything that is not a clear
            // "no" counts as a declaration: over-asking is the safe mistake.
            Some(Value::String(s)) => !matches!(s.trim().to_ascii_lowercase().as_str(), "false" | "no" | ""),
            Some(Value::Number(n)) => n.as_f64() != Some(0.0),
            _ => false,
        };
        let note = match value.get("note") {
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
            _ => None,
        };

        Ok(Step {
            action,
            declared_consequential,
            note,
            lands_on: None,
            off_site: None,
            off_app: None,
            caution: None,
        })
    }
}

/// Reads an integer from a JSON number or a numeric string, rounding floats.
/// Reads the `command` of a `run` action: a list of strings, the program
/// first. A single string is refused rather than split, because splitting
/// is what a shell does, and no shell is involved.
fn command(value: &Value) -> Result<(String, Vec<String>), ParseError> {
    let words = match value.get("command") {
        Some(Value::Array(words)) => words,
        Some(Value::String(_)) => {
            return err(
                "\"command\" must be a list of strings, the program first and one argument per element, \
                 such as [\"gog\", \"gmail\", \"search\", \"from:sam\"]. No shell runs it, so a single \
                 string is not split",
            )
        }
        _ => return err("\"run\" needs \"command\": a list of strings, the program first"),
    };
    let mut parts = Vec::with_capacity(words.len());
    for word in words {
        match word {
            Value::String(text) if !text.contains('\0') => parts.push(text.clone()),
            _ => return err("every element of \"command\" must be a string"),
        }
    }
    if parts.is_empty() {
        return err("\"command\" must not be empty");
    }
    let program = parts.remove(0);
    // A name from the user's list, not a path and not an option.
    let plain = !program.is_empty()
        && program.len() <= 64
        && !program.starts_with('-')
        && program.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c));
    if !plain {
        return err("the first element of \"command\" must be the name of a listed program, not a path");
    }
    if parts.len() > MAX_RUN_ARGS {
        return err(format!("a command takes at most {MAX_RUN_ARGS} arguments"));
    }
    let total = program.chars().count() + parts.iter().map(|part| part.chars().count()).sum::<usize>();
    if total > MAX_RUN_CHARS {
        return err(format!("the command is longer than {MAX_RUN_CHARS} characters"));
    }
    Ok((program, parts))
}

fn integer(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(i)
            } else if let Some(u) = n.as_u64() {
                Some(i64::try_from(u).unwrap_or(i64::MAX))
            } else {
                let f = n.as_f64()?;
                if f.is_finite() {
                    // `as` saturates at the i64 range, which is what we want.
                    Some(f.round() as i64)
                } else {
                    None
                }
            }
        }
        Value::String(s) => {
            let s = s.trim();
            s.parse::<i64>().ok().or_else(|| {
                let f = s.parse::<f64>().ok()?;
                f.is_finite().then(|| f.round() as i64)
            })
        }
        _ => None,
    }
}

fn point(value: &Value, x_key: &str, y_key: &str) -> Result<ModelPoint, ParseError> {
    let x = value.get(x_key).and_then(integer);
    let y = value.get(y_key).and_then(integer);
    match (x, y) {
        (Some(x), Some(y)) => Ok(ModelPoint { x, y }),
        _ => err(format!("missing integer fields \"{x_key}\" and \"{y_key}\"")),
    }
}

fn string(value: &Value, key: &str) -> Result<String, ParseError> {
    match value.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        _ => err(format!("missing string field \"{key}\"")),
    }
}

fn button(value: &Value) -> Result<Button, ParseError> {
    match value.get("button") {
        None | Some(Value::Null) => Ok(Button::Left),
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "left" | "" => Ok(Button::Left),
            "right" => Ok(Button::Right),
            "middle" => Ok(Button::Middle),
            other => err(format!("unknown button {other:?}; use left, right or middle")),
        },
        _ => err("\"button\" must be \"left\", \"right\" or \"middle\""),
    }
}

fn count(value: &Value) -> Result<u8, ParseError> {
    match value.get("count") {
        None | Some(Value::Null) => Ok(1),
        Some(v) => match integer(v) {
            Some(n @ 1..=3) => Ok(n as u8),
            _ => err("\"count\" must be 1, 2 or 3"),
        },
    }
}

fn lines(value: &Value, key: &str) -> Result<i32, ParseError> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(0),
        Some(v) => match integer(v) {
            Some(n) => {
                let max = i64::from(MAX_SCROLL_LINES);
                Ok(n.clamp(-max, max) as i32)
            }
            None => err(format!("\"{key}\" must be an integer number of lines")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(value: Value) -> Result<Step, ParseError> {
        Step::from_json(&value)
    }

    #[test]
    fn a_final_line_break_is_told_apart_from_the_text_before_it() {
        assert_eq!(before_final_break("odd lots transcript\n"), Some("odd lots transcript"));
        assert_eq!(before_final_break("https://example.com\r\n"), Some("https://example.com"));
        assert_eq!(before_final_break("\n"), Some(""));
        // Only the last break is taken off: the ones inside stay text.
        assert_eq!(before_final_break("one\ntwo\n\n"), Some("one\ntwo\n"));
        assert_eq!(before_final_break("no break"), None);
        assert_eq!(before_final_break("break\ninside"), None);
        assert_eq!(before_final_break(""), None);
    }

    #[test]
    fn parses_click_with_defaults() {
        let step = parse(json!({"action": "click", "x": 10, "y": 20})).unwrap();
        assert_eq!(
            step.action,
            Action::Click { at: ModelPoint { x: 10, y: 20 }, button: Button::Left, count: 1 }
        );
        assert!(!step.declared_consequential);
        assert_eq!(step.note, None);
    }

    #[test]
    fn accepts_float_and_string_coordinates() {
        let step = parse(json!({"action": "click", "x": 10.6, "y": "20"})).unwrap();
        assert_eq!(
            step.action,
            Action::Click { at: ModelPoint { x: 11, y: 20 }, button: Button::Left, count: 1 }
        );
    }

    #[test]
    fn aliases_map_to_click() {
        let step = parse(json!({"action": "double_click", "x": 1, "y": 2})).unwrap();
        assert!(matches!(step.action, Action::Click { count: 2, button: Button::Left, .. }));
        let step = parse(json!({"action": "right_click", "x": 1, "y": 2})).unwrap();
        assert!(matches!(step.action, Action::Click { count: 1, button: Button::Right, .. }));
    }

    #[test]
    fn rejects_bad_count_and_button() {
        assert!(parse(json!({"action": "click", "x": 1, "y": 2, "count": 4})).is_err());
        assert!(parse(json!({"action": "click", "x": 1, "y": 2, "button": "side"})).is_err());
    }

    #[test]
    fn missing_coordinates_are_an_error() {
        let error = parse(json!({"action": "click", "x": 1})).unwrap_err();
        assert!(error.0.contains("\"x\" and \"y\""));
    }

    #[test]
    fn scroll_clamps_and_requires_distance() {
        let step = parse(json!({"action": "scroll", "x": 1, "y": 2, "dy": 9000})).unwrap();
        assert_eq!(
            step.action,
            Action::Scroll { at: ModelPoint { x: 1, y: 2 }, dx: 0, dy: MAX_SCROLL_LINES }
        );
        assert!(parse(json!({"action": "scroll", "x": 1, "y": 2})).is_err());
    }

    #[test]
    fn type_limits_length() {
        assert!(parse(json!({"action": "type", "text": ""})).is_err());
        let long = "a".repeat(MAX_TYPE_CHARS + 1);
        assert!(parse(json!({"action": "type", "text": long})).is_err());
        assert!(parse(json!({"action": "type", "text": "hello"})).is_ok());
    }

    #[test]
    fn key_combo_is_validated() {
        assert!(parse(json!({"action": "key", "keys": "cmd+c"})).is_ok());
        assert!(parse(json!({"action": "key", "keys": "cmd+notakey"})).is_err());
    }

    #[test]
    fn open_app_rejects_option_like_names() {
        assert!(parse(json!({"action": "open_app", "app": "Safari"})).is_ok());
        assert!(parse(json!({"action": "open_app", "app": "-a"})).is_err());
        assert!(parse(json!({"action": "open_app", "app": "  "})).is_err());
        assert!(parse(json!({"action": "open_app", "app": "Sa\nfari"})).is_err());
    }

    #[test]
    fn a_fill_names_a_credential_and_a_part_and_nothing_else() {
        let filled = parse(json!({"action": "fill", "credential": " GitHub ", "part": "Password"})).unwrap();
        assert_eq!(filled.action, Action::Fill { credential: "github".into(), part: FillPart::Password });
        assert_eq!(filled.action.describe(), "fill in the password of the stored credential \"github\"");
        assert!(filled.action.touches_desktop());
        let user = parse(json!({"action": "fill", "credential": "work-mail", "part": "username"})).unwrap();
        assert_eq!(user.action, Action::Fill { credential: "work-mail".into(), part: FillPart::Username });
        for wrong in [
            json!({"action": "fill", "credential": "github"}),
            json!({"action": "fill", "part": "password"}),
            json!({"action": "fill", "credential": "github", "part": "token"}),
            json!({"action": "fill", "credential": "two words", "part": "password"}),
            json!({"action": "fill", "credential": "-x", "part": "password"}),
            json!({"action": "fill", "credential": "../x", "part": "password"}),
            json!({"action": "fill", "credential": "", "part": "password"}),
        ] {
            assert!(parse(wrong.clone()).is_err(), "{wrong}");
        }
        assert!(is_credential_name("a") && is_credential_name("bank-2"));
        assert!(
            !is_credential_name("A") && !is_credential_name("a_b") && !is_credential_name(&"a".repeat(41))
        );
    }

    #[test]
    fn wait_defaults_and_clamps() {
        assert_eq!(parse(json!({"action": "wait"})).unwrap().action, Action::Wait { ms: 1000 });
        assert_eq!(
            parse(json!({"action": "wait", "ms": 999_999})).unwrap().action,
            Action::Wait { ms: MAX_WAIT_MS }
        );
        assert!(parse(json!({"action": "wait", "ms": -1})).is_err());
    }

    #[test]
    fn consequential_flag_is_lenient_towards_asking() {
        let on = [json!(true), json!("true"), json!("yes"), json!(1), json!("maybe")];
        for flag in on {
            let step = parse(json!({"action": "key", "keys": "return", "consequential": flag})).unwrap();
            assert!(step.declared_consequential);
        }
        let off = [json!(false), json!("false"), json!("no"), json!(0), json!(null)];
        for flag in off {
            let step = parse(json!({"action": "key", "keys": "return", "consequential": flag})).unwrap();
            assert!(!step.declared_consequential);
        }
    }

    #[test]
    fn unknown_action_lists_the_valid_ones() {
        let error = parse(json!({"action": "teleport"})).unwrap_err();
        assert!(error.0.contains("open_app"));
        assert!(parse(json!("click")).is_err());
        assert!(parse(json!({"x": 1})).is_err());
    }

    #[test]
    fn lists_of_actions() {
        let steps = Step::list_from_json(&json!({"actions": [
            {"action": "open_app", "app": "Notes", "note": "Open it"},
            {"action": "key", "keys": "cmd+n"},
            {"action": "type", "text": "hi", "consequential": true}
        ]}))
        .unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].action, Action::OpenApp { app: "Notes".into() });
        assert_eq!(steps[0].note.as_deref(), Some("Open it"));
        assert!(steps[2].declared_consequential && !steps[1].declared_consequential);

        // A single action object is still accepted.
        let single = Step::list_from_json(&json!({"action": "wait", "ms": 5})).unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].action, Action::Wait { ms: 5 });
    }

    #[test]
    fn a_bad_action_rejects_the_whole_list() {
        let error = Step::list_from_json(&json!({"actions": [
            {"action": "key", "keys": "cmd+n"},
            {"action": "click", "x": 1}
        ]}))
        .unwrap_err();
        assert!(error.0.starts_with("action 2: "), "{}", error.0);

        assert!(Step::list_from_json(&json!({"actions": []})).is_err());
        assert!(Step::list_from_json(&json!({"actions": "click"})).is_err());
        assert!(Step::list_from_json(&json!({"actions": [1, 2]})).is_err());
        let many: Vec<Value> = (0..40).map(|_| json!({"action": "wait"})).collect();
        assert!(Step::list_from_json(&json!({"actions": many})).is_err());
    }

    #[test]
    fn done_and_ask() {
        assert_eq!(
            parse(json!({"action": "done", "summary": "ok"})).unwrap().action,
            Action::Done { summary: "ok".into(), achieved: true }
        );
        assert_eq!(
            parse(json!({"action": "done"})).unwrap().action,
            Action::Done { summary: String::new(), achieved: true }
        );
        // Only the model's own "achieved": false marks a task as not achieved.
        assert_eq!(
            parse(json!({"action": "done", "summary": "no luck", "achieved": false})).unwrap().action,
            Action::Done { summary: "no luck".into(), achieved: false }
        );
        assert_eq!(
            parse(json!({"action": "done", "summary": "ok", "achieved": "no"})).unwrap().action,
            Action::Done { summary: "ok".into(), achieved: true }
        );
        assert!(parse(json!({"action": "ask"})).is_err());
    }

    #[test]
    fn huge_numbers_do_not_panic() {
        let step = parse(json!({"action": "click", "x": 1e300, "y": -1e300})).unwrap();
        assert_eq!(
            step.action,
            Action::Click { at: ModelPoint { x: i64::MAX, y: i64::MIN }, button: Button::Left, count: 1 }
        );
        let step = parse(json!({"action": "click", "x": u64::MAX, "y": 0})).unwrap();
        assert!(matches!(step.action, Action::Click { at: ModelPoint { x: i64::MAX, y: 0 }, .. }));
    }

    #[test]
    fn an_approval_prompt_shows_typed_text_whole_or_says_what_it_leaves_out() {
        let url = format!("https://mail.example/?body={}\n", "x".repeat(300));
        let action = Action::Type { text: url.clone() };
        // A progress line is cut short.
        assert!(action.describe().chars().count() < 140);
        // A prompt is not, and the line break at the end is said in words.
        let body = url.trim_end_matches('\n');
        let shown = action.describe_for_approval(2000);
        assert_eq!(shown, format!("type {body:?}, then press Return"));
        // Beyond the limit it says how much is missing, rather than trailing off.
        let cut = action.describe_for_approval(100);
        assert!(cut.ends_with(&format!(
            "and {} more characters that are NOT shown here, then press Return",
            body.chars().count() - 100
        )));
        // Text of several lines is shown as it is: no one key ends it.
        let lines = Action::Type { text: "one\ntwo\n".into() };
        assert_eq!(lines.describe_for_approval(2000), "type \"one\\ntwo\\n\"");
        let plain = Action::Type { text: "hello".into() };
        assert_eq!(plain.describe_for_approval(2000), "type \"hello\"");
    }

    #[test]
    fn a_command_is_a_list_of_words_and_never_a_line_for_a_shell() {
        let parse = |value: Value| Step::from_json(&value).map(|step| step.action);
        assert_eq!(
            parse(json!({"action": "run", "command": ["gog", "gmail", "search", "from:sam is:unread"]})),
            Ok(Action::Run {
                program: "gog".into(),
                args: vec!["gmail".into(), "search".into(), "from:sam is:unread".into()]
            })
        );
        assert_eq!(
            parse(json!({"action": "run", "command": ["gog"]})),
            Ok(Action::Run { program: "gog".into(), args: vec![] })
        );
        // Not a line to be split, not a path, not an option, not empty.
        for bad in [
            json!({"action": "run", "command": "gog gmail search x"}),
            json!({"action": "run"}),
            json!({"action": "run", "command": []}),
            json!({"action": "run", "command": ["/bin/rm", "-rf", "x"]}),
            json!({"action": "run", "command": ["../gog"]}),
            json!({"action": "run", "command": ["-rf"]}),
            json!({"action": "run", "command": ["gog", 5]}),
            json!({"action": "run", "command": ["gog", "a\u{0}b"]}),
            json!({"action": "run", "command": ["go g"]}),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
        let many: Vec<String> =
            std::iter::once("gog".to_string()).chain((0..65).map(|n| n.to_string())).collect();
        assert!(parse(json!({"action": "run", "command": many})).is_err());
        assert!(parse(json!({"action": "run", "command": ["gog", "x".repeat(MAX_RUN_CHARS)]})).is_err());
    }

    #[test]
    fn a_command_is_shown_as_a_person_would_write_it() {
        let run = Action::Run {
            program: "gog".into(),
            args: vec![
                "gmail".into(),
                "send".into(),
                "--to".into(),
                "sam@example.com".into(),
                "Hello there".into(),
                String::new(),
            ],
        };
        assert_eq!(run.describe(), r#"run gog gmail send --to sam@example.com "Hello there" """#);
        assert!(run.touches_desktop());
        // A prompt shows all of it, or says what it leaves out.
        let long = Action::Run { program: "gog".into(), args: vec!["x".repeat(500)] };
        assert!(long.describe().chars().count() < 180);
        assert_eq!(long.describe_for_approval(2000), format!("run gog {}", "x".repeat(500)));
        assert!(long.describe_for_approval(100).ends_with("more characters that are NOT shown here"));

        let handover =
            Step::from_json(&json!({"action": "use_screen", "reason": "no tool for Notes"})).unwrap();
        assert_eq!(handover.action, Action::UseScreen { reason: "no tool for Notes".into() });
        assert!(!handover.action.touches_desktop());
    }
}
