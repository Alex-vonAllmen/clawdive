//! Talking to the user: progress lines, confirmations and questions.

use crate::llm::pricing::{call_summary, CallUsage};
use clawdive_core::action::Step;
use clawdive_core::policy::Reason;
use std::io::{BufRead, IsTerminal, Write};
use std::process::Command;
use std::time::Duration;

/// Something to show the user.
#[derive(Debug, Clone, PartialEq)]
pub enum Report {
    /// A step is about to run.
    Step {
        /// 1-based step number.
        number: u32,
        /// The step limit.
        max: u32,
        /// The model's note, if it gave one.
        note: Option<String>,
        /// One-line description of the action.
        action: String,
    },
    /// The outcome of the step.
    Result {
        /// Whether it worked.
        ok: bool,
        /// What happened.
        text: String,
    },
    /// An action the model sent that was not run.
    Skipped {
        /// One-line description of the action.
        action: String,
        /// Why it was not run.
        reason: String,
    },
    /// What the model call behind this step used.
    Call {
        /// Tokens and cost, if the server reported usage.
        usage: Option<CallUsage>,
        /// How long the model took to reply.
        model_time: Duration,
        /// Approximate bytes of screenshots uploaded with the request.
        request_bytes: u64,
    },
    /// Text the model wrote outside an action. Shown in verbose mode.
    ModelText(String),
    /// A status line.
    Info(String),
}

/// A question to the user that is still open. It lets a prompt on the screen
/// be raced against one on the user's phone.
pub trait PendingConfirm {
    /// Waits up to `wait` for the answer. `None` while there is none.
    fn poll(&mut self, wait: Duration) -> Option<bool>;
    /// Withdraws the question, because it was answered elsewhere or timed
    /// out.
    fn cancel(&mut self);
}

/// How the agent reaches the user.
/// What a task is doing in larger terms than one step. An interface that
/// passes a prompt on to somewhere the rest of the progress is not seen,
/// a phone above all, says it there: a prompt without it is a click at a
/// position, with nothing to judge it by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Context {
    /// The task's words name a saved task, and that is what runs.
    SavedTask {
        /// The task's name.
        name: String,
        /// How many steps it has.
        steps: usize,
    },
    /// A stretch of the saved task begins: these of its steps, counted
    /// from 1.
    SavedSteps {
        /// The first step of the stretch.
        from: usize,
        /// The last step of the stretch.
        to: usize,
        /// What those steps say.
        about: String,
    },
}

pub trait Ui {
    /// Asks whether an action may run. `false` declines it.
    fn confirm(&mut self, step: &Step, reason: Reason) -> bool;
    /// Takes note of what the task is doing in larger terms. An interface
    /// that wraps another passes it on.
    fn context(&mut self, _context: &Context) {}
    /// Asks the user a question. `None` means no answer.
    fn ask(&mut self, question: &str) -> Option<String>;
    /// Whether a question put through this interface reaches someone who
    /// can answer it where they are: a person at the Mac or a terminal.
    /// `false` where it can only be handed back to a program.
    fn has_someone_to_ask(&self) -> bool {
        true
    }
    /// Why the user ended the task through this interface, if they did
    /// since this was last asked: with a button on their phone, say. The
    /// run stops on it.
    fn stopped(&mut self) -> Option<String> {
        None
    }
    /// Whether the last question put with [`Ui::confirm`] came back as a
    /// no because nobody answered it in time, and not because somebody
    /// said no. Asked once after a no; asking takes the note away.
    fn unanswered(&mut self) -> bool {
        false
    }
    /// Shows progress.
    fn report(&mut self, report: &Report);
    /// Starts asking whether an action may run, without waiting for the
    /// answer. `None` if this interface can only ask and wait, in which case
    /// its prompt cannot be raced against another channel.
    fn begin_confirm<'a>(
        &'a mut self,
        _step: &Step,
        _reason: Reason,
    ) -> Option<Box<dyn PendingConfirm + 'a>> {
        None
    }
}

/// The command-line UI: progress on stderr, prompts in the terminal or in a
/// macOS system dialog.
pub struct TerminalUi {
    /// Show model text and extra detail.
    pub verbose: bool,
    /// Use system dialogs for prompts (macOS only).
    pub dialogs: bool,
}

impl TerminalUi {
    fn read_line(prompt: &str) -> Option<String> {
        if !std::io::stdin().is_terminal() {
            return None;
        }
        eprint!("{prompt}");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        match std::io::stdin().lock().read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(line.trim().to_string()),
        }
    }
}

/// How a dialog ended.
enum Dialog {
    /// The dialog closed with this output.
    Closed(String),
    /// The user pressed the cancel button or Escape.
    Cancelled,
    /// The dialog could not be shown.
    Unavailable(String),
}

/// AppleScript's error number for "user cancelled".
const USER_CANCELLED: &str = "-128";

/// Runs AppleScript with `message` passed as an argument, never spliced into
/// the script, so text chosen by a model cannot change what the script does.
fn osascript(script_lines: &[&str], message: &str) -> Dialog {
    let mut command = Command::new("/usr/bin/osascript");
    for line in script_lines {
        command.arg("-e").arg(line);
    }
    match command.arg("--").arg(message).output() {
        Ok(output) if output.status.success() => {
            Dialog::Closed(String::from_utf8_lossy(&output.stdout).trim_end_matches('\n').to_string())
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if stderr.contains(USER_CANCELLED) {
                Dialog::Cancelled
            } else {
                Dialog::Unavailable(stderr)
            }
        }
        Err(error) => Dialog::Unavailable(error.to_string()),
    }
}

/// The AppleScript for the Allow/Deny dialog.
const CONFIRM_SCRIPT: &[&str] = &[
    "on run argv",
    // Bring the dialog in front of the app the agent is driving.
    "try",
    "activate",
    "end try",
    "display dialog (item 1 of argv) with title \"ClawDive\" buttons {\"Deny\", \"Allow\"} \
     default button \"Deny\" cancel button \"Deny\" with icon caution giving up after 300",
    "end run",
];

/// Whether the dialog's output says the user clicked Allow. A timeout
/// reports "gave up:true" with an empty button, which is not approval.
fn dialog_allowed(output: &str) -> bool {
    output.contains("button returned:Allow")
}

/// How much typed text a prompt on the screen shows before it says that
/// the rest is left out.
pub const PROMPT_TEXT_CHARS: usize = 2000;

fn confirm_message(step: &Step, reason: Reason) -> String {
    let action = step.describe_for_approval(PROMPT_TEXT_CHARS);
    let note = step.note.as_deref().map(|note| format!("\n\nThe model says: {note}")).unwrap_or_default();
    format!("Allow this action?\n\n{action}\n\nAsked because {reason}.{note}")
}

/// Whether the dialog's output says it closed by itself, unanswered.
fn dialog_gave_up(output: &str) -> bool {
    output.contains("gave up:true")
}

/// An Allow/Deny dialog that is on the screen, and can be taken down again
/// if the question is answered on the user's phone first.
struct PendingDialog {
    child: std::process::Child,
    /// The dialog closed by itself because nobody answered.
    gave_up: bool,
}

impl PendingConfirm for PendingDialog {
    fn poll(&mut self, wait: Duration) -> Option<bool> {
        if self.gave_up {
            std::thread::sleep(wait);
            return None;
        }
        let deadline = std::time::Instant::now() + wait;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => {
                    let mut output = String::new();
                    if let Some(mut stdout) = self.child.stdout.take() {
                        use std::io::Read;
                        let _ = stdout.read_to_string(&mut output);
                    }
                    // A dialog that closed by itself was answered by nobody.
                    // That is for whoever waits on it to time out, not a no.
                    if dialog_gave_up(&output) {
                        self.gave_up = true;
                        return None;
                    }
                    // Deny, Escape and a failed dialog all decline.
                    return Some(dialog_allowed(&output));
                }
                Ok(None) => {}
                Err(_) => return Some(false),
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn cancel(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `Some(answer)` if the dialog was shown, `None` if it could not be.
fn dialog_confirm(message: &str) -> Option<bool> {
    let dialog = osascript(CONFIRM_SCRIPT, message);
    match dialog {
        // Only an explicit Allow approves.
        Dialog::Closed(text) => Some(dialog_allowed(&text)),
        Dialog::Cancelled => Some(false),
        Dialog::Unavailable(error) => {
            eprintln!("  could not show a dialog ({error}); asking here instead");
            None
        }
    }
}

/// Asks in a system dialog and nowhere else: unlike [`TerminalUi`], this
/// never reads standard input, which may be carrying a protocol. `None`
/// where no dialog can be shown (anything but macOS, or a Mac with nobody
/// logged in at the screen).
pub fn dialog_only_confirm(step: &Step, reason: Reason) -> Option<bool> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    match osascript(CONFIRM_SCRIPT, &confirm_message(step, reason)) {
        // Only an explicit Allow approves.
        Dialog::Closed(text) => Some(dialog_allowed(&text)),
        Dialog::Cancelled => Some(false),
        Dialog::Unavailable(_) => None,
    }
}

/// Puts the Allow/Deny dialog on the screen without waiting for the answer.
/// `None` where no dialog can be shown.
pub fn begin_dialog_confirm<'a>(step: &Step, reason: Reason) -> Option<Box<dyn PendingConfirm + 'a>> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let mut command = Command::new("/usr/bin/osascript");
    for line in CONFIRM_SCRIPT {
        command.arg("-e").arg(line);
    }
    let child = command
        .arg("--")
        .arg(confirm_message(step, reason))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    Some(Box::new(PendingDialog { child, gave_up: false }))
}

/// `Some(answer)` if the dialog was shown, `None` if it could not be.
fn dialog_ask(question: &str) -> Option<Option<String>> {
    let dialog = osascript(
        &[
            "on run argv",
            "try",
            "activate",
            "end try",
            "display dialog (item 1 of argv) with title \"ClawDive\" default answer \"\" \
             buttons {\"Skip\", \"OK\"} default button \"OK\" cancel button \"Skip\"",
            "end run",
        ],
        question,
    );
    match dialog {
        Dialog::Closed(text) => Some(parse_dialog_answer(&text)),
        Dialog::Cancelled => Some(None),
        Dialog::Unavailable(error) => {
            eprintln!("  could not show a dialog ({error}); asking here instead");
            None
        }
    }
}

/// Extracts the answer from `button returned:OK, text returned:<answer>`.
fn parse_dialog_answer(reply: &str) -> Option<String> {
    let (_, answer) = reply.split_once("text returned:")?;
    Some(answer.to_string())
}

impl Ui for TerminalUi {
    fn confirm(&mut self, step: &Step, reason: Reason) -> bool {
        if self.dialogs && cfg!(target_os = "macos") {
            if let Some(answer) = dialog_confirm(&confirm_message(step, reason)) {
                return answer;
            }
        }
        eprintln!("  needs approval: {reason}");
        // A yes holds for this task. How to make it hold for good is said
        // here, since this prompt has no button for it.
        if let Some(site) = &step.off_site {
            eprintln!("  to allow this site for good: clawdive sites allow {site}");
        }
        if let Some(app) = &step.off_app {
            eprintln!(
                "  to allow this app for good: clawdive apps allow {:?} --right {}",
                app.name,
                app.needs.name()
            );
        }
        match Self::read_line("  allow? [y/N] ") {
            Some(answer) => matches!(answer.to_ascii_lowercase().as_str(), "y" | "yes"),
            None => {
                eprintln!("  no terminal to ask on; declining");
                false
            }
        }
    }

    fn begin_confirm<'a>(&'a mut self, step: &Step, reason: Reason) -> Option<Box<dyn PendingConfirm + 'a>> {
        // Only the dialog can be taken down again; a prompt that reads the
        // terminal cannot be interrupted.
        if !self.dialogs {
            return None;
        }
        begin_dialog_confirm(step, reason)
    }

    fn ask(&mut self, question: &str) -> Option<String> {
        if self.dialogs && cfg!(target_os = "macos") {
            if let Some(answer) = dialog_ask(question) {
                return answer;
            }
        }
        eprintln!("  the model asks: {question}");
        Self::read_line("  answer (empty to skip): ").filter(|answer| !answer.is_empty())
    }

    fn report(&mut self, report: &Report) {
        match report {
            Report::Step { number, max, note, action } => {
                eprintln!("[{number}/{max}] {action}");
                if let Some(note) = note {
                    eprintln!("  {note}");
                }
            }
            Report::Result { ok: true, text } => {
                if self.verbose {
                    eprintln!("  ok: {text}");
                }
            }
            Report::Result { ok: false, text } => eprintln!("  failed: {text}"),
            Report::ModelText(text) => {
                if self.verbose && !text.trim().is_empty() {
                    eprintln!("  model: {}", text.trim());
                }
            }
            Report::Skipped { action, reason } => eprintln!("  not run: {action} ({reason})"),
            Report::Call { usage, model_time, request_bytes } => {
                let tokens = match usage {
                    Some(usage) => call_summary(usage),
                    None => "no token counts reported".to_string(),
                };
                eprintln!(
                    "  model {:.1}s · {:.1} MB sent · {tokens}",
                    model_time.as_secs_f64(),
                    *request_bytes as f64 / 1_000_000.0
                );
            }
            Report::Info(text) => eprintln!("{text}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_allow_approves() {
        assert!(dialog_allowed("button returned:Allow, gave up:false"));
        assert!(!dialog_allowed("button returned:Deny, gave up:false"));
        assert!(!dialog_allowed("button returned:, gave up:true"));
        assert!(!dialog_allowed(""));
    }

    #[test]
    fn dialog_answers() {
        assert_eq!(parse_dialog_answer("button returned:OK, text returned:hello"), Some("hello".into()));
        assert_eq!(parse_dialog_answer("button returned:OK, text returned:"), Some(String::new()));
        assert_eq!(
            parse_dialog_answer("button returned:OK, text returned:a, text returned:b"),
            Some("a, text returned:b".into())
        );
        assert_eq!(parse_dialog_answer("button returned:Skip"), None);
    }
}
