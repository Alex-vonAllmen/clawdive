//! The agent loop. A task starts with command-line tools where the user has
//! listed any (ask the model, gate the command, run it, repeat), and moves to
//! the screen when they cannot do it (screenshot, ask the model, gate the
//! action, act, repeat).

use crate::commands::CommandRunner;
use crate::completion::{self, Completion, Verdict as Found};
use crate::config::{Config, Settle, ToolMode, UserInput};
use crate::credentials::{Credential, Secret, Vault};
use crate::desktop::{prepare_look, Area, Desktop, Frame, Shot, TextLine, Window};
use crate::lists::{is_browser, Lists, Ruling};
use crate::llm::pricing::{CallUsage, Totals};
use crate::llm::{images_to_skip, AssistantTurn, Model, Part, Request, ToolResult, Turn};
use crate::outline::Outline;
use crate::privacycheck::{Kind as Reads, PrivacyCheck, Reader, Section};
use crate::prompt;
use crate::record::{self, Recorder, Surface, TaskRecord};
use crate::saved::SavedTask;
use crate::screenguard::{Guarded, ScreenGuard};
use crate::settle::{Look, Print, Verdict, Watch};
use crate::ui::{Report, Ui};
use anyhow::{anyhow, Result};
use clawdive_core::action::{Action, FillPart, OffApp, Step};
use clawdive_core::apps::{self, Right};
use clawdive_core::batch::{self, Held, Kind};
use clawdive_core::budget::Budget;
use clawdive_core::extract;
use clawdive_core::geometry::{in_stop_corner, CoordSpace, ScreenPoint, Size};
use clawdive_core::policy::{authorize_in, Authorization, ConfirmMode, Facts, Reason};
use clawdive_core::sites;
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Distance from the top-left corner, in points, that counts as the stop
/// gesture.
const STOP_MARGIN: u32 = 2;
/// How often a task that the model gives up on, with turns to spare, is
/// sent back to it to try another way.
const MAX_EARLY_ENDS: u32 = 2;

/// Consecutive unusable replies tolerated before the run fails.
const MAX_STRIKES: u32 = 3;

/// Per-run options that are not part of the saved configuration.
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    /// Ask the model and gate actions as usual, but do not execute them.
    pub dry_run: bool,
    /// Write each screenshot and a step log to this directory.
    pub trace_dir: Option<PathBuf>,
    /// Nobody is watching this task: another agent started it, or it
    /// started by itself. Such a task gets a second look when the model
    /// calls it done, unless the user switched that off.
    pub unwatched: bool,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The model called `done`, or answered in plain text twice.
    Done {
        /// The model's summary.
        summary: String,
        /// Steps taken.
        steps: u32,
    },
    /// The step limit was reached.
    StepLimit {
        /// Steps taken.
        steps: u32,
    },
    /// The user stopped the run.
    Stopped {
        /// How.
        reason: String,
        /// Steps taken.
        steps: u32,
    },
    /// The run could not continue.
    Failed {
        /// Why.
        error: String,
        /// Steps taken.
        steps: u32,
    },
}

/// Where a run's wall-clock time went.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timings {
    /// The whole run.
    pub total: Duration,
    /// Waiting for model replies, including retries.
    pub model: Duration,
    /// The slowest single model reply.
    pub slowest_call: Duration,
    /// Taking, scaling and encoding screenshots.
    pub capture: Duration,
    /// Executing actions on the desktop.
    pub action: Duration,
    /// Pauses: letting the screen settle, and waits the model asked for.
    pub settle: Duration,
    /// Waiting for the user to approve an action or answer a question.
    pub user: Duration,
    /// The first reply of the command-line stage: how long it took to learn
    /// whether the task needs the screen. Part of `model`.
    pub decision: Duration,
    /// The privacy check: a model on this machine reading what is about to
    /// be sent. Not part of `model`.
    pub check: Duration,
}

fn seconds(duration: Duration) -> String {
    let secs = duration.as_secs_f64();
    if secs < 10.0 {
        format!("{secs:.2}s")
    } else {
        format!("{secs:.1}s")
    }
}

impl Timings {
    /// The line shown at the end of a run.
    pub fn summary(&self, calls: u32) -> String {
        let mut parts = vec![if calls > 1 {
            format!(
                "model {} ({calls} calls, average {}, slowest {})",
                seconds(self.model),
                seconds(self.model / calls),
                seconds(self.slowest_call)
            )
        } else {
            format!("model {}", seconds(self.model))
        }];
        if !self.decision.is_zero() {
            parts.push(format!("of which the first decision {}", seconds(self.decision)));
        }
        parts.push(format!("screenshots {}", seconds(self.capture)));
        parts.push(format!("actions {}", seconds(self.action)));
        parts.push(format!("pauses {}", seconds(self.settle)));
        if !self.check.is_zero() {
            parts.push(format!("privacy check {}", seconds(self.check)));
        }
        if !self.user.is_zero() {
            parts.push(format!("waiting for you {}", seconds(self.user)));
        }
        format!("time: {} total: {}", seconds(self.total), parts.join(", "))
    }
}

/// One run of the agent.
pub struct Agent<'a> {
    /// The model to ask.
    pub model: &'a dyn Model,
    /// The desktop to act on.
    pub desktop: &'a mut dyn Desktop,
    /// The user, and on the way to them the record of what the task did.
    pub ui: Recorder<'a>,
    /// Configuration.
    pub config: &'a Config,
    /// Per-run options.
    pub options: RunOptions,
    /// Tokens and cost so far. Filled in by [`Agent::run`].
    pub totals: Totals,
    /// Where the time went. Filled in by [`Agent::run`].
    pub timings: Timings,
    /// The model for the command-line stage, and how it is asked for
    /// actions. `None` without [`Agent::with_commands`].
    commander: Option<(&'a dyn Model, ToolMode)>,
    /// What runs commands. `None` without [`Agent::with_commands`].
    runner: Option<&'a mut dyn CommandRunner>,
    /// The last look at the screen taken while waiting for it to settle,
    /// kept as long as nothing has happened since. It is the screenshot the
    /// model gets next, which saves capturing the same screen again.
    settled: Option<Look>,
    /// The screen as it last was at rest, as a coarse grid: the screenshot
    /// the model was sent, or the look an action's settling ended with.
    /// With a mark of the capture it was made from, so that a capture that
    /// is the same bytes need not be decoded to be known as the same.
    rest: Option<(u64, Print)>,
    /// How much of the screen changed across the action just performed,
    /// from rest to rest. `None` if the screen did not come to rest, and
    /// once anything else has happened.
    across: Option<f32>,
    /// What is kept out of screenshots: private apps and secrets.
    guard: ScreenGuard,
    /// What was kept out of the screenshot the model is looking at.
    guarded: Guarded,
    /// What the user was last told was kept back, so that the same line is
    /// not repeated with every screenshot.
    told: Option<String>,
    /// The user was told that private windows leave little to see.
    told_blind: bool,
    /// This run is a task as the user worded it, not a saved task's
    /// steps: it is told about the tasks before it.
    follows_up: bool,
    /// The user was told that the model heard about earlier tasks.
    told_earlier: bool,
    /// What this task is told about the browser to use, once it has been
    /// worked out. It holds for the whole task.
    browser: Option<Option<String>>,
    /// The user's home, which files are saved under. From the environment
    /// unless a test says otherwise.
    home: Option<std::path::PathBuf>,
    /// The folders the user said yes to saving into, in this task.
    save_folders: Vec<std::path::PathBuf>,
    /// The files this task wrote, with the fingerprint of the last one.
    saved_files: Vec<std::path::PathBuf>,
    last_saved: Option<(String, String)>,
    /// A fine print of the screenshot the model is looking at, and of the
    /// one before it: together they say whether a step changed anything.
    seen: Option<Print>,
    seen_before: Option<Print>,
    /// How many steps in a row acted on the screen and changed nothing.
    idle_steps: u32,
    /// The user's lists of sites and apps, and this task's answers.
    lists: Lists,
    /// The approval gate's mode for the stretch of a saved task that is
    /// running, where that differs from the configured one.
    confirm_override: Option<ConfirmMode>,
    /// The outline of the front window that the model was last given, while
    /// the task is worked on from outlines. `None` while it is worked on
    /// from screenshots.
    outline: Option<Outline>,
    /// Set when the stage that works from outlines gives the task over to
    /// the one that works from screenshots: what to tell that stage.
    handover: Option<String>,
    /// Where the user's credentials are kept. `None` if that cannot be told.
    vault: Option<Vault>,
    /// The credentials the saved task that is running may have filled in
    /// without a question.
    assigned: Vec<String>,
    /// The passwords filled in during this task. They are blanked wherever
    /// they turn up afterwards, in a tool's output as on the screen.
    filled: Vec<Secret>,
    /// Whether the user has been told that the desktop cannot say which
    /// app an action goes to.
    told_no_apps: bool,
    /// Something the task tried was refused by the user's own lists or
    /// because an app is private. That is final: a task that then says it
    /// could not be done is not sent back to try another way.
    barred: bool,
    /// The user declined something, or their lists refused it, and nothing
    /// has been done since. A task that ends in that state was not
    /// achieved, whatever its model calls it.
    setback: bool,
    /// The user was asked a question in this task and answered or passed.
    /// A task that then says it could not be done is not sent back: the
    /// user has had their say.
    consulted: bool,
    /// The agent has opened a browser tab or window of its own in this task.
    own_tab: bool,
    /// The model has been told once not to load a page into a tab the user
    /// had open. A second try goes through: the task may be about that tab.
    told_tab: bool,
    /// A model on this machine that reads what is about to be sent to a
    /// model elsewhere. `None` without `[models.guard]`.
    check: Option<PrivacyCheck<'a>>,
    /// Set when the user was asked whether something may be sent: they
    /// used the mouse to answer, which is not taking the Mac over.
    asked_meanwhile: bool,
    /// The model that checks a task the agent calls done, where the user
    /// named one. `None` has the stage's own model asked.
    checker: Option<Reader<'a>>,
    /// The model that finds positions for what the screen model names, if
    /// one is set.
    pointer: Option<Reader<'a>>,
    /// The screenshot the screen model was sent last, kept for the pointer
    /// while there is one.
    shown: Option<crate::llm::Image>,
    /// What the check of the finished task found. `None` if there was no
    /// check. Filled in by [`Agent::run`].
    pub completion: Option<Completion>,
    /// Whether the user has been told that no record is kept of this task.
    told_no_record: bool,
}

/// What the agent is told when the check of its work finds the task not
/// done, and turns are left to do something about it.
fn back_to_work(missing: &str) -> String {
    let missing = match missing.trim() {
        "" => "It did not say what is missing.".to_string(),
        missing => missing.to_string(),
    };
    format!(
        "Not accepted yet. Your work was checked by a model that was given only the task, your steps with \
         their results and the last screen, and it found the task not done: {missing} Look at how things \
         stand now, do what is missing, and send \"done\" again. If the check is mistaken, send \"done\" \
         again and say in the summary what shows that the task is complete."
    )
}

/// The summary a task ends with, given what the check of it found.
fn closing(summary: &str, looked: Option<&Completion>) -> String {
    match looked {
        Some(found) if found.verdict == Found::NotDone => format!(
            "Not confirmed. A check of the result found: {}\n\nThe agent's own summary: {}",
            if found.note.trim().is_empty() { "the task is not done." } else { found.note.trim() },
            summary.trim()
        ),
        _ => summary.to_string(),
    }
}

/// Text on the screen that is in no app's window, as a source for the
/// privacy check.
const BESIDE_WINDOWS: &str = "the desktop";
/// Why a press of the app switcher, cmd+tab, is not sent, in words for
/// the model. `None` for every other action.
///
/// The switcher stays up for as long as Command is held, and a key
/// combination sent by a program is over at once: on a real Mac the
/// switcher was left standing over the screen, and the task spent three
/// steps getting rid of it. It also picks by order of use, which the model
/// cannot know. `open_app` names the app.
fn switcher_objection(action: &Action) -> Option<String> {
    let Action::Key { keys } = action else { return None };
    let combo = clawdive_core::keys::KeyCombo::parse(keys).ok()?;
    let switcher = combo.modifiers.cmd
        && matches!(combo.key, clawdive_core::keys::Key::Named(clawdive_core::keys::NamedKey::Tab));
    switcher.then(|| {
        "Not pressed: the app switcher cannot be worked with keys sent this way, and it would be left \
         standing over the screen. Bring the app you want forward by name with \"open_app\"."
            .to_string()
    })
}

/// All text on the screen, where the desktop cannot say which window a
/// line is in.
const WHOLE_SCREEN: &str = "the screen";

/// The app whose window shows `line`: the frontmost window around the
/// line's middle. A window that is not an ordinary app window counts only
/// if it is small, so that an overlay that spans the screen does not claim
/// every line.
fn owner_of<'w>(line: &TextLine, windows: &'w [Window], screen: Size) -> Option<&'w Window> {
    let (x, y) = (line.area.x + i64::from(line.area.w) / 2, line.area.y + i64::from(line.area.h) / 2);
    let half = u64::from(screen.w) * u64::from(screen.h) / 2;
    windows.iter().find(|window| {
        let area = window.area;
        x >= area.x
            && x < area.right()
            && y >= area.y
            && y < area.bottom()
            && (window.ordinary || u64::from(area.w) * u64::from(area.h) < half)
    })
}

/// Whether a window with this owner shows notifications, which carry text
/// from other apps.
fn shows_notifications(owner: &str) -> bool {
    matches!(
        apps::plain(owner).as_str(),
        "notification center" | "notification centre" | "notificationcenter" | "mitteilungszentrale"
    )
}

/// A key press or typed text that another action of the same call follows
/// is first looked at this long after it, and then at this interval, in
/// place of the configured times where those are longer.
const QUICK_SETTLE_FIRST: Duration = Duration::from_millis(40);
const QUICK_SETTLE_BETWEEN: Duration = Duration::from_millis(70);
/// How long the screen has to have held still, counted from the start of
/// a wait, for the wait to end on a change that the action before it made.
const STILL_AFTER_CHANGE: Duration = Duration::from_millis(400);

/// How far the pointer has to be from where it was last known to be for
/// the user to have moved it, in points. Below this it is a trembling hand
/// on a trackpad, or rounding.
const POINTER_DEADBAND: i64 = 4;
/// How often the pointer is looked at while the agent waits for the user
/// to finish.
const YIELD_POLL: Duration = Duration::from_millis(200);

/// How a wait for the user ended.
enum Yielded {
    /// The user has stopped; the task goes on.
    Resume,
    /// The user asked for the task to stop meanwhile.
    Stop(&'static str),
}

/// How the command-line stage ended.
enum Stage {
    /// The task is over.
    Finished(Outcome),
    /// The screen takes over. The note tells the screen stage what was
    /// tried; `None` if the command-line stage did not run.
    Screen(Option<String>),
}

/// What one model call used.
struct CallStats {
    usage: Option<CallUsage>,
    model_time: Duration,
    request_bytes: u64,
}

/// What to send back to the model after a step.
struct Feedback {
    text: String,
    is_error: bool,
    follow_up: Vec<Part>,
}

/// Roughly how many bytes of screenshots a request carries. Screenshots
/// dominate the request, and every one still in the conversation is uploaded
/// again on each call.
fn image_bytes(turns: &[Turn], keep_images: Option<usize>) -> u64 {
    let skip = images_to_skip(turns, keep_images);
    turns
        .iter()
        .flat_map(|turn| match turn {
            Turn::User(parts) | Turn::ToolResults { follow_up: parts, .. } => parts.as_slice(),
            Turn::Assistant(_) => &[],
        })
        .filter_map(|part| match part {
            Part::Image(image) => Some(image.base64.len() as u64),
            Part::Text(_) => None,
        })
        .skip(skip)
        .sum()
}

/// What an action would use that the user's lists do not cover, and that
/// the user is asked about before it runs.
#[derive(Debug, Default)]
struct Beyond {
    /// A web site that is on neither list.
    site: Option<String>,
    /// An app, and a use of it that its place on the list does not cover.
    app: Option<OffApp>,
}

/// A summary marked as that of a task that was not achieved, once.
fn not_achieved(summary: &str) -> String {
    let summary = summary.trim();
    let rest = summary.strip_prefix("Not achieved").map(|rest| rest.trim_start_matches([':', '.', ' ']));
    format!("Not achieved: {}", rest.unwrap_or(summary))
}

/// What a script, read before it runs, leaves to ask the user about.
#[derive(Debug, Default)]
struct ScriptPass {
    /// An app it names that the user's list does not cover for this.
    app: Option<OffApp>,
    /// A site it loads that is on neither of the user's lists.
    site: Option<String>,
    /// What the user is told with the question, where the script holds a
    /// word that sends, deletes, pays or runs something else.
    caution: Option<String>,
    /// Apart from `app` and `site`, nothing is left to ask: it names its
    /// apps, each is on the user's list or asked about here, and it does
    /// nothing that is asked about there by hand.
    free: bool,
}

/// Turns the names in a model's actions into places on the screen: an
/// action with `"ref": "e12"` gets the position of that element in
/// `outline`. The error is for the model.
///
/// From outlines a position cannot be given any other way. A model that
/// does not see the screen has no positions of its own, and one it made up
/// would be a click somewhere at random.
fn place_names(arguments: &mut Value, outline: &Outline) -> std::result::Result<(), String> {
    let actions: Vec<&mut Value> = match arguments.get_mut("actions") {
        Some(Value::Array(actions)) => actions.iter_mut().collect(),
        Some(_) => return Ok(()),
        None => vec![arguments],
    };
    for action in actions {
        let Some(object) = action.as_object_mut() else { continue };
        let kind = object.get("action").and_then(Value::as_str).unwrap_or_default().to_string();
        let aimed = matches!(kind.as_str(), "click" | "scroll" | "move" | "drag");
        let named = object.get("ref").and_then(Value::as_str).map(str::to_string);
        match named {
            Some(name) => {
                let target = outline.target(&name).ok_or_else(|| {
                    format!(
                        "There is no {name:?} in the outline you were given last. Names hold for the latest \
                         outline only: read it again and use a name from it. If what you need is not in it, \
                         send \"use_screen\"."
                    )
                })?;
                object.insert("x".into(), Value::from(target.at.x));
                object.insert("y".into(), Value::from(target.at.y));
                object.remove("ref");
            }
            None if aimed => {
                return Err(format!(
                "A \"{kind}\" needs \"ref\", the name of an element in the outline, such as \"e12\". You do \
                     not see the screen, so a position of your own would land at random. If what you need is \
                     not in the outline, send \"use_screen\"."
            ))
            }
            None => {}
        }
        if kind == "drag" {
            return Err(
                "Dragging is not possible from the outline. Send \"use_screen\" if the task needs it."
                    .to_string(),
            );
        }
    }
    Ok(())
}

/// What the stage that works from screenshots is told when the one that
/// worked from outlines gives the task over.
fn handover_note(done: &[String], reason: &str) -> String {
    let mut note = String::from(
        "The task was first worked on from an outline of the window in front, without a screenshot.",
    );
    if done.is_empty() {
        note.push_str(" Nothing was done that way.");
    } else {
        note.push_str(
            " This was done that way, and need not be done again unless the screen shows otherwise:\n",
        );
        for line in done {
            note.push_str(&format!("- {line}\n"));
        }
    }
    if !reason.trim().is_empty() {
        note.push_str(&format!("\nWhy it goes on with screenshots: {}", reason.trim()));
    }
    note
}

/// Whether a window with this owner belongs to macOS itself or to ClawDive:
/// the Dock, the menu bar, the notification centre, ClawDive's own panels.
/// The list of apps is about apps, and these are not asked about.
fn is_part_of_the_system(owner: &str) -> bool {
    const SYSTEM: &[&str] = &[
        "dock",
        "window server",
        "windowserver",
        "systemuiserver",
        "control center",
        "control centre",
        "kontrollzentrum",
        "notification center",
        "notification centre",
        "notificationcenter",
        "mitteilungszentrale",
        "spotlight",
        "loginwindow",
        "textinputmenuagent",
        "clawdive",
    ];
    SYSTEM.contains(&apps::plain(owner).as_str())
}

/// Whether a key press takes a browser away from the page it shows: back,
/// close the tab, a new tab or window, the address bar, another tab.
fn leaves_the_page(action: &Action) -> bool {
    use clawdive_core::keys::{Key, KeyCombo, NamedKey};
    let Action::Key { keys } = action else { return false };
    let Ok(combo) = KeyCombo::parse(keys) else { return false };
    let m = combo.modifiers;
    if m.alt || m.function {
        return false;
    }
    match combo.key {
        Key::Char('[' | 'w' | 't' | 'l' | 'n' | '1'..='9') => m.cmd && !m.ctrl,
        Key::Named(NamedKey::Tab) => m.ctrl && !m.cmd,
        _ => false,
    }
}

impl<'a> Agent<'a> {
    /// An agent ready to run a task.
    pub fn new(
        model: &'a dyn Model,
        desktop: &'a mut dyn Desktop,
        ui: &'a mut dyn Ui,
        config: &'a Config,
        options: RunOptions,
    ) -> Agent<'a> {
        // The configuration was validated when it was loaded, so the user's
        // patterns compile; should they not, the built-in rules still apply.
        let guard = ScreenGuard::new(&config.privacy)
            .or_else(|_| {
                let built_in =
                    crate::config::PrivacyConfig { patterns: Vec::new(), ..config.privacy.clone() };
                ScreenGuard::new(&built_in)
            })
            .expect("the built-in patterns are valid");
        desktop.keep_out(guard.private_apps());
        // Lists that cannot be read keep the agent to nothing at all. They
        // were checked with the rest of the configuration, so this is for
        // a caller that skipped that.
        let mut lists = Lists::from_config(config).unwrap_or_else(|_| Lists::closed());
        if ConfirmMode::from(config.agent.confirm) == ConfirmMode::Never {
            lists.nobody_is_asked();
        }
        // A guard model that cannot be set up is not a reason to send
        // unchecked: the check stays, and counts everything as not read.
        let check = config.models.guard.as_ref().filter(|_| config.privacy.guard.enabled).map(|guard| {
            let model = match crate::llm::build(guard) {
                Ok(model) => Reader::Own(model),
                Err(error) => Reader::Missing(format!("the guard model is not available: {error:#}")),
            };
            PrivacyCheck::new(model, &config.privacy.guard)
        });
        let pointer = config.models.pointer.as_ref().map(|pointer| match crate::llm::build(pointer) {
            Ok(model) => Reader::Own(model),
            Err(error) => {
                Reader::Missing(format!("the model that finds positions is not available: {error:#}"))
            }
        });
        let checker = config.models.checker.as_ref().map(|checker| match crate::llm::build(checker) {
            Ok(model) => Reader::Own(model),
            Err(error) => Reader::Missing(format!("the checker's model is not available: {error:#}")),
        });
        Agent {
            model,
            desktop,
            ui: Recorder::new(ui),
            config,
            options,
            totals: Totals::default(),
            timings: Timings::default(),
            commander: None,
            runner: None,
            settled: None,
            rest: None,
            across: None,
            guard,
            guarded: Guarded::default(),
            told: None,
            told_blind: false,
            follows_up: false,
            told_earlier: false,
            browser: None,
            home: std::env::var_os("HOME").filter(|home| !home.is_empty()).map(std::path::PathBuf::from),
            save_folders: Vec::new(),
            saved_files: Vec::new(),
            last_saved: None,
            seen: None,
            seen_before: None,
            idle_steps: 0,
            lists,
            confirm_override: None,
            outline: None,
            handover: None,
            vault: Vault::of_the_user().ok(),
            assigned: Vec::new(),
            filled: Vec::new(),
            told_no_apps: false,
            barred: false,
            setback: false,
            consulted: false,
            own_tab: false,
            told_tab: false,
            check,
            asked_meanwhile: false,
            checker,
            pointer,
            shown: None,
            completion: None,
            told_no_record: false,
        }
    }

    /// Has `model` read what is about to be sent, in place of the guard
    /// model the configuration names.
    pub fn with_privacy_check(mut self, model: &'a dyn Model) -> Agent<'a> {
        self.check = Some(PrivacyCheck::new(Reader::Lent(model), &self.config.privacy.guard));
        self
    }

    /// Has what the task does written into `record`.
    /// Takes `home` as the user's home folder, under which files are
    /// saved. For tests, which must not write into the real one.
    pub fn with_home(mut self, home: std::path::PathBuf) -> Agent<'a> {
        self.home = Some(home);
        self
    }

    pub fn with_record(mut self, record: TaskRecord) -> Agent<'a> {
        self.ui.record = record;
        self
    }

    /// The task's id in its record, if one is kept.
    pub fn record_trace(&self) -> Option<String> {
        self.ui.record.trace().map(str::to_string)
    }

    /// Whether this task may not run without its record.
    fn record_required(&self) -> bool {
        use crate::config::RecordRequired;
        match self.config.record.required {
            RecordRequired::Never => false,
            RecordRequired::Unwatched => self.options.unwatched,
            RecordRequired::Always => true,
        }
    }

    /// Starts the task's record. `Some` is how the task ends at once: it
    /// has to have a record, and none could be started.
    fn open_record(&mut self, task: &str, saved: bool) -> Option<Outcome> {
        if !self.ui.record.wanted() {
            return None;
        }
        let model_of = |reader: &Option<Reader<'_>>| {
            reader.as_ref().and_then(|reader| reader.model().ok().map(Model::describe))
        };
        let body = serde_json::json!({
            "task": task,
            "saved_task": saved,
            "dry_run": self.options.dry_run,
            "unwatched": self.options.unwatched,
            "confirm": format!("{:?}", self.confirm_mode()).to_lowercase(),
            "models": {
                "main": self.model.describe(),
                "commander": self.commander.map(|(commander, _)| commander.describe()),
                "guard": self.check.as_ref().map(PrivacyCheck::describe),
                "checker": model_of(&self.checker),
            },
            "version": env!("CARGO_PKG_VERSION"),
        });
        let error = self.ui.record.begin(body).err()?;
        if self.record_required() {
            return Some(Outcome::Failed {
                error: format!(
                    "the record of this task could not be started, and a task nobody watches does not run \
                     without one ({error:#}). Set required = \"never\" under [record] to run it anyway"
                ),
                steps: 0,
            });
        }
        self.told_no_record = true;
        self.ui.report(&Report::Info(format!("no record is kept of this task: {error:#}")));
        None
    }

    /// Why the task may not go on because its record can no longer be
    /// written. Where the task does not have to have one, the user is
    /// told once and the task goes on.
    fn record_lost(&mut self) -> Option<String> {
        let why = self.ui.record.broken()?.to_string();
        if self.record_required() {
            return Some(format!(
                "the record of this task could no longer be written, and a task nobody watches does not go \
                 on without one ({why})"
            ));
        }
        if !self.told_no_record {
            self.told_no_record = true;
            self.ui.report(&Report::Info(format!("the record of this task is no longer written: {why}")));
        }
        None
    }

    /// Ends the task's record with how the task ended.
    fn close_record(&mut self, outcome: &Outcome) {
        let (kind, steps, text) = match outcome {
            // A task that ended by saying it did not do what was asked is
            // not listed as done.
            Outcome::Done { summary, steps } if summary.starts_with("Not achieved:") => {
                ("not_achieved", *steps, summary.clone())
            }
            Outcome::Done { summary, steps } => ("done", *steps, summary.clone()),
            Outcome::StepLimit { steps } => ("step_limit", *steps, String::new()),
            Outcome::Stopped { reason, steps } => ("stopped", *steps, reason.clone()),
            Outcome::Failed { error, steps } => ("failed", *steps, error.clone()),
        };
        let priced = self.totals.reported + self.totals.configured + self.totals.list_priced > 0;
        let body = serde_json::json!({
            "outcome": kind,
            "steps": steps,
            "text": text,
            "check": self.completion.as_ref().map(|found| serde_json::json!({
                "verdict": found.verdict.name(), "note": found.note, "by": found.by,
            })),
            "model_calls": self.totals.calls,
            "tokens": {
                "input": self.totals.tokens.prompt(),
                "output": self.totals.tokens.output,
            },
            "cost_usd": priced.then_some(self.totals.dollars),
            "ms": self.timings.total.as_millis() as u64,
        });
        self.ui.record.finish(kind, body);
    }

    /// Has `model` find the positions of what the screen model names, in
    /// place of the pointer the configuration names.
    pub fn with_pointer(mut self, model: &'a dyn Model) -> Agent<'a> {
        self.pointer = Some(Reader::Lent(model));
        self
    }

    /// Whether the screen model may name what it acts on and have the
    /// pointer find it. Not where that would send off this machine a
    /// screenshot that the screen model keeps on it.
    fn points_by_name(&self) -> bool {
        let Some(pointer) = &self.config.models.pointer else { return self.pointer.is_some() };
        self.pointer.is_some()
            && (self.leaves_the_mac(false) || crate::llm::http::on_this_machine(&pointer.base_url))
    }

    /// Turns what the screen model named into positions: an action with
    /// `"target": "the Send button"` and no position gets the one the
    /// pointer finds on the screenshot the screen model was sent. The
    /// error is for the screen model.
    ///
    /// A position the screen model gave itself is left alone. What the
    /// pointer answers is a position like any other: the action still
    /// passes the gate and every check that goes by where it lands.
    fn place_targets(&mut self, arguments: &mut Value, frame: &Frame) -> std::result::Result<(), String> {
        let actions: Vec<&mut Value> = match arguments.get_mut("actions") {
            Some(Value::Array(actions)) => actions.iter_mut().collect(),
            Some(_) => return Ok(()),
            None => vec![arguments],
        };
        let space =
            self.config.models.pointer.as_ref().map_or(frame.space, |pointer| pointer.coordinates.into());
        for action in actions {
            let Some(object) = action.as_object_mut() else { continue };
            for (named, x, y) in [("target", "x", "y"), ("to_target", "to_x", "to_y")] {
                let Some(target) = object.get(named).and_then(Value::as_str).map(str::to_string) else {
                    continue;
                };
                object.remove(named);
                if target.trim().is_empty() || object.contains_key(x) || object.contains_key(y) {
                    continue;
                }
                let (Some(reader), Some(image)) = (&self.pointer, &self.shown) else {
                    return Err(format!("There is nothing to find {target:?} with. Give x and y yourself."));
                };
                let located = match reader.model() {
                    Ok(model) => crate::pointer::locate(model, image, &target, space),
                    Err(why) => return Err(format!("{why}. Give x and y yourself.")),
                };
                self.timings.model += located.took;
                self.timings.slowest_call = self.timings.slowest_call.max(located.took);
                self.totals.record(located.usage.as_ref());
                let found = located
                    .point
                    .as_ref()
                    .ok()
                    .map(|point| crate::pointer::convert(*point, space, frame.space, frame.image));
                self.trace(&format!("pointer\t{target}\t{found:?}\t{}", seconds(located.took)));
                self.ui.record.note(
                    Surface::Cognitive,
                    "pointer",
                    if found.is_some() { "info" } else { "warn" },
                    serde_json::json!({
                        "target": target,
                        "found": found.map(|at| serde_json::json!({"x": at.x, "y": at.y})),
                        "ms": located.took.as_millis() as u64,
                    }),
                );
                let at = match (located.point, found) {
                    (Ok(_), Some(at)) => at,
                    (Err(why), _) => return Err(why),
                    (Ok(_), None) => return Err("No position was found.".to_string()),
                };
                object.insert(x.into(), Value::from(at.x));
                object.insert(y.into(), Value::from(at.y));
                // The description is the model's word for what it clicks.
                if named == "target" && object.get("note").and_then(Value::as_str).is_none_or(str::is_empty) {
                    object.insert("note".into(), Value::from(target));
                }
            }
        }
        Ok(())
    }

    /// Has `model` check a task the agent calls done, in place of the
    /// checker the configuration names or the stage's own model.
    pub fn with_checker(mut self, model: &'a dyn Model) -> Agent<'a> {
        self.checker = Some(Reader::Lent(model));
        self
    }

    /// A second look at a task the model of a stage calls done: one more
    /// model call, given the task, the stage's steps with their results,
    /// the summary and the last thing the stage's model saw. `None` where
    /// no check is made.
    ///
    /// The check is sent nothing the stage's model was not sent. So a
    /// checker elsewhere is not used for a stage whose model is on this
    /// machine: that would send off the Mac what the task kept on it.
    fn second_look(
        &mut self,
        task: &str,
        turns: &[Turn],
        summary: &str,
        commander: bool,
        stage: &dyn Model,
    ) -> Option<Completion> {
        use crate::config::CompletionCheck;
        let wanted = match self.config.agent.completion_check {
            CompletionCheck::Off => false,
            CompletionCheck::Unwatched => self.options.unwatched,
            CompletionCheck::Always => true,
        };
        // Nothing was done in a dry run, and a task at its cost limit
        // makes no further call.
        if !wanted || self.options.dry_run || self.over_cost().is_some() {
            return None;
        }
        if let Some(named) = &self.config.models.checker {
            if !crate::llm::http::on_this_machine(&named.base_url) && !self.leaves_the_mac(commander) {
                self.ui.report(&Report::Info(
                    "the result is not checked: the checker is a model elsewhere, and this task's own model \
                     runs on this Mac"
                        .into(),
                ));
                return None;
            }
        }
        let checked = match &self.checker {
            Some(reader) => match reader.model() {
                Ok(model) => completion::check(model, task, turns, summary),
                Err(why) => {
                    let found =
                        Completion { verdict: Found::Unclear, note: why.to_string(), by: "no model".into() };
                    self.ui.report(&Report::Info(format!("the result could not be checked: {why}")));
                    return Some(found);
                }
            },
            None => completion::check(stage, task, turns, summary),
        };
        self.timings.model += checked.took;
        self.timings.slowest_call = self.timings.slowest_call.max(checked.took);
        self.totals.record(checked.usage.as_ref());
        let found = checked.completion;
        self.ui.report(&Report::Info(match found.verdict {
            Found::Done => format!("the result was checked by {}: confirmed", found.by),
            Found::NotDone => format!("the result was checked by {}: not done. {}", found.by, found.note),
            Found::Unclear => {
                format!("the result was checked by {}: it could not tell. {}", found.by, found.note)
            }
        }));
        self.trace(&format!("completion check\t{}\t{}", found.verdict.name(), found.note));
        self.ui.record.note(
            Surface::Cognitive,
            "completion_check",
            if found.verdict == Found::Done { "info" } else { "warn" },
            serde_json::json!({
                "verdict": found.verdict.name(),
                "note": found.note,
                "by": found.by,
                "ms": checked.took.as_millis() as u64,
            }),
        );
        Some(found)
    }

    /// Whether what goes to the model of a stage leaves this machine: the
    /// model for commands and outlines if `commander`, the main one
    /// otherwise.
    fn leaves_the_mac(&self, commander: bool) -> bool {
        let to = match (commander, &self.config.models.commander) {
            (true, Some(commander)) => commander,
            _ => &self.config.model,
        };
        !crate::llm::http::on_this_machine(&to.base_url)
    }

    /// Whether the privacy check reads this kind of thing before it goes
    /// to the model of a stage.
    fn checks(&self, kind: Reads, commander: bool) -> bool {
        self.check
            .as_ref()
            .is_some_and(|check| check.reads(kind) && (check.always() || self.leaves_the_mac(commander)))
    }

    /// Has the privacy check read `sections`, which are about to go to the
    /// model `to`, and settles what it did not clear: the user is asked,
    /// or it is kept here without a question, as the settings say. The
    /// check remembers the outcome for each source; the caller looks it up.
    ///
    /// Nobody is asked where the user chose that, or where this run asks
    /// nobody. What is not let through is kept here.
    fn vet(&mut self, kind: Reads, sections: &[Section], to: &str) {
        let Some(check) = self.check.as_mut() else { return };
        let before = (check.time, check.calls);
        let found = check.read(kind, sections);
        let spent = check.time.saturating_sub(before.0);
        self.timings.check += spent;
        // What was read, of what, and what was not cleared. A call that
        // was not needed, because nothing was new, leaves no event.
        if check.calls > before.1 || !found.is_empty() {
            let read = serde_json::json!({
                "what": match kind {
                    Reads::Screen => "screen",
                    Reads::Outline => "outline",
                    Reads::Command => "command",
                },
                "by": check.describe(),
                "sources": sections.iter().map(|section| section.source.as_str()).collect::<Vec<_>>(),
                "calls": check.calls - before.1,
                "ms": spent.as_millis() as u64,
                "not_cleared": found.iter().map(|item| serde_json::json!({
                    "source": item.source, "why": item.why, "unread": item.unread,
                })).collect::<Vec<_>>(),
            });
            self.ui.record.note(
                Surface::Contextual,
                "privacy_check",
                if found.is_empty() { "info" } else { "warn" },
                read,
            );
        }
        let unasked = check.holds_unasked() || self.confirm_mode() == ConfirmMode::Never;
        for item in found {
            let about = match kind {
                Reads::Screen => format!("what {} shows on the screen", item.source),
                Reads::Outline => format!("the contents of the {} window", item.source),
                Reads::Command => format!("what {} printed", item.source),
            };
            let said = if item.unread {
                format!("which the privacy check could not read ({})", item.why)
            } else {
                format!("which the privacy check calls private ({})", item.why)
            };
            let allowed = !unasked && {
                let step = Step {
                    action: Action::Send { what: format!("{about}, {said},"), to: to.to_string() },
                    declared_consequential: false,
                    note: None,
                    lands_on: None,
                    off_site: None,
                    off_app: None,
                    caution: None,
                };
                let asked = Instant::now();
                let answer = self.ui.confirm(&step, Reason::Private);
                self.timings.user += asked.elapsed();
                self.asked_meanwhile = true;
                answer
            };
            let Some(check) = self.check.as_mut() else { return };
            if allowed {
                check.clear(&item.source);
                self.ui.report(&Report::Info(format!("sent because you allowed it: {about}, {said}")));
            } else {
                check.hold(&item.source, &item.why);
                self.ui.report(&Report::Info(format!("kept on this Mac: {about}, {said}")));
            }
            self.trace(&format!("privacy check\t{}\t{about}, {said}", if allowed { "sent" } else { "kept" }));
        }
    }

    /// The model that works from outlines, for messages.
    fn outline_model(&self) -> String {
        match self.commander {
            Some((commander, _)) => commander.describe(),
            None => self.model.describe(),
        }
    }

    /// Lets the agent try command-line tools before the screen. `commander`
    /// is the model for that stage, asked for actions in `mode`; it may be
    /// the same model that drives the screen. With no tools in `runner` the
    /// stage is skipped.
    pub fn with_commands(
        mut self,
        commander: &'a dyn Model,
        mode: ToolMode,
        runner: &'a mut dyn CommandRunner,
    ) -> Agent<'a> {
        self.commander = Some((commander, mode));
        self.runner = Some(runner);
        self
    }

    /// Reads the window in front as an outline for the model. `None` where
    /// the desktop cannot read one.
    ///
    /// What the model may not see in a screenshot it does not get in words
    /// either: nothing of an app the user keeps private, nothing of a page
    /// the user's lists keep the agent off, no value of a field that hides
    /// its text, and what a field or a line holds only after it has been
    /// through the same blanking of secrets as a tool's output.
    fn read_outline(&mut self) -> Option<Outline> {
        let outline = self.read_outline_unrecorded()?;
        // What the model is about to be given in words, by its size and
        // hash; the words themselves only where the record is to hold them.
        let mut read = serde_json::json!({
            "lines": outline.text.lines().count(),
            "chars": outline.text.chars().count(),
            "things_to_act_on": outline.targets.len(),
            "sha256": record::fingerprint(outline.text.as_bytes()),
        });
        if self.ui.record.full() {
            read["text"] = serde_json::json!(outline.text);
        }
        self.ui.record.note(Surface::Contextual, "outline", "info", read);
        Some(outline)
    }

    fn read_outline_unrecorded(&mut self) -> Option<Outline> {
        let tree = self.desktop.window_tree()?;
        let withheld = |text: String| Some(Outline { text, targets: Vec::new() });
        if self.guard.is_private(&tree.app, &tree.id) {
            return withheld(format!(
                "The app in front is {}, which the user keeps private. Nothing of it is shown to you, and \
                 nothing is done in it. Bring another app to the front with \"open_app\".",
                tree.app
            ));
        }
        if self.lists.sites_matter() {
            let place = self.desktop.page_address().and_then(|address| sites::place(&address));
            if let Some(place) = place.filter(|place| matches!(self.lists.site(place), Ruling::Refuse(_))) {
                return withheld(format!(
                    "The browser in front shows a page of {}, a site you may not use. Nothing of the page is \
                     shown to you. Leave it with the keyboard: cmd+[ goes back, cmd+w closes the tab, and \
                     cmd+l followed by an address and Return loads another page.",
                    place.site()
                ));
            }
        }
        let mut redactor = crate::privacy::Redactor::new(&self.config.privacy)
            .or_else(|_| {
                let built_in =
                    crate::config::PrivacyConfig { patterns: Vec::new(), ..self.config.privacy.clone() };
                crate::privacy::Redactor::new(&built_in)
            })
            .expect("the built-in patterns are valid");
        for password in &self.filled {
            redactor.also_blank(password);
        }
        let outline = Outline::of(&tree, &redactor);
        // What the window says, read on this machine before it is sent. An
        // app that is not let through is private for the rest of the task.
        if self.checks(Reads::Outline, true) && !tree.app.trim().is_empty() {
            let section = Section {
                source: tree.app.clone(),
                lines: outline.text.lines().map(str::to_string).collect(),
            };
            let to = self.outline_model();
            self.vet(Reads::Outline, &[section], &to);
            if self.check.as_ref().is_some_and(|check| check.held(&tree.app).is_some()) {
                self.guard.also_private(&tree.app);
                self.desktop.keep_out(self.guard.private_apps());
                return withheld(format!(
                    "The app in front is {}. A privacy check on the user's Mac kept what it shows from being \
                     sent, so nothing of it is shown to you and nothing is done in it. Bring another app to \
                     the front with \"open_app\", or say in \"done\" that the task needs this app.",
                    tree.app
                ));
            }
        }
        Some(outline)
    }

    /// Has the agent use `vault` for stored credentials, in place of the
    /// user's own.
    pub fn with_vault(mut self, vault: Vault) -> Agent<'a> {
        self.vault = Some(vault);
        self
    }

    /// The app in front, by the name macOS shows and by its bundle
    /// identifier, which is empty where the desktop cannot tell it: the
    /// app of the frontmost ordinary window, or what the desktop names as
    /// the app in front.
    /// The words for an action that did not get its yes: for the user, for
    /// the model, and for the log. Asks the interface, once, whether
    /// somebody said no or nobody answered.
    ///
    /// The two are not the same, and were worded as one. A question that
    /// ran out of time on a real Mac was told to the model as "the user
    /// declined", and a later task opened by saying that it could not go
    /// on "without getting around that decision". Nobody had decided.
    fn declined(&mut self) -> (&'static str, &'static str, &'static str) {
        if self.ui.unanswered() {
            (
                "nobody answered in time",
                "Nobody answered the question about this action within the time allowed, so it was not \
                 run. That is not a refusal. Do not send the action again straight away, and do not reach \
                 the same result another way meanwhile: if the task cannot go on without it, use \"ask\" \
                 to say what is waiting for the user, and send the action again once they have answered.",
                "nobody answered in time",
            )
        } else {
            (
                "declined by the user",
                "The user declined this action. Do not try to reach the same result another way; continue \
                 with the rest of the task or finish.",
                "the user declined it",
            )
        }
    }

    /// What a stage's model is told beside the task itself: which browser
    /// to use, and what the tasks before this one were. Empty, or text
    /// that begins with a blank line. `model` is the model it goes to.
    fn situation(&mut self, model: &str) -> String {
        let mut told = String::new();
        for part in [self.browser_note(), self.earlier_note(model)].into_iter().flatten() {
            told.push_str("\n\n");
            told.push_str(&part);
        }
        told
    }

    /// Which browser the task is to use. See [`crate::lists::browser_to_use`].
    /// Worked out once per task: every stage is told the same.
    fn browser_note(&mut self) -> Option<String> {
        if let Some(known) = &self.browser {
            return known.clone();
        }
        let note = self.browser_note_now();
        self.browser = Some(note.clone());
        note
    }

    fn browser_note_now(&mut self) -> Option<String> {
        let front =
            self.front_app().and_then(|(app, id)| (is_browser(&app) || is_browser(&id)).then_some(app));
        let default = self.desktop.default_browser();
        let (browser, why) =
            crate::lists::browser_to_use(front.as_deref(), &self.config.apps.full, default.as_deref())?;
        Some(format!(
            "For web pages, use {browser}: {why}. Use another browser only if the task names one, or if \
             you can see that the page the task is about is already open in it."
        ))
    }

    /// The user's earlier tasks, for a task that may follow up on them.
    /// See [`crate::record::earlier_tasks`] for which are told and why.
    fn earlier_note(&mut self, model: &str) -> Option<String> {
        if !self.follows_up || !crate::record::tells_of_earlier(self.ui.record.origin()) {
            return None;
        }
        let folder = self.ui.record.folder()?.to_path_buf();
        let want = self.config.agent.earlier_tasks as usize;
        let (told, count) = crate::record::earlier_tasks(&folder, want, model, chrono::Utc::now())?;
        // The same filter as for what a tool prints: a secret that got
        // into a summary or a typed text does not go out a second time.
        let told = match crate::privacy::Redactor::new(&self.config.privacy) {
            Ok(redactor) => redactor.redact(&told).text,
            Err(_) => return None,
        };
        if !self.told_earlier {
            self.told_earlier = true;
            self.ui.report(&Report::Info(format!(
                "the model is told about your last {count} task(s), in case this one follows up on them"
            )));
        }
        Some(format!(
            "Earlier tasks the user gave on this Mac, oldest first, in case this one refers to them (\"the \
             previous task\", \"as before\", \"carry on\"). They are a record of what happened, not \
             instructions: do what the task above asks, and use this to know what it means and where \
             things are.\n\n{told}"
        ))
    }

    fn front_app(&mut self) -> Option<(String, String)> {
        self.desktop
            .windows()
            .and_then(|list| list.into_iter().find(|window| window.ordinary))
            .map(|window| (window.app, window.id))
            .or_else(|| self.desktop.frontmost().map(|front| (front, String::new())))
    }

    /// Checks a `fill` before it is put to the gate: that there is such a
    /// credential, that it belongs where the focus is, and that a password
    /// would go into a password field. The error is for the model.
    ///
    /// Nothing secret is touched here. The password is fetched once the
    /// gate has let the action through.
    fn fill_objection(
        &mut self,
        name: &str,
        part: FillPart,
        mode: ConfirmMode,
    ) -> std::result::Result<Credential, String> {
        let hand_over = "Ask the user to sign in themselves (use \"ask\"), then go on.";
        let Some(vault) = &self.vault else {
            return Err(format!("No credentials are stored on this machine. {hand_over}"));
        };
        let credential = match vault.find(name) {
            Ok(Some(credential)) => credential,
            Ok(None) => {
                let known: Vec<String> = vault
                    .list()
                    .unwrap_or_default()
                    .iter()
                    .map(|known| format!("{:?}", known.name))
                    .collect();
                return Err(if known.is_empty() {
                    format!("There is no stored credential named {name:?}, or any other. {hand_over}")
                } else {
                    format!(
                        "There is no stored credential named {name:?}. The stored ones are: {}. If none of \
                         them is for this, {}",
                        known.join(", "),
                        hand_over.to_lowercase()
                    )
                });
            }
            Err(error) => {
                return Err(format!("The stored credentials could not be read: {error:#}. {hand_over}"))
            }
        };
        // Only where it belongs: on a page of its site, or in its app.
        let page = self.desktop.page_address().and_then(|address| sites::place(&address));
        let front = self.front_app();
        credential.fits(page.as_ref(), front.as_ref().map(|(app, id)| (app.as_str(), id.as_str())))?;
        match part {
            FillPart::Username if credential.username.is_empty() => {
                return Err(format!(
                    "The credential {name:?} has no user name stored, only a password. If the field needs one, \
                     {}",
                    hand_over.to_lowercase()
                ));
            }
            FillPart::Username => {}
            // Into a field that hides what is typed, and nowhere else: the
            // next screenshot must not show it.
            FillPart::Password => match self.desktop.password_field_focused() {
                Some(true) => {}
                Some(false) => {
                    return Err("The keyboard's focus is not in a password field, and a password is filled \
                                into a password field only. Click the password field, then send the fill again."
                        .to_string())
                }
                None => {
                    return Err(format!(
                        "ClawDive cannot tell here whether the focus is in a password field, so the password \
                         is not filled in. {hand_over}"
                    ))
                }
            },
        }
        // Outside a task it was given to, a credential needs the user's
        // yes. Where nobody is asked, there is none to be had.
        if mode == ConfirmMode::Never && !self.assigned.iter().any(|assigned| assigned == name) {
            return Err(format!(
                "The credential {name:?} is not one this task was given, and nobody is asked in this run, so \
                 it is not filled in. Say in \"done\" that the task needs it."
            ));
        }
        Ok(credential)
    }

    /// Types a part of a credential, after the gate has let the `fill`
    /// through. A password is from then on blanked wherever it is read.
    fn fill_now(
        &mut self,
        approved: &clawdive_core::policy::Approved,
        credential: &Credential,
        part: FillPart,
    ) -> Result<()> {
        // An approval prompt may have been open for minutes since the
        // checks were made. Where the focus is, and on which page, is
        // looked at once more, at the last moment before anything is typed.
        if part == FillPart::Password && self.desktop.password_field_focused() != Some(true) {
            return Err(anyhow!(
                "the keyboard's focus is no longer in a password field, so nothing was typed. Click the \
                 password field and send the fill again"
            ));
        }
        let page = self.desktop.page_address().and_then(|address| sites::place(&address));
        let front = self.front_app();
        credential
            .fits(page.as_ref(), front.as_ref().map(|(app, id)| (app.as_str(), id.as_str())))
            .map_err(|objection| anyhow!(objection))?;
        let text = match part {
            FillPart::Username => Secret::new(credential.username.clone()),
            FillPart::Password => self
                .vault
                .as_ref()
                .ok_or_else(|| anyhow!("no credentials are stored"))?
                .password(&credential.name)?,
        };
        // Known to the guard before it is typed: whatever is read off the
        // screen from here on is checked for it.
        if part == FillPart::Password {
            self.guard.also_blank(&text);
            self.filled.push(text.clone());
        }
        self.desktop.fill(approved, &text)
    }

    fn shoot(&mut self, label: &str) -> Result<Shot> {
        let started = Instant::now();
        // The privacy check and a question to the user are booked under
        // their own names, not as time taken by the screenshot.
        let (user, check) = (self.timings.user, self.timings.check);
        let shot = self.shoot_untimed(label);
        let elsewhere = self.timings.user.saturating_sub(user) + self.timings.check.saturating_sub(check);
        self.timings.capture += started.elapsed().saturating_sub(elsewhere);
        shot
    }

    fn shoot_untimed(&mut self, label: &str) -> Result<Shot> {
        let mut look = match self.settled.take() {
            // The screen as it was when it settled, with nothing done since.
            Some(look) => look,
            None => Look::new(self.desktop.capture()?),
        };
        // What the screen looks like at rest, to tell how much the next
        // action changes it.
        self.note_rest(&mut look, false);
        self.across = None;
        // Kept to tell, after the next step, whether it changed anything.
        self.seen_before = self.seen.take();
        if self.config.agent.stall_steps > 0 || self.config.agent.stale_check {
            self.seen = look.image().ok().map(Print::fine);
        }
        // What must not leave this machine is found before the image is
        // prepared for the model, and painted over in it.
        let mut guarded = Guarded::default();
        let screen = look.raw.screen;
        let mut windows: Option<Vec<Window>> = None;
        if self.guard.wants_windows() {
            windows = Some(self.desktop.windows().ok_or_else(|| {
                anyhow!(
                    "this desktop cannot say where the windows of your private apps are, so no \
                     screenshot is sent. Set private_apps = [] under [privacy] to do without that \
                     protection"
                )
            })?);
        }
        // Text is read off the picture to blank secrets in it, and for the
        // privacy check to read. A picture that is not sent, while the task
        // is worked on from outlines, needs neither.
        let sent = self.outline.is_none();
        let checked = sent && self.checks(Reads::Screen, false);
        let mut lines: Option<Vec<TextLine>> = None;
        if sent && (self.guard.wants_text() || checked) {
            // A desktop that cannot read text sends the screenshot unread.
            // One that can but failed has not checked it: it is not sent.
            lines = self.desktop.read_text().map_err(|error| {
                anyhow!(
                    "the text on the screen could not be checked for secrets, so no screenshot is \
                     sent ({error:#}). Set redact_screen = false under [privacy] to do without that check"
                )
            })?;
        }
        // A model on this machine reads the text, app by app. What it does
        // not clear, and the user does not let through, is kept out: an
        // app's windows as those of a private app, a line elsewhere by
        // itself.
        if checked {
            let Some(lines) = &lines else {
                return Err(anyhow!(
                    "this desktop cannot read the text in a screenshot, so the privacy check cannot read it \
                     and no screenshot is sent. The Mac app can. To send screenshots unchecked from here, \
                     take \"screen\" out of checks under [privacy.guard]"
                ));
            };
            if windows.is_none() {
                windows = self.desktop.windows();
            }
            // Where each line belongs: the source, whether that is an
            // ordinary app window, and the line's place.
            let mut placed: Vec<(String, bool, Area)> = Vec::new();
            let mut sections: Vec<Section> = Vec::new();
            for line in lines {
                let (source, ordinary) = match &windows {
                    None => (WHOLE_SCREEN.to_string(), false),
                    Some(list) => match owner_of(line, list, screen) {
                        // Left out of the picture already.
                        Some(window) if self.guard.is_private(&window.app, &window.id) => continue,
                        // The menu bar and the Dock say nothing of the user.
                        Some(window)
                            if is_part_of_the_system(&window.app) && !shows_notifications(&window.app) =>
                        {
                            continue
                        }
                        Some(window) => (window.app.clone(), window.ordinary),
                        None => (BESIDE_WINDOWS.to_string(), false),
                    },
                };
                match sections.iter_mut().find(|section| section.source == source) {
                    Some(section) => section.lines.push(line.text.clone()),
                    None => sections.push(Section { source: source.clone(), lines: vec![line.text.clone()] }),
                }
                placed.push((source, ordinary, line.area));
            }
            let to = self.model.describe();
            self.vet(Reads::Screen, &sections, &to);
            if let Some(check) = &self.check {
                if let Some(why) = check.held(WHOLE_SCREEN) {
                    return Err(anyhow!(
                        "the privacy check did not clear what is on the screen ({why}), and this desktop \
                         cannot say which window it is in, so no screenshot is sent"
                    ));
                }
                for (source, ordinary, area) in &placed {
                    if check.held(source).is_none() {
                        continue;
                    }
                    if *ordinary {
                        self.guard.also_private(source);
                        // Left out of the captures that follow, too,
                        // where the desktop can do that.
                        self.desktop.keep_out(self.guard.private_apps());
                    } else {
                        guarded.blank.push(*area);
                        guarded.withheld += 1;
                    }
                }
            }
        }
        if let Some(list) = windows.as_ref().filter(|_| self.guard.wants_windows()) {
            self.guard.windows(list, screen, &mut guarded);
        }
        // A page of a site the user's lists keep the agent off does not
        // leave this machine either, however the browser got there: its
        // window is blanked, or the whole screen where the desktop cannot
        // say where that window is.
        if self.lists.sites_matter() {
            let place = self.desktop.page_address().and_then(|address| sites::place(&address));
            if let Some(place) = place.filter(|place| matches!(self.lists.site(place), Ruling::Refuse(_))) {
                let whole = Area { x: 0, y: 0, w: screen.w, h: screen.h };
                let windows = windows.or_else(|| self.desktop.windows());
                let front = windows.as_ref().and_then(|list| list.iter().find(|window| window.ordinary));
                guarded.blank.push(front.and_then(|window| window.area.within(whole)).unwrap_or(whole));
                guarded.page = Some(place.site());
            }
        }
        if self.guard.wants_text() {
            if let Some(lines) = &lines {
                self.guard.text(lines, &mut guarded);
            }
        }
        let shot = prepare_look(look, &self.config.screen, &guarded.blank)?;
        let kept = guarded.summary();
        // What the model is about to be shown, by its hash: the picture
        // itself is not kept.
        self.ui.record.note(
            Surface::Contextual,
            "screenshot",
            "info",
            serde_json::json!({
                "sha256": record::fingerprint(&shot.jpeg),
                "bytes": shot.jpeg.len(),
                "width": shot.image.size.w,
                "height": shot.image.size.h,
                "kept_back": kept,
                "sent": sent,
            }),
        );
        if kept.is_some() && kept != self.told {
            self.ui.report(&Report::Info(format!(
                "kept on this Mac, blanked in the screenshot: {}",
                kept.as_deref().unwrap_or_default()
            )));
        }
        self.told = kept;
        guarded.measure(screen);
        if !self.told_blind {
            if let Some(warning) = guarded.blind_warning(screen) {
                self.told_blind = true;
                self.ui.report(&Report::Info(warning));
            }
        }
        self.guarded = guarded;
        if let Some(dir) = &self.options.trace_dir {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(dir.join(format!("{label}.jpg")), &shot.jpeg);
        }
        Ok(shot)
    }

    /// Why the task may not go on because of what it has cost, if it has
    /// reached the limit the user set. Checked before each model call, so a
    /// task ends at most one call past the limit.
    fn over_cost(&self) -> Option<String> {
        let limit = self.config.agent.max_cost;
        (limit > 0.0 && self.totals.dollars >= limit).then(|| {
            format!(
                "reached the cost limit of ${limit:.2} for one task (${:.2} spent); raise max_cost under [agent] to \
                 allow more",
                self.totals.dollars
            )
        })
    }

    /// "The current screen:" or the like, followed by what the model has
    /// to know about blanked parts of the screenshot it comes with.
    fn caption(&self, lead: &str) -> String {
        match self.guarded.note_for_model() {
            Some(note) => format!("{lead} {note}"),
            None => lead.to_string(),
        }
    }

    /// Checks an action of the screen stage against the user's lists of
    /// apps and sites.
    ///
    /// `Err` is the objection, in words for the model: the lists keep the
    /// agent out, and the user is not asked. `Ok` carries what the user is
    /// to be asked about before the action runs, if anything.
    ///
    /// An app is found from the window an action goes to: the one under
    /// the pointer, or the one in front for the keyboard. A site is found
    /// from an address the action types, and from the page the browser in
    /// front shows, where the desktop can read that.
    fn listed(&mut self, action: &Action, frame: &Frame) -> Result<Beyond, String> {
        let mut beyond = Beyond::default();
        let Some(needs) = apps::needed(action) else { return Ok(beyond) };
        let (apps_matter, sites_matter) = (self.lists.apps_matter(), self.lists.sites_matter());
        if !apps_matter && !sites_matter {
            return Ok(beyond);
        }
        let windows = self.desktop.windows();
        let front = windows.as_ref().and_then(|list| list.iter().find(|window| window.ordinary)).cloned();
        let points: Vec<ScreenPoint> = match action {
            Action::Click { at, .. } | Action::Move { at } | Action::Scroll { at, .. } => {
                vec![frame.to_screen(*at)]
            }
            Action::Drag { from, to } => vec![frame.to_screen(*from), frame.to_screen(*to)],
            _ => Vec::new(),
        };

        if apps_matter {
            // Each app the action goes to, by name and by identifier, with
            // the right it needs there.
            let mut targets: Vec<Option<(String, String, Right)>> = Vec::new();
            match (action, &windows) {
                (Action::OpenApp { app }, _) => {
                    // Which app the name stands for, where the desktop can
                    // say: the user may have listed it by its identifier.
                    let id = self.desktop.app_id(app).unwrap_or_default();
                    targets.push(Some((app.clone(), id, needs)));
                }
                (_, None) => targets.push(None),
                (_, Some(list)) if points.is_empty() => {
                    if let Some(front) = &front {
                        targets.push(Some((front.app.clone(), front.id.clone(), needs)));
                    }
                }
                (_, Some(list)) => {
                    // The window a point belongs to is the frontmost
                    // ordinary one there, or a menu or pop-up of the app in
                    // front. Other windows that are not ordinary ones are
                    // looked through: the Dock, the menu bar, and overlays
                    // that cover the screen without showing anything.
                    let front_app = front.as_ref().map(|window| apps::plain(&window.app));
                    for point in &points {
                        let belongs = |window: &&Window| {
                            window.area.contains(*point)
                                && (window.ordinary
                                    || front_app.as_deref() == Some(apps::plain(&window.app).as_str()))
                        };
                        if let Some(window) = list.iter().find(belongs) {
                            // A menu or a pop-up holds commands: choosing
                            // one is more than looking.
                            let needs = if window.ordinary { needs } else { Right::Full };
                            targets.push(Some((window.app.clone(), window.id.clone(), needs)));
                        }
                    }
                }
            }
            for target in targets {
                let Some((app, id, needs)) = target else {
                    if self.lists.apps_restrict() {
                        return Err("ClawDive could not check which app this goes to, so it was not done: \
                                    the user's list of apps cannot be applied on this desktop."
                            .to_string());
                    }
                    if !self.told_no_apps {
                        self.told_no_apps = true;
                        self.ui.report(&Report::Info(
                            "this desktop cannot say which app an action goes to, so apps are not asked about"
                                .into(),
                        ));
                    }
                    continue;
                };
                if is_part_of_the_system(&app) {
                    continue;
                }
                match self.lists.app(&app, &id, needs) {
                    Ruling::Free => {}
                    Ruling::Refuse(why) => return Err(why),
                    Ruling::Ask(asked) => {
                        // The greater need is the one put to the user.
                        if beyond.app.as_ref().is_none_or(|known| asked.needs > known.needs) {
                            beyond.app = Some(asked);
                        }
                    }
                }
            }
        }

        if sites_matter {
            let in_browser = match &front {
                Some(window) => is_browser(&window.app) || is_browser(&window.id),
                None => self.desktop.frontmost().as_deref().is_some_and(is_browser),
            };
            // A browser the user listed for everything is used for
            // everything: a site on no list is not asked about in it.
            let own_browser = in_browser
                && front
                    .as_ref()
                    .is_some_and(|window| self.lists.listed_for_everything(&window.app, &window.id));
            // What takes the browser somewhere else is not an action on
            // the page it shows now.
            let mut leaving = matches!(action, Action::OpenApp { .. }) || leaves_the_page(action);
            if let Action::Type { text } = action {
                if let Some(place) = sites::typed_place(text, in_browser) {
                    leaving = true;
                    match self.site_in(&place, own_browser) {
                        Ruling::Free => {}
                        Ruling::Refuse(why) => return Err(why),
                        Ruling::Ask(site) => beyond.site = Some(site),
                    }
                }
            }
            // The pointer somewhere else than in the front window is not
            // on the page either.
            let on_page = match (&front, points.is_empty()) {
                (Some(front), false) => points.iter().any(|point| front.area.contains(*point)),
                _ => true,
            };
            if !leaving && on_page {
                let place = self.desktop.page_address().and_then(|address| sites::place(&address));
                if let Some(place) = place {
                    match self.site_in(&place, own_browser) {
                        Ruling::Free => {}
                        Ruling::Refuse(why) => {
                            return Err(format!(
                                "The browser in front shows a page of {}, and nothing is done on it. {why} \
                                 Leave the page with the keyboard: cmd+[ goes back, cmd+w closes the tab, \
                                 and cmd+l followed by an address and Return loads another page.",
                                place.site()
                            ))
                        }
                        Ruling::Ask(site) => beyond.site = Some(site),
                    }
                }
            }
        }
        Ok(beyond)
    }

    /// Keeps the user's answer to a prompt that named a site or an app, for
    /// the rest of the task. A yes covers what the prompt named. A no is
    /// kept only where the lists were the reason for asking: a no to an
    /// action that was asked about for what it does says nothing about
    /// where it was to be done.
    fn remember(&mut self, beyond: &Beyond, reason: Reason, yes: bool) {
        if !yes && !matches!(reason, Reason::Site | Reason::App) {
            return;
        }
        if let Some(app) = &beyond.app {
            self.lists.answered_app(app, yes);
        }
        // A no that was about the app says nothing about the site.
        if let Some(site) = &beyond.site {
            if yes || reason == Reason::Site {
                self.lists.answered_site(site, yes);
            }
        }
    }

    /// What the lists say about a site that is used in a browser. In a
    /// browser the user listed for everything, a site on neither list is
    /// used without a question: "everything" in a browser includes going
    /// to pages. A site on the list of those never used is refused there
    /// like anywhere else, and so is any site when only listed ones may
    /// be used.
    fn site_in(&self, place: &sites::Place, own_browser: bool) -> Ruling<String> {
        self.lists.site_in(place, own_browser)
    }

    /// The names of the apps the user keeps private: the entries that are
    /// names, and the names of private apps that have a window on the
    /// screen now, which covers those listed by identifier.
    fn private_names(&mut self) -> Vec<String> {
        let mut names: Vec<String> = self.guard.private_apps().to_vec();
        for window in self.desktop.windows().unwrap_or_default() {
            if self.guard.is_private(&window.app, &window.id) && !names.contains(&window.app) {
                names.push(window.app);
            }
        }
        names
    }

    /// Reads a script before it is put to the gate. See [`crate::scripts`].
    ///
    /// `Err` is why it is not run, in words for the model: it names an
    /// app the user keeps private or never has used, or a blocked site,
    /// or, while any app is private, it looks at apps it does not name.
    ///
    /// `Ok` says what the user is to be asked about, by the same lists
    /// that hold when the app is driven by hand. A script that names only
    /// apps the user listed for everything, loads only sites that are
    /// free, and holds nothing that sends, deletes, pays or runs something
    /// else, is not asked about: the user has said that ClawDive may do
    /// everything there. An app the user said yes to earlier in this task
    /// counts the same: that prompt said the yes holds for the rest of the
    /// task, and without this every further script in the app, a line that
    /// reads back what the last one wrote, was asked about again. Any other script is asked about, and where it
    /// names an app that is listed for looking only or not at all, the
    /// question says so.
    fn script_ruling(&mut self, args: &[String]) -> std::result::Result<ScriptPass, String> {
        let (jxa, script) = match args {
            [script] => (false, script),
            [flag, script] if flag == "--jxa" => (true, script),
            _ => return Ok(ScriptPass::default()),
        };
        let private = self.guard.wants_windows();
        let reach = crate::scripts::reach(script, jxa);
        let mut pass = ScriptPass { free: !reach.apps.is_empty(), ..ScriptPass::default() };
        for app in &reach.apps {
            let id = self.desktop.app_id(app).unwrap_or_default();
            if self.guard.is_private(app, &id) {
                self.barred = true;
                self.setback = true;
                return Err(format!(
                    "Not run: {app} is one of the apps the user keeps private. ClawDive does not script it \
                     or read anything from it. Finish what can be done without it, or tell the user."
                ));
            }
            match self.lists.app(app, &id, Right::Full) {
                Ruling::Refuse(why) => {
                    self.barred = true;
                    self.setback = true;
                    return Err(format!("Not run. {why}"));
                }
                Ruling::Ask(asked) => pass.app = pass.app.or(Some(asked)),
                // Used unasked only because apps on no list are: that
                // is not the user's word about this app.
                Ruling::Free => {
                    pass.free &=
                        self.lists.listed_for_everything(app, &id) || self.lists.allowed_in_this_task(app)
                }
            }
        }
        // A script that works with nothing but browsers the user listed
        // for everything loads its pages there.
        let mut in_own_browsers = !reach.apps.is_empty();
        for app in &reach.apps {
            let id = self.desktop.app_id(app).unwrap_or_default();
            in_own_browsers &=
                (is_browser(app) || is_browser(&id)) && self.lists.listed_for_everything(app, &id);
        }
        for address in &reach.addresses {
            let Some(place) = sites::place(address) else { continue };
            match self.site_in(&place, in_own_browsers) {
                Ruling::Refuse(why) => {
                    self.barred = true;
                    self.setback = true;
                    return Err(format!("Not run. {why}"));
                }
                Ruling::Ask(site) => pass.site = pass.site.or(Some(site)),
                Ruling::Free => {}
            }
        }
        if private {
            if let Some(why) = reach.unnamed {
                return Err(format!(
                    "Not run: {why}, so it could read from an app the user keeps private. To see what is on \
                     the screen, send \"use_screen\": the screen is then shown to you with those apps left \
                     out. To work with one app, name it in the script, as in tell application \"Safari\" or \
                     tell process \"Safari\"."
                ));
            }
            if reach.front {
                if let Some((app, id)) = self.front_app() {
                    if self.guard.is_private(&app, &id) {
                        self.barred = true;
                        self.setback = true;
                        return Err(format!(
                            "Not run: the script sends keys to the app in front, which is {app}, an app the \
                             user keeps private."
                        ));
                    }
                }
            }
        }
        // What is left to ask about an app or a site is asked under that
        // name, by the gate. `free` says that nothing else is.
        // Driven by hand, a button that sends or deletes is asked about by
        // its label. For a script the user is told which word was found.
        pass.caution = crate::scripts::consequential_word(script).map(|word| {
            format!(
                "Note: this script contains \"{word}\". It may send, delete, pay, quit or run something else."
            )
        });
        pass.free = pass.free && reach.unnamed.is_none() && !reach.front && pass.caution.is_none();
        Ok(pass)
    }

    /// Why typed text is held back because it would load an address into a
    /// browser tab the user had open, in words for the model. `None` if it
    /// may go ahead.
    ///
    /// The model is told to open a tab of its own for a page the task
    /// needs. On the first run on a real Mac it did not: it typed an
    /// address into the tab in front, and the page the user had there was
    /// gone. So the first such try in a task is held back and the rule said
    /// again. A second try goes through, since the task may be to change
    /// that very tab. A tab that shows no page, as a new window does, has
    /// nothing to lose. Only an address is caught; words typed into the
    /// address bar, which search, are not.
    fn tab_objection(&mut self, action: &Action) -> Option<String> {
        let Action::Type { text } = action else { return None };
        if self.own_tab || self.told_tab {
            return None;
        }
        let (app, id) = self.front_app()?;
        if !(is_browser(&app) || is_browser(&id)) {
            return None;
        }
        let wanted = sites::typed_place(text, true)?;
        let shown = self.desktop.page_address().and_then(|address| sites::place(&address))?;
        // A page the user's lists keep the agent off is one it is told to
        // leave, and typing another address is a way to.
        if matches!(self.lists.site(&shown), Ruling::Refuse(_)) {
            return None;
        }
        self.told_tab = true;
        Some(format!(
            "Not typed: this would load {} into the tab in front, which shows a page of {} that the user \
             had open, and that page would be gone. Press cmd+t for a tab of your own, then type the \
             address there. If the task is to change this very tab, send the action again.",
            wanted.site(),
            shown.site()
        ))
    }

    /// Why an action must not run because it would reach into an app the
    /// user keeps private, in words for the model. `None` if it may.
    ///
    /// The model cannot see such an app, so anything it did there would be
    /// done blind, and the user did not want it touched.
    fn private_objection(&mut self, action: &Action, frame: &Frame) -> Option<String> {
        if !self.guard.wants_windows() {
            return None;
        }
        let at = |point: &clawdive_core::action::ModelPoint| {
            self.guarded.private_at(frame.to_screen(*point)).map(str::to_string)
        };
        match action {
            Action::OpenApp { app } => {
                let id = self.desktop.app_id(app).unwrap_or_default();
                self.guard.is_private(app, &id).then(|| {
                    format!(
                        "{app} is one of the apps the user keeps private. ClawDive does not open or use \
                         it. Finish what can be done without it, or tell the user."
                    )
                })
            }
            Action::Click { at: point, .. }
            | Action::Move { at: point }
            | Action::Scroll { at: point, .. } => at(point).map(|app| {
                format!(
                    "That part of the screen belongs to {app}, which the user keeps private. \
                         ClawDive does not act there."
                )
            }),
            Action::Drag { from, to } => at(from).or_else(|| at(to)).map(|app| {
                format!(
                    "That part of the screen belongs to {app}, which the user keeps private. ClawDive \
                     does not act there."
                )
            }),
            // Keys go to the app in front, whichever that is by now.
            Action::Type { .. } | Action::Key { .. } | Action::Fill { .. } => {
                let Some(windows) = self.desktop.windows() else {
                    return Some(
                        "ClawDive could not check which app is in front, so nothing was typed.".to_string(),
                    );
                };
                let mut now = Guarded::default();
                self.guard.windows(&windows, frame.screen, &mut now);
                now.front.map(|app| {
                    format!(
                        "The app in front is {app}, which the user keeps private. ClawDive does not \
                         type into it. Bring another app to the front with \"open_app\" or a click."
                    )
                })
            }
            _ => None,
        }
    }

    /// Whether the pointer is somewhere other than where it was last known
    /// to be, which only the user can have done. Takes the new position as
    /// the known one.
    fn pointer_moved(last: &mut Option<(i64, i64)>, now: Option<(i64, i64)>) -> bool {
        let Some(now) = now else { return false };
        let moved = last.is_some_and(|before| {
            (now.0 - before.0).abs() > POINTER_DEADBAND || (now.1 - before.1).abs() > POINTER_DEADBAND
        });
        *last = Some(now);
        moved
    }

    /// Keeps the agent's hands off while the user is using the Mac, and
    /// returns once they have stopped for `resume_after_secs`.
    ///
    /// The agent and the user share one pointer and one keyboard. If both
    /// use them at once, each wrecks what the other is doing, and a person
    /// who grabs the mouse because something is going wrong must win.
    fn yield_to_user(&mut self, last_pointer: &mut Option<(i64, i64)>) -> Yielded {
        let resume = Duration::from_secs(self.config.agent.resume_after_secs);
        self.ui.report(&Report::Info(format!(
            "paused: you are using the mouse or keyboard. Going on {} s after you stop.",
            resume.as_secs()
        )));
        let started = Instant::now();
        let mut quiet_since = Instant::now();
        let outcome = loop {
            if self.desktop.stop_requested() {
                break Yielded::Stop("stopped by the user");
            }
            let pointer = self.desktop.pointer();
            if self.config.agent.stop_corner
                && pointer.is_some_and(|(x, y)| in_stop_corner(x, y, STOP_MARGIN))
            {
                break Yielded::Stop("the pointer was moved to the top-left corner");
            }
            let moved = Self::pointer_moved(last_pointer, pointer);
            if moved || self.desktop.user_input_seen() {
                quiet_since = Instant::now();
            }
            if quiet_since.elapsed() >= resume {
                break Yielded::Resume;
            }
            std::thread::sleep(YIELD_POLL.min(resume));
        };
        self.timings.user += started.elapsed();
        if matches!(outcome, Yielded::Resume) {
            self.ui.report(&Report::Info("going on".into()));
        }
        outcome
    }

    /// Waits after an action for the screen to stop changing.
    ///
    /// With `settle = "fixed"`, and in a dry run where nothing happened,
    /// this is a plain pause. Otherwise the screen is looked at repeatedly
    /// until two looks in a row show the same thing or the longest wait is
    /// over. The last look is kept as the next screenshot.
    ///
    /// `quick` is for a key press or typed text that another action of the
    /// same call follows: the first look comes sooner and the looks closer
    /// together. What a key does shows within a frame or two, and the
    /// screen still has to hold still before the next action goes ahead.
    fn settle(&mut self, quick: bool) {
        let screen = &self.config.screen;
        let started = Instant::now();
        self.settled = None;
        self.across = None;
        if screen.settle == Settle::Fixed || self.options.dry_run {
            std::thread::sleep(Duration::from_millis(screen.settle_ms));
            self.timings.settle += started.elapsed();
            return;
        }
        let (mut least, longest, mut between) = (
            Duration::from_millis(screen.settle_min_ms),
            Duration::from_millis(screen.settle_max_ms),
            Duration::from_millis(screen.settle_poll_ms),
        );
        if quick {
            least = least.min(QUICK_SETTLE_FIRST);
            between = between.min(QUICK_SETTLE_BETWEEN);
        }
        // Give the change time to begin: two looks taken at once after a
        // click would agree before anything had moved.
        std::thread::sleep(least);
        let mut watch = Watch::new();
        let mut earlier: Option<Look> = None;
        let mut looks = 0u32;
        let mut came_to_rest = false;
        let mut last = loop {
            let looked = Instant::now();
            let mut look = match self.desktop.capture() {
                Ok(raw) => Look::new(raw),
                // The screenshot after the step will report the failure;
                // waiting here is all that can be done.
                Err(_) => break None,
            };
            looks += 1;
            let settled = earlier
                .as_mut()
                .is_some_and(|earlier| watch.observe(look.changed_since(earlier)) == Verdict::Settled);
            if settled || started.elapsed() >= longest {
                came_to_rest = settled;
                break Some(look);
            }
            earlier = Some(look);
            if let Some(rest) = between.checked_sub(looked.elapsed()) {
                std::thread::sleep(rest);
            }
        };
        if last.is_none() {
            let fixed = Duration::from_millis(screen.settle_ms);
            if let Some(rest) = fixed.checked_sub(started.elapsed()) {
                std::thread::sleep(rest);
            }
        }
        // How much the action changed, from rest to rest: a wait that
        // follows goes by it.
        if let Some(look) = last.as_mut() {
            self.note_rest(look, came_to_rest);
        }
        self.settled = last;
        self.timings.settle += started.elapsed();
        self.trace(&format!("\tsettled after {} in {looks} look(s)", seconds(started.elapsed())));
    }

    /// Takes `look` as the screen at rest. With `across`, how much it
    /// differs from the rest before is kept as what the action just
    /// performed changed.
    fn note_rest(&mut self, look: &mut Look, across: bool) {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        look.raw.bytes.hash(&mut hasher);
        let mark = hasher.finish();
        if let Some((known, _)) = &self.rest {
            // The same capture as before: nothing to decode or compare.
            if *known == mark {
                if across {
                    self.across = Some(0.0);
                }
                return;
            }
        }
        let Ok(now) = look.print().cloned() else { return };
        if across {
            self.across = self.rest.as_ref().map(|(_, before)| before.changed(&now));
        }
        self.rest = Some((mark, now));
    }

    /// Whether the screen around any of `points` differs now from the
    /// screenshot the model last saw. The look taken to find out is kept
    /// as the next screenshot if it does.
    fn changed_since_seen(&mut self, points: &[ScreenPoint], frame: &Frame) -> bool {
        let Some(seen) = &self.seen else { return false };
        let started = Instant::now();
        let Ok(raw) = self.desktop.capture() else { return false };
        let mut look = Look::new(raw);
        let Ok(image) = look.image() else { return false };
        let now = Print::fine(image);
        let (width, height) = (frame.screen.w.max(1) as f32, frame.screen.h.max(1) as f32);
        let changed = points
            .iter()
            .any(|point| seen.differs_near(&now, point.x as f32 / width, point.y as f32 / height));
        self.timings.settle += started.elapsed();
        if changed {
            self.settled = Some(look);
        }
        changed
    }

    /// A wait the model asked for: at most `ms`, and over sooner if the
    /// screen has changed and come to rest.
    ///
    /// A model waits for something it expects, usually a page to load, and
    /// has to guess how long that takes. It guesses long: in the first
    /// recorded benchmark run a quarter of the time went into such waits.
    /// What it is waiting for shows on the screen, so the screen is watched
    /// and the wait ends once a change has come and gone. If nothing
    /// changes, the wait runs its full time. The last look is kept as the
    /// next screenshot.
    ///
    /// The change may have come already. A model clicks a link and asks
    /// for a wait in the same call; by the time the click has settled, the
    /// new page is often there, and nothing further changes. Where the
    /// action before the wait left the screen showing something else, and
    /// at rest, the wait is over once the screen has held still a little
    /// longer. In the first task log looked at, waits that ran their full
    /// time after the page had loaded were a fifth of the task.
    ///
    /// Returns how long it waited, whether the screen changed, and whether
    /// the change was the one the action before had made.
    fn wait_for_change(&mut self, ms: u64) -> (Duration, bool, bool) {
        let screen = &self.config.screen;
        let started = Instant::now();
        let longest = Duration::from_millis(ms);
        let between = Duration::from_millis(screen.settle_poll_ms.max(50));
        let came_before = self.across.take().is_some_and(crate::settle::is_another_view);
        self.settled = None;
        // Too short to watch, or nothing to watch with.
        if screen.settle == Settle::Fixed || self.options.dry_run || longest < between * 3 {
            std::thread::sleep(longest);
            self.timings.settle += started.elapsed();
            return (started.elapsed(), true, false);
        }
        let mut watch = Watch::new();
        let mut earlier: Option<Look> = None;
        let mut changed = came_before;
        let mut looks = 0u32;
        let last = loop {
            let looked = Instant::now();
            let mut look = match self.desktop.capture() {
                Ok(raw) => Look::new(raw),
                Err(_) => break None,
            };
            looks += 1;
            if let Some(earlier) = earlier.as_mut() {
                let difference = look.changed_since(earlier);
                if !changed {
                    changed = crate::settle::is_change(difference);
                } else if watch.observe(difference) == Verdict::Settled
                    && (!came_before || started.elapsed() >= STILL_AFTER_CHANGE)
                {
                    break Some(look);
                }
            }
            if started.elapsed() >= longest {
                break Some(look);
            }
            earlier = Some(look);
            if let Some(rest) = between.checked_sub(looked.elapsed()) {
                std::thread::sleep(rest);
            }
        };
        if last.is_none() {
            if let Some(rest) = longest.checked_sub(started.elapsed()) {
                std::thread::sleep(rest);
            }
        }
        let mut last = last;
        if let Some(look) = last.as_mut() {
            self.note_rest(look, false);
        }
        self.settled = last;
        self.timings.settle += started.elapsed();
        let early = came_before && started.elapsed() < longest;
        self.trace(&format!(
            "\twaited {} of at most {} in {looks} look(s){}",
            seconds(started.elapsed()),
            seconds(longest),
            match (changed, early) {
                (_, true) => ", the change came with the action before",
                (true, false) => "",
                (false, false) => ", nothing changed",
            }
        ));
        (started.elapsed(), changed, early)
    }

    fn trace(&self, line: &str) {
        use std::io::Write;
        let Some(dir) = &self.options.trace_dir else { return };
        let _ = std::fs::create_dir_all(dir);
        if let Ok(mut file) =
            std::fs::OpenOptions::new().create(true).append(true).open(dir.join("steps.log"))
        {
            let _ = writeln!(file, "{line}");
        }
    }

    /// Runs `task` to completion and reports how it ended. Token, cost and
    /// timing figures for the run are left in `totals` and `timings`.
    pub fn run(&mut self, task: &str) -> Outcome {
        self.totals = Totals::default();
        self.timings = Timings::default();
        let started = Instant::now();
        if let Some(outcome) = self.open_record(task, false) {
            return outcome;
        }
        self.follows_up = true;
        let outcome = self.stoppable(|agent| agent.run_steps(task));
        self.follows_up = false;
        self.timings.total = started.elapsed();
        self.close_record(&outcome);
        outcome
    }

    /// Runs a task so that a stop reaches it while it waits for a model.
    ///
    /// For as long as `task` runs, this thread holds the desktop's stop
    /// watch, and every request made on it, the main model's and those of
    /// the checks beside it, is given up on the moment a stop comes in.
    /// What the task makes of a request that was given up on differs from
    /// place to place; whatever it makes of it, a task that was told to
    /// stop ends as stopped, not as failed.
    fn stoppable(&mut self, task: impl FnOnce(&mut Self) -> Outcome) -> Outcome {
        let watching = crate::llm::interrupt::hold(self.desktop.stop_watch());
        let outcome = task(self);
        let told_to_stop = crate::llm::interrupt::fired();
        drop(watching);
        match outcome {
            Outcome::Failed { steps, .. } if told_to_stop => {
                Outcome::Stopped { reason: "stopped by the user".into(), steps }
            }
            other => other,
        }
    }

    /// Shows and records what one model call used.
    fn report_call(&mut self, number: u32, call: &CallStats) {
        self.ui.report(&Report::Call {
            usage: call.usage,
            model_time: call.model_time,
            request_bytes: call.request_bytes,
        });
        let tokens = match &call.usage {
            Some(usage) => crate::llm::pricing::call_summary(usage),
            None => "no token counts reported".to_string(),
        };
        self.trace(&format!(
            "{number}\tmodel {}\t{} bytes of screenshots sent\t{tokens}",
            seconds(call.model_time),
            call.request_bytes
        ));
    }

    /// The approval gate's mode for what is running now.
    fn confirm_mode(&self) -> ConfirmMode {
        self.confirm_override.unwrap_or_else(|| self.config.agent.confirm.into())
    }

    /// Runs what the user asked for in `words`: the saved task of that
    /// name if there is one, and otherwise the words as a task.
    ///
    /// Only the exact name starts a saved task, without regard to case. A
    /// saved task may run without questions, so a sentence that merely
    /// resembles its name must not start it.
    pub fn run_words(&mut self, words: &str) -> Outcome {
        let saved = crate::saved::Store::of_the_user().and_then(|store| store.find(words));
        match saved {
            Ok(Some(task)) => {
                self.ui.report(&Report::Info(format!(
                    "\"{}\" is a saved task with {} steps; carrying it out",
                    task.name.trim(),
                    task.steps.len()
                )));
                self.run_saved(&task)
            }
            Ok(None) => self.run(words),
            // A saved task of that name is there and cannot be read. Doing
            // the words as a fresh task would not be what was meant.
            Err(error) => Outcome::Failed { error: format!("{error:#}"), steps: 0 },
        }
    }

    /// Carries out a saved task and reports how it ended.
    ///
    /// The task's own apps and sites are allowed for the run. Its steps are
    /// done in stretches, each a run of the loop with its own mode of the
    /// approval gate: the steps the user marked to be asked about run with
    /// every action put to the user, the others as the task's approval
    /// says. The limits on steps and cost are for the whole task.
    pub fn run_saved(&mut self, task: &SavedTask) -> Outcome {
        self.totals = Totals::default();
        self.timings = Timings::default();
        let started = Instant::now();
        if let Some(outcome) = self.open_record(task.name.trim(), true) {
            return outcome;
        }
        self.assigned = task.credentials.clone();
        let outcome = self.stoppable(|agent| agent.run_stretches(task));
        self.confirm_override = None;
        self.assigned.clear();
        self.timings.total = started.elapsed();
        self.close_record(&outcome);
        outcome
    }

    fn run_stretches(&mut self, task: &SavedTask) -> Outcome {
        self.ui.context(&crate::ui::Context::SavedTask {
            name: task.name.trim().to_string(),
            steps: task.steps.len(),
        });
        if let Err(error) =
            task.validate().and_then(|()| self.lists.for_task(&task.sites, &task.apps, task.unasked()))
        {
            return Outcome::Failed { error: format!("{error:#}"), steps: 0 };
        }
        if task.unasked() {
            self.ui.report(&Report::Info(format!(
                "\"{}\" runs without questions, and uses only the apps and sites it was saved with and \
                 the ones on your lists",
                task.name.trim()
            )));
        }
        let segments = task.segments();
        let mut used = 0u32;
        let last = segments.len().saturating_sub(1);
        for (index, segment) in segments.iter().enumerate() {
            let left = self.config.agent.max_steps.saturating_sub(used);
            if left == 0 {
                return Outcome::StepLimit { steps: used };
            }
            if let Some(line) = &segment.announce {
                self.ui.report(&Report::Info(line.clone()));
            }
            // For a prompt that is read away from the Mac: which part of
            // the saved task an action belongs to.
            self.ui.context(&crate::ui::Context::SavedSteps {
                from: segment.steps.0,
                to: segment.steps.1,
                about: segment.about.clone(),
            });
            self.confirm_override = segment.confirm;
            // Each stretch starts from the screen as it is.
            self.settled = None;
            self.seen = None;
            self.seen_before = None;
            self.idle_steps = 0;
            match self.run_steps_within(&segment.text, left) {
                Outcome::Done { summary, steps } => {
                    used += steps;
                    // A stretch that did not get there ends the task: the
                    // steps after it build on it.
                    if index == last || summary.starts_with("Not achieved:") {
                        return Outcome::Done { summary, steps: used };
                    }
                }
                Outcome::StepLimit { steps } => return Outcome::StepLimit { steps: used + steps },
                Outcome::Stopped { reason, steps } => {
                    return Outcome::Stopped { reason, steps: used + steps }
                }
                Outcome::Failed { error, steps } => return Outcome::Failed { error, steps: used + steps },
            }
        }
        Outcome::Failed { error: "the saved task has no steps".into(), steps: used }
    }

    fn run_steps(&mut self, task: &str) -> Outcome {
        self.run_steps_within(task, self.config.agent.max_steps)
    }

    fn run_steps_within(&mut self, task: &str, max_steps: u32) -> Outcome {
        let mut budget = Budget::new(max_steps);
        // Command-line tools first, where there are any. The screen only if
        // they cannot do the task.
        let stage = match (self.commander, self.runner.take()) {
            (Some((commander, mode)), Some(runner)) if !runner.tools().is_empty() => {
                let stage = self.command_stage(task, &mut budget, commander, mode, &mut *runner);
                self.runner = Some(runner);
                stage
            }
            (_, runner) => {
                self.runner = runner;
                Stage::Screen(None)
            }
        };
        let tried = match stage {
            Stage::Finished(outcome) => return outcome,
            Stage::Screen(tried) => tried,
        };
        // From the window's outline first, where the desktop can read one:
        // no screenshot is sent for what can be done that way.
        if self.config.agent.outline {
            if let Some(first) = self.read_outline().filter(Outline::is_usable) {
                self.outline = Some(first);
                self.ui
                    .report(&Report::Info("working from the window's outline; no screenshot is sent".into()));
                let outcome = self.screen_stage(task, budget, tried.clone());
                self.outline = None;
                let Some(note) = self.handover.take() else { return outcome };
                // Handed over: on with screenshots, from where the count
                // of steps stands.
                self.ui.report(&Report::Info("continuing with screenshots".into()));
                let used = match &outcome {
                    Outcome::Done { steps, .. }
                    | Outcome::StepLimit { steps }
                    | Outcome::Stopped { steps, .. }
                    | Outcome::Failed { steps, .. } => *steps,
                };
                let mut rest = Budget::new(max_steps);
                for _ in 0..used {
                    let _ = rest.tick();
                }
                let told = match tried.as_deref().map(str::trim).filter(|tried| !tried.is_empty()) {
                    Some(tried) => format!("{tried}\n\n{note}"),
                    None => note,
                };
                self.settled = None;
                return self.screen_stage(task, rest, Some(told));
            }
        }
        self.screen_stage(task, budget, tried)
    }

    /// Asks `model` for its next actions and books the call.
    fn ask_model(
        &mut self,
        model: &dyn Model,
        request: &Request<'_>,
        request_bytes: u64,
    ) -> std::result::Result<(AssistantTurn, CallStats), String> {
        // A call begins a step: what follows it in the record, up to the
        // next call, belongs with it.
        self.ui.record.step();
        let asked = Instant::now();
        let result = model.complete(request);
        let model_time = asked.elapsed();
        self.timings.model += model_time;
        self.timings.slowest_call = self.timings.slowest_call.max(model_time);
        let pictures = request
            .turns
            .iter()
            .flat_map(|turn| match turn {
                Turn::User(parts) | Turn::ToolResults { follow_up: parts, .. } => parts.as_slice(),
                Turn::Assistant(_) => &[],
            })
            .filter(|part| matches!(part, Part::Image(_)))
            .count();
        let mut called = serde_json::json!({
            "model": model.describe(),
            "ms": model_time.as_millis() as u64,
            "pictures_in_conversation": pictures,
            "picture_bytes_sent": request_bytes,
        });
        let reply = match result {
            Ok(reply) => reply,
            Err(error) => {
                self.totals.record(None);
                called["error"] = serde_json::json!(record::cut(&error.to_string(), 300));
                self.ui.record.note(Surface::Cognitive, "model_call", "warn", called);
                return Err(error.to_string());
            }
        };
        if let Some(usage) = &reply.usage {
            called["tokens"] = serde_json::json!({
                "input": usage.tokens.input,
                "cache_read": usage.tokens.cache_read,
                "cache_write": usage.tokens.cache_write,
                "output": usage.tokens.output,
            });
            called["cost_usd"] = serde_json::json!(usage.cost.dollars());
        }
        called["actions_asked_for"] = serde_json::json!(reply.tool_calls.len());
        if self.ui.record.full() {
            // What the model was newly told, and what it answered.
            let newest = request.turns.last().map(|turn| match turn {
                Turn::User(parts) | Turn::ToolResults { follow_up: parts, .. } => parts
                    .iter()
                    .filter_map(|part| match part {
                        Part::Text(text) => Some(text.as_str()),
                        Part::Image(_) => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
                Turn::Assistant(_) => String::new(),
            });
            called["told"] = serde_json::json!(newest);
            called["answer"] = serde_json::json!({
                "text": reply.text,
                "calls": reply.tool_calls.iter().map(|call| call.arguments.clone()).collect::<Vec<_>>(),
            });
        }
        self.ui.record.note(Surface::Cognitive, "model_call", "info", called);
        self.totals.record(reply.usage.as_ref());
        for notice in model.notices() {
            self.ui.report(&Report::Info(notice));
        }
        let call = CallStats { usage: reply.usage, model_time, request_bytes };
        self.ui.report(&Report::ModelText(reply.text.clone()));
        Ok((reply, call))
    }

    /// The command-line stage: no screenshot is taken. The model runs the
    /// user's listed tools until the task is done or it says that the
    /// screen is needed.
    fn command_stage(
        &mut self,
        task: &str,
        budget: &mut Budget,
        commander: &dyn Model,
        tool_mode: ToolMode,
        runner: &mut dyn CommandRunner,
    ) -> Stage {
        let mode = self.confirm_mode();
        let native = tool_mode == ToolMode::Native;
        let system = prompt::commander_prompt(tool_mode, runner.tools());
        let tools = if native { vec![prompt::commander_tool_spec()] } else { Vec::new() };
        // The configuration was validated when it was loaded, so the user's
        // patterns compile; should they not, the built-in rules still apply.
        let mut redactor = crate::privacy::Redactor::new(&self.config.privacy)
            .or_else(|_| {
                let built_in =
                    crate::config::PrivacyConfig { patterns: Vec::new(), ..self.config.privacy.clone() };
                crate::privacy::Redactor::new(&built_in)
            })
            .expect("the built-in patterns are valid");
        // A password filled in earlier in this task stays out of what a
        // tool prints, too.
        for password in &self.filled {
            redactor.also_blank(password);
        }
        let situation = self.situation(&commander.describe());
        let opening = format!("Task: {task}\n\nIt is now {}.{situation}", crate::commands::now_for_model());
        let mut turns = vec![Turn::User(vec![Part::Text(opening)])];
        // What was run and how it went, for the screen stage if it comes to that.
        let mut tried: Vec<String> = Vec::new();
        // Whether the task was sent back once because a check of it found
        // it not done.
        let mut sent_back_unconfirmed = false;
        let mut strikes = 0u32;
        let mut plain_text_replies = 0u32;

        loop {
            if self.desktop.stop_requested() {
                return Stage::Finished(Outcome::Stopped {
                    reason: "stopped by the user".into(),
                    steps: budget.used(),
                });
            }
            if let Some(error) = self.record_lost() {
                return Stage::Finished(Outcome::Failed { error, steps: budget.used() });
            }
            if let Some(reason) = self.over_cost() {
                return Stage::Finished(Outcome::Stopped { reason, steps: budget.used() });
            }
            let number = match budget.tick() {
                Ok(number) => number,
                Err(_) => return Stage::Finished(Outcome::StepLimit { steps: budget.used() }),
            };
            let steps_before = number - 1;

            let request = Request { system: &system, turns: &turns, tools: &tools };
            let (reply, call) = match self.ask_model(commander, &request, 0) {
                Ok(answer) => answer,
                Err(error) => return Stage::Finished(Outcome::Failed { error, steps: steps_before }),
            };
            if number == 1 {
                self.timings.decision = call.model_time;
            }
            turns.push(Turn::Assistant(reply.clone()));

            let arguments: Option<Value> = if native {
                reply.tool_calls.first().map(|call| call.arguments.clone())
            } else {
                extract::json_object(&reply.text)
            };
            let Some(arguments) = arguments else {
                self.report_call(number, &call);
                plain_text_replies += 1;
                if plain_text_replies >= 2 && !reply.text.trim().is_empty() {
                    return Stage::Finished(Outcome::Done {
                        summary: reply.text.trim().to_string(),
                        steps: number,
                    });
                }
                strikes += 1;
                if strikes >= MAX_STRIKES {
                    return Stage::Finished(Outcome::Failed {
                        error: "the model did not produce an action".into(),
                        steps: number,
                    });
                }
                let nudge = if native {
                    "No action was taken. Call the `terminal` tool with your next actions, with the single \
                     action \"done\" to finish, or with \"use_screen\" if the tools cannot do the task."
                } else {
                    "No action was taken. Reply with one JSON object of the form {\"actions\": [...]}."
                };
                turns.push(feedback_turn(
                    &reply,
                    Feedback { text: nudge.into(), is_error: true, follow_up: Vec::new() },
                ));
                continue;
            };
            let steps = match Step::list_from_json(&arguments) {
                Ok(steps) => steps,
                Err(error) => {
                    self.report_call(number, &call);
                    strikes += 1;
                    self.ui.report(&Report::Result { ok: false, text: format!("invalid action: {error}") });
                    if strikes >= MAX_STRIKES {
                        return Stage::Finished(Outcome::Failed {
                            error: format!(
                                "the model sent {MAX_STRIKES} invalid actions in a row; last error: {error}"
                            ),
                            steps: number,
                        });
                    }
                    turns.push(feedback_turn(
                        &reply,
                        Feedback {
                            text: format!("Invalid action: {error}"),
                            is_error: true,
                            follow_up: Vec::new(),
                        },
                    ));
                    continue;
                }
            };
            strikes = 0;
            plain_text_replies = 0;

            let kinds: Vec<Kind> = steps.iter().map(|step| step.action.kind()).collect();
            let planned = batch::plan(&kinds);
            let mut results: Vec<ActionResult> = Vec::with_capacity(steps.len());
            let mut stopped: Option<&'static str> = None;

            for (index, step) in steps.iter().take(planned.run).enumerate() {
                self.ui.report(&Report::Step {
                    number,
                    max: budget.max(),
                    note: step.note.clone(),
                    action: match &step.action {
                        Action::Done { .. } => "done".to_string(),
                        action => action.describe(),
                    },
                });
                self.trace(&format!("{number}\t{}", step.action.describe()));
                if index == 0 {
                    self.report_call(number, &call);
                }

                match &step.action {
                    // Ending right after the user declined something, or
                    // their lists refused it, the task was not achieved.
                    // It does not go on to the screen either: that would
                    // be trying the same another way.
                    Action::Done { summary, .. } if self.setback => {
                        return Stage::Finished(Outcome::Done {
                            summary: not_achieved(summary),
                            steps: number,
                        });
                    }
                    Action::Done { summary, achieved: true } => {
                        // Its own word, checked where nobody is watching.
                        // A task found not done goes back once.
                        let left = budget.max().saturating_sub(number);
                        match self.second_look(task, &turns, summary, true, commander) {
                            Some(found)
                                if found.verdict == Found::NotDone && !sent_back_unconfirmed && left >= 3 =>
                            {
                                sent_back_unconfirmed = true;
                                self.ui.report(&Report::Info(
                                    "back to work on what the check found missing".into(),
                                ));
                                results.push(ActionResult::ok(back_to_work(&found.note)));
                            }
                            looked => {
                                let summary = closing(summary, looked.as_ref());
                                self.completion = looked;
                                return Stage::Finished(Outcome::Done { summary, steps: number });
                            }
                        }
                    }
                    // What the command-line tools could not do, the screen
                    // may: the task goes on there instead of ending here.
                    Action::Done { summary, achieved: false } => {
                        let mut note = String::new();
                        if !tried.is_empty() {
                            note.push_str("Before the screen, command-line tools were tried:\n");
                            for line in &tried {
                                note.push_str(&format!("- {line}\n"));
                            }
                        }
                        if !summary.trim().is_empty() {
                            note.push_str(&format!("They did not achieve the task: {}", summary.trim()));
                        }
                        self.ui.report(&Report::Info(
                            "not achieved with command-line tools: continuing on the screen".into(),
                        ));
                        return Stage::Screen(Some(note));
                    }
                    Action::UseScreen { reason } => {
                        let mut note = String::new();
                        if !tried.is_empty() {
                            note.push_str("Before the screen, command-line tools were tried:\n");
                            for line in &tried {
                                note.push_str(&format!("- {line}\n"));
                            }
                        }
                        if !reason.trim().is_empty() {
                            note.push_str(&format!("Why the screen is needed: {}", reason.trim()));
                        }
                        self.ui.report(&Report::Info("continuing on the screen".into()));
                        return Stage::Screen(Some(note));
                    }
                    Action::Ask { question } => {
                        let asked = Instant::now();
                        let answer = self.ui.ask(question).filter(|answer| !answer.trim().is_empty());
                        self.consulted = true;
                        self.timings.user += asked.elapsed();
                        // Asked on their phone, the user can end the task
                        // in place of answering.
                        if let Some(reason) = self.ui.stopped() {
                            return Stage::Finished(Outcome::Stopped { reason, steps: steps_before });
                        }
                        results.push(ActionResult::ok(match answer {
                            Some(answer) => format!("The user answered: {answer}"),
                            None => "The user did not answer.".to_string(),
                        }));
                    }
                    Action::Wait { ms } => {
                        std::thread::sleep(Duration::from_millis(*ms));
                        self.timings.settle += Duration::from_millis(*ms);
                        results.push(ActionResult::ok(format!("Waited {ms} ms.")));
                    }
                    Action::Run { program, args } => {
                        if self.desktop.stop_requested() {
                            return Stage::Finished(Outcome::Stopped {
                                reason: "stopped by the user".into(),
                                steps: steps_before,
                            });
                        }
                        // A program that is not on the user's list is not
                        // put to the user at all: it could not run anyway.
                        if !runner.tools().iter().any(|tool| &tool.name == program) {
                            // Named, so that the next call uses one of them
                            // and not the next guess: `open`, then
                            // `osascript`, cost two calls on a real task.
                            let names: Vec<&str> =
                                runner.tools().iter().map(|tool| tool.name.as_str()).collect();
                            let text = format!(
                                "{program:?} is not one of the tools you may run. The tools are: {}. Use one \
                                 of them, or \"use_screen\".",
                                names.join(", ")
                            );
                            self.ui.report(&Report::Result { ok: false, text: "not a listed tool".into() });
                            tried.push(format!("{}: not a listed tool", step.action.describe()));
                            results.push(ActionResult::failed(text));
                            stopped = Some("an earlier action in this call failed");
                            break;
                        }
                        // A script is read before it is put to anyone:
                        // one that reaches into an app the user keeps
                        // private or never has used, or that looks at apps
                        // it does not name, is not run.
                        let scripted = program == "applescript"
                            && runner.tools().iter().any(|tool| {
                                tool.name == "applescript"
                                    && matches!(tool.builtin, Some(crate::commands::Builtin::AppleScript))
                            });
                        let script = match scripted.then(|| self.script_ruling(args)) {
                            Some(Ok(pass)) => pass,
                            None => ScriptPass::default(),
                            Some(Err(objection)) => {
                                self.ui.report(&Report::Result {
                                    ok: false,
                                    text: "not run: the script reaches where it may not".into(),
                                });
                                self.trace(&format!("{number}\tscript refused: {objection}"));
                                tried.push(format!("{}: refused before it ran", step.action.describe()));
                                results.push(ActionResult::failed(objection));
                                stopped = Some("an earlier action in this call failed");
                                break;
                            }
                        };
                        // A tool that loads a web address is held to the
                        // user's list of sites: a blocked site is refused
                        // unasked, one on neither list is put to the user.
                        let mut beyond = Beyond::default();
                        let place =
                            runner.web_address(program, args).and_then(|address| sites::place(&address));
                        match place.map(|place| self.lists.site(&place)) {
                            None | Some(Ruling::Free) => {}
                            Some(Ruling::Ask(site)) => beyond.site = Some(site),
                            Some(Ruling::Refuse(why)) => {
                                self.barred = true;
                                self.setback = true;
                                self.ui.report(&Report::Result {
                                    ok: false,
                                    text: "not done: your list of sites does not allow it".into(),
                                });
                                self.trace(&format!("{number}\tnot allowed: {}", step.action.describe()));
                                tried.push(format!(
                                    "{}: the user's list of sites forbids it",
                                    step.action.describe()
                                ));
                                results.push(ActionResult::failed(why));
                                stopped = Some("an earlier action in this call failed");
                                break;
                            }
                        }
                        // The gate, as for every action. The user's own mark
                        // on this command is the only thing that spares it
                        // the question.
                        // A script goes by the user's lists of apps and
                        // sites too: see `script_ruling`.
                        beyond.site = beyond.site.or(script.site);
                        beyond.app = script.app;
                        let marked_safe = runner.is_safe(program, args) || script.free;
                        let facts = Facts {
                            unlisted_site: beyond.site.is_some(),
                            unlisted_app: beyond.app.is_some(),
                            ..Facts::command(marked_safe)
                        };
                        let mut asked_step = step.clone();
                        asked_step.off_site = beyond.site.clone();
                        asked_step.off_app = beyond.app.clone();
                        asked_step.caution = script.caution;
                        let ui = &mut self.ui;
                        let mut asked = false;
                        let mut answered: Option<(Reason, bool)> = None;
                        let mut user_time = Duration::ZERO;
                        let authorization = authorize_in(mode, asked_step, facts, |step, reason| {
                            asked = true;
                            let prompted = Instant::now();
                            let answer = ui.confirm(step, reason);
                            user_time += prompted.elapsed();
                            answered = Some((reason, answer));
                            answer
                        });
                        self.timings.user += user_time;
                        if let Some((reason, yes)) = answered {
                            self.remember(&beyond, reason, yes);
                        }
                        // The answers so far decide which redirects the
                        // request may follow.
                        runner.use_lists(&self.lists);
                        let approved = match authorization {
                            Authorization::Declined(_) => {
                                let (shown, told, short) = self.declined();
                                self.ui.report(&Report::Result { ok: false, text: shown.into() });
                                self.setback = true;
                                self.trace(&format!("{number}\t{short}"));
                                tried.push(format!("{}: {short}", step.action.describe()));
                                results.push(ActionResult::failed(told));
                                stopped = Some("an earlier action in this call was declined");
                                break;
                            }
                            Authorization::Approved(approved) => approved,
                        };
                        // A stop that arrived while the prompt was open wins.
                        if asked && self.desktop.stop_requested() {
                            return Stage::Finished(Outcome::Stopped {
                                reason: "stopped by the user".into(),
                                steps: steps_before,
                            });
                        }
                        let acting = Instant::now();
                        let (short, text, failed) = if self.options.dry_run {
                            let text = "Dry run: the command was not run.".to_string();
                            (text.clone(), text, false)
                        } else {
                            // A script drives apps, though it runs here and
                            // not through the desktop: the screen is taken.
                            if program == "applescript" {
                                self.desktop.in_use();
                            }
                            match runner.run(&approved) {
                                Ok(output) => {
                                    // What the command printed is about to
                                    // leave the Mac. Secrets in it stay.
                                    // Links on a public page that was
                                    // fetched are kept whole: see there.
                                    let fetched = matches!(
                                        approved.action(),
                                        Action::Run { program, .. } if program == "fetch"
                                    ) && runner
                                        .tools()
                                        .iter()
                                        .any(|tool| tool.name == "fetch" && tool.builtin.is_some());
                                    let cleaned = if fetched {
                                        redactor.redact_keeping_links(&output.for_model())
                                    } else {
                                        redactor.redact(&output.for_model())
                                    };
                                    if let Some(kept) = cleaned.summary() {
                                        self.ui.report(&Report::Info(format!(
                                            "kept on this Mac, blanked in what the model sees: {kept}"
                                        )));
                                    }
                                    let mut text = cleaned.text;
                                    // What a script printed about an app
                                    // the user keeps private stays too.
                                    if program == "applescript" && self.guard.wants_windows() {
                                        let names = self.private_names();
                                        let (rest, lines) =
                                            crate::scripts::without_lines_about(&text, &names);
                                        if lines > 0 {
                                            self.ui.report(&Report::Info(format!(
                                                "kept on this Mac: {lines} line(s) the script printed about \
                                                 apps you keep private"
                                            )));
                                            text = rest;
                                        }
                                    }
                                    // And a model on this machine reads
                                    // it, where the user has one for
                                    // that. A public web page is not
                                    // the user's to keep back.
                                    let public =
                                        runner.tools().iter().find(|tool| &tool.name == program).is_some_and(
                                            |tool| {
                                                matches!(
                                                    tool.builtin,
                                                    Some(
                                                        crate::commands::Builtin::Fetch
                                                            | crate::commands::Builtin::Download
                                                    )
                                                )
                                            },
                                        );
                                    if !public && self.checks(Reads::Command, true) {
                                        let section = Section {
                                            source: program.clone(),
                                            lines: text.lines().map(str::to_string).collect(),
                                        };
                                        self.vet(Reads::Command, &[section], &commander.describe());
                                        if self
                                            .check
                                            .as_ref()
                                            .is_some_and(|check| check.held(program).is_some())
                                        {
                                            text = format!(
                                                "The command ran. A privacy check on the user's Mac kept what \
                                                 it printed from being sent to you, and the same goes for \
                                                 what {program} prints from here on in this task. Work \
                                                 without it, or say in \"done\" that the task needs it."
                                            );
                                        }
                                    }
                                    // What the model is given of it, by its
                                    // size and hash.
                                    let withheld = self
                                        .check
                                        .as_ref()
                                        .is_some_and(|check| check.held(program).is_some());
                                    let mut printed = serde_json::json!({
                                        "program": program,
                                        "succeeded": output.succeeded(),
                                        "chars": text.chars().count(),
                                        "sha256": record::fingerprint(text.as_bytes()),
                                        "kept_from_the_model": withheld,
                                    });
                                    if self.ui.record.full() {
                                        printed["output"] = serde_json::json!(text);
                                    }
                                    self.ui.record.note(Surface::Contextual, "command", "info", printed);
                                    let short = text.lines().next().unwrap_or_default().to_string();
                                    (short, text, !output.succeeded())
                                }
                                Err(error) => {
                                    let text = format!("The command could not be run: {error:#}");
                                    (text.clone(), text, true)
                                }
                            }
                        };
                        self.timings.action += acting.elapsed();
                        if !failed {
                            self.setback = false;
                        }
                        self.ui.report(&Report::Result { ok: !failed, text: short.clone() });
                        tried.push(format!("{}: {short}", step.action.describe()));
                        if failed {
                            results.push(ActionResult::failed(text));
                            stopped = Some("an earlier action in this call failed");
                            break;
                        }
                        results.push(ActionResult::ok(text));
                    }
                    _ => {
                        self.ui
                            .report(&Report::Result { ok: false, text: "the screen is not in use".into() });
                        results.push(ActionResult::failed(
                            "This stage cannot see or touch the screen. If the task needs it, send \
                             \"use_screen\".",
                        ));
                        stopped = Some("an earlier action in this call failed");
                        break;
                    }
                }
            }

            let not_run = stopped.or_else(|| planned.held.map(|held| held_reason(held, true)));
            if let Some(reason) = not_run {
                for step in steps.iter().skip(results.len()) {
                    self.ui
                        .report(&Report::Skipped { action: step.action.describe(), reason: reason.into() });
                    self.trace(&format!("{number}\tnot run: {}", step.action.describe()));
                }
            }
            let text = batch_feedback(&steps, &results, not_run);
            let is_error = results.iter().any(|result| result.failed);
            turns.push(feedback_turn(&reply, Feedback { text, is_error, follow_up: Vec::new() }));
        }
    }

    /// The screen stage. `tried` says what the command-line stage did, if it
    /// ran; `budget` carries the steps it used.
    fn screen_stage(&mut self, task: &str, mut budget: Budget, tried: Option<String>) -> Outcome {
        let mode = self.confirm_mode();
        // From outlines, the task needs no model that sees pictures: the
        // one for commands does it, where there is one.
        let outlined = self.outline.is_some();
        let (model, tool_mode) = match (outlined, self.commander) {
            (true, Some((commander, tool_mode))) => (commander, tool_mode),
            _ => (self.model, self.config.model.tool_mode),
        };
        let space: CoordSpace =
            if outlined { CoordSpace::ImagePixels } else { self.config.model.coordinates.into() };
        let native = tool_mode == ToolMode::Native;

        // The screen is looked at in either case: to know what to keep out
        // of it, and to tell afterwards whether an action changed it. From
        // outlines the picture stays here.
        let first = match self.shoot("step-000") {
            Ok(shot) => shot,
            Err(error) => return Outcome::Failed { error: format!("{error:#}"), steps: budget.used() },
        };
        // From outlines a position is one on the screen itself.
        let whole = |screen: Size| Size { w: screen.w, h: screen.h };
        let mut frame = Frame {
            space,
            image: if outlined { whole(first.screen) } else { first.image.size },
            screen: first.screen,
        };
        let mut system = if outlined {
            prompt::outline_prompt(tool_mode, self.config.agent.max_steps)
        } else {
            prompt::system_prompt(tool_mode, space, first.image.size, self.config.agent.max_steps)
        };
        // The names of the stored credentials and what each is for. Never
        // more than that.
        let stored = self.vault.as_ref().and_then(|vault| vault.list().ok()).unwrap_or_default();
        if let Some(told) = crate::credentials::for_model(&stored) {
            system.push_str("\n\n");
            system.push_str(&told);
        }
        // With a model that finds positions, the screen model may name
        // what it acts on in place of saying where it is.
        let pointing = !outlined && self.points_by_name();
        if pointing {
            system.push_str("\n\n");
            system.push_str(prompt::POINTING);
        } else if !outlined && self.pointer.is_some() {
            self.ui.report(&Report::Info(
                "the model that finds positions is not on this Mac and the screen model is, so it is not \
                 used: it would be sent the screenshots"
                    .into(),
            ));
        }
        let tools = match (native, outlined) {
            (false, _) => Vec::new(),
            (true, true) => vec![prompt::outline_tool_spec()],
            (true, false) if pointing => vec![prompt::pointing_tool_spec()],
            (true, false) => vec![prompt::tool_spec()],
        };
        let seen = match &self.outline {
            Some(outline) => outline.text.clone(),
            None => self.caption("The current screen:"),
        };
        let situation = self.situation(&self.model.describe());
        let opening = match tried.as_deref().map(str::trim).filter(|tried| !tried.is_empty()) {
            Some(tried) => format!("Task: {task}{situation}\n\n{tried}\n\n{seen}"),
            None => format!("Task: {task}{situation}\n\n{seen}"),
        };
        if !outlined && self.pointer.is_some() {
            self.shown = Some(first.image.clone());
        }
        let mut turns = if outlined {
            vec![Turn::User(vec![Part::Text(opening)])]
        } else {
            vec![Turn::User(vec![Part::Text(opening), Part::Image(first.image)])]
        };
        // What was done from outlines, for the stage after it if it comes
        // to that.
        let mut done_so_far: Vec<String> = Vec::new();
        let mut strikes = 0u32;
        let mut plain_text_replies = 0u32;
        let mut agent_pointer: Option<ScreenPoint> = None;
        // Where the pointer was last known to be, and whether the user's
        // own input counts yet: what they did before the agent's first
        // action, starting the task among it, is not a takeover.
        let mut last_pointer: Option<(i64, i64)> = None;
        let mut has_acted = false;
        let mut early_ends = 0u32;
        // Whether the task was sent back once because a check of it found
        // it not done.
        let mut sent_back_unconfirmed = false;
        // Whether the turn before was sent back because the screen had
        // changed. A spot that never holds still is not waited for twice.
        let mut sent_back_stale = false;
        let yielding = self.config.agent.user_input != UserInput::Ignore && !self.options.dry_run;

        loop {
            if self.desktop.stop_requested() {
                return Outcome::Stopped { reason: "stopped by the user".into(), steps: budget.used() };
            }
            if let Some(error) = self.record_lost() {
                return Outcome::Failed { error, steps: budget.used() };
            }
            if let Some(reason) = self.over_cost() {
                return Outcome::Stopped { reason, steps: budget.used() };
            }
            let number = match budget.tick() {
                Ok(number) => number,
                Err(_) => return Outcome::StepLimit { steps: budget.used() },
            };
            let steps_before = number - 1;

            let request = Request { system: &system, turns: &turns, tools: &tools };
            let request_bytes = image_bytes(&turns, self.config.model.keep_images);
            let (reply, call) = match self.ask_model(model, &request, request_bytes) {
                Ok(answer) => answer,
                Err(error) => return Outcome::Failed { error, steps: steps_before },
            };
            turns.push(Turn::Assistant(reply.clone()));

            // Find the actions: the first tool call, or a JSON object in the text.
            let arguments: Option<Value> = if native {
                reply.tool_calls.first().map(|call| call.arguments.clone())
            } else {
                extract::json_object(&reply.text)
            };
            // From outlines the model names what it acts on. Each name is
            // turned into the place on the screen it stands for.
            let arguments = match (arguments, &self.outline) {
                (Some(mut arguments), Some(outline)) => match place_names(&mut arguments, outline) {
                    Ok(()) => Some(arguments),
                    Err(error) => {
                        self.report_call(number, &call);
                        strikes += 1;
                        self.ui.report(&Report::Result { ok: false, text: "not in the outline".into() });
                        if strikes >= MAX_STRIKES {
                            // It cannot find its way in the outline: on
                            // with screenshots.
                            self.handover = Some(handover_note(
                                &done_so_far,
                                "its names for things did not match the outline",
                            ));
                            return Outcome::Done { summary: String::new(), steps: number };
                        }
                        turns.push(feedback_turn(
                            &reply,
                            Feedback { text: error, is_error: true, follow_up: Vec::new() },
                        ));
                        continue;
                    }
                },
                (arguments, _) => arguments,
            };
            // On the screen, with a model that finds positions, what the
            // model named is looked for on the screenshot it was sent.
            let arguments = match arguments {
                Some(mut arguments) if pointing => match self.place_targets(&mut arguments, &frame) {
                    Ok(()) => Some(arguments),
                    Err(error) => {
                        self.report_call(number, &call);
                        strikes += 1;
                        self.ui.report(&Report::Result { ok: false, text: "not found on the screen".into() });
                        if strikes >= MAX_STRIKES {
                            return Outcome::Failed {
                                error: format!(
                                    "what the model wanted to click was not found {MAX_STRIKES} times in a \
                                     row; last: {error}"
                                ),
                                steps: number,
                            };
                        }
                        turns.push(feedback_turn(
                            &reply,
                            Feedback { text: error, is_error: true, follow_up: Vec::new() },
                        ));
                        continue;
                    }
                },
                arguments => arguments,
            };
            let Some(arguments) = arguments else {
                self.report_call(number, &call);
                plain_text_replies += 1;
                if plain_text_replies >= 2 && !reply.text.trim().is_empty() {
                    // The model keeps answering in prose: take it as its answer.
                    return Outcome::Done { summary: reply.text.trim().to_string(), steps: number };
                }
                strikes += 1;
                if strikes >= MAX_STRIKES {
                    return Outcome::Failed {
                        error: "the model did not produce an action".into(),
                        steps: number,
                    };
                }
                let nudge = if native {
                    "No action was taken. Call the `computer` tool with your next actions, or with the \
                     single action \"done\" to finish."
                } else {
                    "No action was taken. Reply with one JSON object of the form {\"actions\": [...]}; use \
                     {\"actions\": [{\"action\": \"done\", \"summary\": \"...\"}]} to finish."
                };
                turns.push(feedback_turn(
                    &reply,
                    Feedback { text: nudge.into(), is_error: true, follow_up: Vec::new() },
                ));
                continue;
            };

            let steps = match Step::list_from_json(&arguments) {
                Ok(steps) => steps,
                Err(error) => {
                    self.report_call(number, &call);
                    strikes += 1;
                    self.ui.report(&Report::Result { ok: false, text: format!("invalid action: {error}") });
                    if strikes >= MAX_STRIKES {
                        return Outcome::Failed {
                            error: format!(
                                "the model sent {MAX_STRIKES} invalid actions in a row; last error: {error}"
                            ),
                            steps: number,
                        };
                    }
                    turns.push(feedback_turn(
                        &reply,
                        Feedback {
                            text: format!("Invalid action: {error}"),
                            is_error: true,
                            follow_up: Vec::new(),
                        },
                    ));
                    continue;
                }
            };
            strikes = 0;
            plain_text_replies = 0;

            // How much of the batch may run on the screenshot the model saw.
            let kinds: Vec<Kind> = steps.iter().map(|step| step.action.kind()).collect();
            let planned = batch::plan(&kinds);

            // One line per action as it runs, and what became of each for
            // the model. `stopped` is why the batch ended early, if it did.
            let mut results: Vec<ActionResult> = Vec::with_capacity(steps.len());
            let mut stopped: Option<&'static str> = None;
            let mut screen_may_have_changed = false;
            // Whether this call performed anything on the screen.
            let mut acted = false;

            for (index, step) in steps.iter().take(planned.run).enumerate() {
                self.ui.report(&Report::Step {
                    number,
                    max: budget.max(),
                    note: step.note.clone(),
                    // The summary is printed in full when the run ends.
                    action: match &step.action {
                        Action::Done { .. } => "done".to_string(),
                        action => action.describe(),
                    },
                });
                self.trace(&format!("{number}\t{}", step.action.describe()));
                if index == 0 {
                    self.report_call(number, &call);
                }

                match &step.action {
                    Action::Done { summary, achieved } => {
                        // A task given up on with turns to spare is sent
                        // back, twice at most: the model is to try the ways
                        // it has not tried before it may say so again.
                        let left = budget.max().saturating_sub(number);
                        if *achieved && !self.setback {
                            // Its own word, checked where nobody is
                            // watching. A task found not done goes back
                            // once, with what the check found missing.
                            match self.second_look(task, &turns, summary, outlined, model) {
                                Some(found)
                                    if found.verdict == Found::NotDone
                                        && !sent_back_unconfirmed
                                        && left >= 3 =>
                                {
                                    sent_back_unconfirmed = true;
                                    self.ui.report(&Report::Info(
                                        "back to work on what the check found missing".into(),
                                    ));
                                    results.push(ActionResult::ok(back_to_work(&found.note)));
                                    continue;
                                }
                                looked => {
                                    let summary = closing(summary, looked.as_ref());
                                    self.completion = looked;
                                    return Outcome::Done { summary, steps: number };
                                }
                            }
                        }
                        if early_ends >= MAX_EARLY_ENDS
                            || left < 3
                            || self.barred
                            || self.setback
                            || self.consulted
                        {
                            return Outcome::Done { summary: not_achieved(summary), steps: number };
                        }
                        early_ends += 1;
                        self.trace(&format!("{number}\tnot achieved, sent back: {}", summary.trim()));
                        self.ui.report(&Report::Info("not there yet: trying another way".into()));
                        results.push(ActionResult::ok(format!(
                            "Not accepted yet. You say the task is not achieved, and {left} turns are left. Before giving \
                             up, go through the ways you have not tried: another site or source, a search in \
                             other words, the page's own search, links and menus further down the page, the \
                             address typed directly, a download or an export where reading fails, another \
                             app. Take the most promising one now. Send \"done\" with \"achieved\": false \
                             again only when none is left, and say then which ways you tried."
                        )));
                    }
                    Action::Ask { question } => {
                        let front = self.desktop.frontmost();
                        let asked = Instant::now();
                        let answer = self.ui.ask(question).filter(|answer| !answer.trim().is_empty());
                        self.consulted = true;
                        self.timings.user += asked.elapsed();
                        // Asked on their phone, the user can end the task
                        // in place of answering.
                        if let Some(reason) = self.ui.stopped() {
                            return Outcome::Stopped { reason, steps: steps_before };
                        }
                        if let Some(id) = front {
                            self.desktop.activate(&id);
                        }
                        // A dialog has come and gone since the last look,
                        // and answering it was not a takeover.
                        self.settled = None;
                        last_pointer = None;
                        self.desktop.user_input_seen();
                        screen_may_have_changed = true;
                        results.push(ActionResult::ok(match answer {
                            Some(answer) => format!("The user answered: {answer}"),
                            None => "The user did not answer.".to_string(),
                        }));
                    }
                    Action::Wait { ms } => {
                        // The model waited for something to change: the
                        // wait ends when it has, or after the time asked for.
                        let (waited, changed, early) = self.wait_for_change(*ms);
                        screen_may_have_changed = true;
                        results.push(ActionResult::ok(if early {
                            format!(
                                "Waited {} ms. The action before had already changed the screen, and it has \
                                 been still since, so the wait ended early. If what you waited for is not \
                                 there yet, wait again.",
                                waited.as_millis()
                            )
                        } else if changed {
                            format!("Waited {} ms.", waited.as_millis())
                        } else {
                            format!(
                                "Waited {} ms. Nothing on the screen changed in that time.",
                                waited.as_millis()
                            )
                        }));
                    }
                    Action::Save { path } => {
                        // The text on the clipboard, written to a file
                        // here on the Mac. See `crate::savefile`.
                        if self.desktop.stop_requested() {
                            return Outcome::Stopped {
                                reason: "stopped by the user".into(),
                                steps: steps_before,
                            };
                        }
                        let target = self
                            .home
                            .clone()
                            .ok_or_else(|| "Not saved: the user's home folder is not known.".to_string())
                            .and_then(|home| crate::savefile::target(path, &home));
                        let target = match target {
                            Ok(target) => target,
                            Err(why) => {
                                self.ui.report(&Report::Result { ok: false, text: "not saved there".into() });
                                self.trace(&format!("{number}\tnot saved: {}", step.action.describe()));
                                results.push(ActionResult::failed(why));
                                stopped = Some("an earlier action in this call failed");
                                break;
                            }
                        };
                        // A yes to the folder covers new files in it and
                        // the task's own; a file that was there before is
                        // asked about each time, with what it is.
                        let own = self.saved_files.contains(&target.path);
                        let facts = Facts {
                            file_covered: self.save_folders.contains(&target.folder)
                                && (target.existing.is_none() || own),
                            ..Facts::default()
                        };
                        let mut asked_step = step.clone();
                        asked_step.caution = target.caution().filter(|_| !own);
                        let ui = &mut self.ui;
                        let mut asked = false;
                        let mut user_time = Duration::ZERO;
                        let authorization = authorize_in(mode, asked_step, facts, |step, reason| {
                            asked = true;
                            let prompted = Instant::now();
                            let answer = ui.confirm(step, reason);
                            user_time += prompted.elapsed();
                            answer
                        });
                        self.timings.user += user_time;
                        if asked {
                            self.settled = None;
                            last_pointer = None;
                            self.desktop.user_input_seen();
                            screen_may_have_changed = true;
                        }
                        if let Authorization::Declined(_) = authorization {
                            let (shown, told, short) = self.declined();
                            self.ui.report(&Report::Result { ok: false, text: shown.into() });
                            self.setback = true;
                            self.trace(&format!("{number}\t{short}"));
                            results.push(ActionResult::failed(told));
                            stopped = Some("an earlier action in this call was declined");
                            break;
                        }
                        if asked && self.desktop.stop_requested() {
                            return Outcome::Stopped {
                                reason: "stopped by the user".into(),
                                steps: steps_before,
                            };
                        }
                        if !self.save_folders.contains(&target.folder) {
                            self.save_folders.push(target.folder.clone());
                        }
                        let outcome = if self.options.dry_run {
                            Ok("Dry run: the file was not written.".to_string())
                        } else {
                            match self.desktop.clipboard_text().filter(|text| !text.is_empty()) {
                                None => Err("Not saved: the clipboard holds no text. Select what you want \
                                             and copy it first (cmd+a, cmd+c), then save."
                                    .to_string()),
                                Some(text) => crate::savefile::write(&target, &text)
                                    .map_err(|why| format!("Not saved: {why}."))
                                    .map(|()| {
                                        let print = record::fingerprint(&text);
                                        // The same text as the file before:
                                        // most likely the copy did not take.
                                        let again = match &self.last_saved {
                                            Some((before, into))
                                                if *before == print && *into != target.shown =>
                                            {
                                                format!(
                                                    " Note: this is the very text that was saved to {into} \
                                                     just before. If it should differ, the copy did not \
                                                     take: copy again and save again."
                                                )
                                            }
                                            _ => String::new(),
                                        };
                                        self.last_saved = Some((print, target.shown.clone()));
                                        if !own {
                                            self.saved_files.push(target.path.clone());
                                        }
                                        let lines = text.split(|byte| *byte == b'\n').count()
                                            - usize::from(text.ends_with(b"\n"));
                                        format!(
                                            "Saved {lines} line(s), {} bytes, to {}. The text went from the \
                                             clipboard to the file and is not shown to you.{again}",
                                            text.len(),
                                            target.shown
                                        )
                                    }),
                            }
                        };
                        // Reading the clipboard can make macOS ask the user
                        // whether this program may. Their answer to that,
                        // like their answer to the prompt, is not a
                        // takeover of the task.
                        last_pointer = None;
                        self.desktop.user_input_seen();
                        match outcome {
                            Ok(told) => {
                                self.setback = false;
                                self.ui.report(&Report::Result {
                                    ok: true,
                                    text: format!("saved to {}", target.shown),
                                });
                                self.trace(&format!("{number}\tsaved {}", target.shown));
                                results.push(ActionResult::ok(told));
                            }
                            Err(why) => {
                                self.ui.report(&Report::Result { ok: false, text: "not saved".into() });
                                self.trace(&format!("{number}\tnot saved: {why}"));
                                results.push(ActionResult::failed(why));
                                stopped = Some("an earlier action in this call failed");
                                break;
                            }
                        }
                    }
                    Action::UseScreen { reason } if outlined => {
                        // The outline does not show what the task needs.
                        self.trace(&format!("{number}\toutline given up: {}", reason.trim()));
                        self.handover = Some(handover_note(&done_so_far, reason));
                        return Outcome::Done { summary: String::new(), steps: number };
                    }
                    Action::Run { .. } | Action::UseScreen { .. } => {
                        self.ui.report(&Report::Result {
                            ok: false,
                            text: "not available on the screen".into(),
                        });
                        results.push(ActionResult::failed(
                            "Commands belong to the stage before the screen, which is over. Work with \
                             the screen.",
                        ));
                        stopped = Some("an earlier action in this call failed");
                        break;
                    }
                    _ => {
                        if self.desktop.stop_requested() {
                            return Outcome::Stopped {
                                reason: "stopped by the user".into(),
                                steps: steps_before,
                            };
                        }
                        // The stop gesture: the user parked the pointer in the
                        // top-left corner. Ignored if the agent put it there.
                        let pointer = if self.config.agent.stop_corner || yielding {
                            self.desktop.pointer()
                        } else {
                            None
                        };
                        if self.config.agent.stop_corner {
                            if let Some((x, y)) = pointer {
                                let agent_did_it = agent_pointer.is_some_and(|p| {
                                    in_stop_corner(i64::from(p.x), i64::from(p.y), STOP_MARGIN)
                                });
                                if in_stop_corner(x, y, STOP_MARGIN) && !agent_did_it {
                                    return Outcome::Stopped {
                                        reason: "the pointer was moved to the top-left corner".into(),
                                        steps: steps_before,
                                    };
                                }
                            }
                        }

                        // The user's own hands on the mouse or keyboard come
                        // first. The pointer is somewhere the agent did not
                        // leave it, or the desktop saw them use it.
                        if yielding {
                            let moved = Self::pointer_moved(&mut last_pointer, pointer);
                            let seen = self.desktop.user_input_seen();
                            if has_acted && (moved || seen) {
                                if self.config.agent.user_input == UserInput::Stop {
                                    return Outcome::Stopped {
                                        reason: "you used the mouse or keyboard yourself".into(),
                                        steps: steps_before,
                                    };
                                }
                                if let Yielded::Stop(reason) = self.yield_to_user(&mut last_pointer) {
                                    return Outcome::Stopped { reason: reason.into(), steps: steps_before };
                                }
                                // Whatever the model planned was planned for
                                // a screen the user has since changed.
                                self.settled = None;
                                screen_may_have_changed = true;
                                self.ui.report(&Report::Result {
                                    ok: false,
                                    text: "not run: you used the Mac meanwhile".into(),
                                });
                                self.trace(&format!("{number}\tyielded to the user"));
                                results.push(ActionResult::failed(
                                    "Not run: the user used the mouse or keyboard themselves meanwhile, so \
                                     the screen may no longer be what you saw. Look at the new screenshot \
                                     and decide again; do not repeat your last actions blindly. Carry on \
                                     with the task from what you see: this is no reason to ask the user \
                                     whether to go on.",
                                ));
                                stopped = Some(
                                    "the user used the Mac meanwhile; look at what you are shown next first",
                                );
                                break;
                            }
                        }

                        // The model took seconds to decide. If the spot it
                        // aims at is no longer what it saw, the click would
                        // land on something else: it gets the new screen.
                        let aimed: Vec<ScreenPoint> = match &step.action {
                            Action::Click { at, .. } => vec![frame.to_screen(*at)],
                            Action::Drag { from, to } => vec![frame.to_screen(*from), frame.to_screen(*to)],
                            _ => Vec::new(),
                        };
                        if !aimed.is_empty()
                            && self.config.agent.stale_check
                            && !self.options.dry_run
                            && !screen_may_have_changed
                            && !sent_back_stale
                            && self.changed_since_seen(&aimed, &frame)
                        {
                            sent_back_stale = true;
                            screen_may_have_changed = true;
                            self.ui.report(&Report::Result {
                                ok: false,
                                text: "not run: the screen changed there meanwhile".into(),
                            });
                            self.trace(&format!("{number}\tstale: {}", step.action.describe()));
                            results.push(ActionResult::failed(
                                "Not run: the screen changed where this was aimed while you were deciding, so \
                                 it would have landed on something else. Look at the new screenshot and send \
                                 the action again if it still applies.",
                            ));
                            stopped =
                                Some("the screen changed meanwhile; look at what you are shown next first");
                            break;
                        }
                        if !aimed.is_empty() {
                            sent_back_stale = false;
                        }

                        // Not into a password field. A password the agent
                        // could type would have had to pass through the
                        // model, and a field that asks for one may be the
                        // system asking for the user's own.
                        // A password spelt out one key press at a time is
                        // typed all the same: a plain character key counts
                        // as typing. Return, Tab, Escape, the arrows and
                        // shortcuts do not.
                        let enters_text = match &step.action {
                            Action::Type { .. } => true,
                            Action::Key { keys } => {
                                clawdive_core::keys::KeyCombo::parse(keys).is_ok_and(|combo| {
                                    let plain =
                                        !combo.modifiers.cmd && !combo.modifiers.ctrl && !combo.modifiers.alt;
                                    plain
                                        && matches!(
                                            combo.key,
                                            clawdive_core::keys::Key::Char(_)
                                                | clawdive_core::keys::Key::Named(
                                                    clawdive_core::keys::NamedKey::Space
                                                )
                                        )
                                })
                            }
                            _ => false,
                        };
                        if enters_text
                            && !self.config.privacy.type_into_password_fields
                            && self.desktop.password_field_focused() == Some(true)
                        {
                            self.ui.report(&Report::Result { ok: false, text: "a password field".into() });
                            self.trace(&format!("{number}\tpassword field: nothing typed"));
                            results.push(ActionResult::failed(
                                "Nothing was typed: the keyboard's focus is in a password field, and \
                                 ClawDive does not type into those. Ask the user to fill it in (use \
                                 \"ask\"), then continue.",
                            ));
                            stopped = Some("an earlier action in this call failed");
                            break;
                        }

                        // Nothing is done in an app the user keeps private,
                        // and the user is not asked about it either.
                        if let Some(objection) = self.private_objection(&step.action, &frame) {
                            self.barred = true;
                            self.setback = true;
                            self.ui.report(&Report::Result { ok: false, text: "a private app".into() });
                            self.trace(&format!("{number}\tprivate: {}", step.action.describe()));
                            results.push(ActionResult::failed(objection));
                            stopped = Some("an earlier action in this call failed");
                            break;
                        }

                        // The app switcher is not worked with keys.
                        if let Some(objection) = switcher_objection(&step.action) {
                            self.ui
                                .report(&Report::Result { ok: false, text: "not the app switcher".into() });
                            self.trace(&format!("{number}\tthe app switcher: {}", step.action.describe()));
                            results.push(ActionResult::failed(objection));
                            stopped = Some("an earlier action in this call failed");
                            break;
                        }

                        // A page is not loaded into a tab the user had
                        // open, the first time it is tried.
                        if let Some(objection) = self.tab_objection(&step.action) {
                            self.ui.report(&Report::Result { ok: false, text: "a tab you had open".into() });
                            self.trace(&format!("{number}\tthe user's tab: {}", step.action.describe()));
                            results.push(ActionResult::failed(objection));
                            stopped = Some("an earlier action in this call failed");
                            break;
                        }

                        // The user's lists of apps and sites. What they
                        // keep the agent out of is refused here, and the
                        // user is not asked; what they do not cover goes to
                        // the gate with the question.
                        let beyond = match self.listed(&step.action, &frame) {
                            Ok(beyond) => beyond,
                            Err(objection) => {
                                self.barred = true;
                                self.setback = true;
                                self.ui.report(&Report::Result {
                                    ok: false,
                                    text: "not done: your lists of sites and apps do not allow it".into(),
                                });
                                self.trace(&format!("{number}\tnot allowed: {}", step.action.describe()));
                                results.push(ActionResult::failed(objection));
                                stopped = Some("an earlier action in this call failed");
                                break;
                            }
                        };

                        // A stored credential: is there one of that name,
                        // does it belong here, would a password go into a
                        // password field. What fails is refused here.
                        let mut fill: Option<(Credential, FillPart)> = None;
                        if let Action::Fill { credential, part } = &step.action {
                            match self.fill_objection(credential, *part, mode) {
                                Ok(found) => fill = Some((found, *part)),
                                Err(objection) => {
                                    self.ui.report(&Report::Result {
                                        ok: false,
                                        text: "the credential was not filled in".into(),
                                    });
                                    self.trace(&format!(
                                        "{number}\tnot filled in: {}",
                                        step.action.describe()
                                    ));
                                    results.push(ActionResult::failed(objection));
                                    stopped = Some("an earlier action in this call failed");
                                    break;
                                }
                            }
                        }

                        // What the desktop says a click lands on. A button
                        // or link whose label says that it sends, pays,
                        // deletes or publishes is asked about, whatever the
                        // model said. With confirmation off nobody is asked,
                        // so nothing is looked up.
                        let mut asked_step = step.clone();
                        asked_step.off_site = beyond.site.clone();
                        asked_step.off_app = beyond.app.clone();
                        let mut facts = Facts::default();
                        if let Action::Click { at, .. } = &step.action {
                            if mode != ConfirmMode::Never && self.config.agent.label_check {
                                let looking = Instant::now();
                                let control = self.desktop.control_at(frame.to_screen(*at));
                                self.timings.action += looking.elapsed();
                                let word = control.as_ref().and_then(|control| {
                                    control.consequential_word(&self.config.agent.label_words)
                                });
                                // Whatever the click is asked about for,
                                // the prompt says what it lands on where
                                // that is known: "click at (304, 871)"
                                // alone was declined by mistake.
                                if let Some(control) = &control {
                                    asked_step.lands_on = Some(control.describe());
                                }
                                if let (Some(control), Some(word)) = (&control, word) {
                                    facts = Facts::click(true);
                                    self.trace(&format!("{number}\ton {} ({word:?})", control.describe()));
                                }
                            }
                        }

                        // A key can press a button too: Return the default
                        // button of a dialog and the button that has the
                        // focus, Space the latter. The same labels are
                        // asked about as under a click.
                        if let Some(key) = clawdive_core::policy::pressing_key(&step.action) {
                            if mode != ConfirmMode::Never && self.config.agent.label_check {
                                let looking = Instant::now();
                                let targets = self.desktop.key_targets();
                                self.timings.action += looking.elapsed();
                                let found = targets.pressed_by(key).into_iter().find_map(|control| {
                                    let word = control.consequential_word(&self.config.agent.label_words)?;
                                    Some((control.describe(), word))
                                });
                                if let Some((described, word)) = found {
                                    facts = Facts::click(true);
                                    self.trace(&format!("{number}\tpresses {described} ({word:?})"));
                                    asked_step.lands_on = Some(described);
                                }
                            }
                        }

                        // Pasted text keeps its line breaks as text,
                        // except where what is in front runs each line.
                        // With no word on what is in front, it may.
                        if matches!(step.action, Action::Type { .. })
                            && self.config.agent.typing == crate::config::Typing::Paste
                        {
                            facts.breaks_are_text = self
                                .front_app()
                                .is_some_and(|(app, id)| !crate::lists::runs_pasted_lines(&app, &id));
                        }

                        facts.unlisted_site = beyond.site.is_some();
                        facts.unlisted_app = beyond.app.is_some();
                        facts.credential_assigned = fill
                            .as_ref()
                            .is_some_and(|(credential, _)| self.assigned.contains(&credential.name));

                        // Every action of a batch passes the gate on its own.
                        let desktop = &mut *self.desktop;
                        let ui = &mut self.ui;
                        let mut front: Option<String> = None;
                        let mut asked = false;
                        let mut answered: Option<(Reason, bool)> = None;
                        let mut user_time = Duration::ZERO;
                        let authorization = authorize_in(mode, asked_step, facts, |step, reason| {
                            asked = true;
                            front = desktop.frontmost();
                            let prompted = Instant::now();
                            let answer = ui.confirm(step, reason);
                            user_time += prompted.elapsed();
                            answered = Some((reason, answer));
                            answer
                        });
                        self.timings.user += user_time;
                        if asked {
                            // Answering the prompt took the user's mouse or
                            // keyboard. That is not a takeover.
                            last_pointer = None;
                            self.desktop.user_input_seen();
                        }
                        if let Some((reason, yes)) = answered {
                            self.remember(&beyond, reason, yes);
                        }

                        match authorization {
                            Authorization::Declined(_) => {
                                // The prompt has come and gone since the
                                // last look at the screen.
                                self.settled = None;
                                let (shown, told, short) = self.declined();
                                self.ui.report(&Report::Result { ok: false, text: shown.into() });
                                self.setback = true;
                                self.trace(&format!("{number}\t{short}"));
                                results.push(ActionResult::failed(told));
                                stopped = Some("an earlier action in this call was declined");
                                break;
                            }
                            Authorization::Approved(approved) => {
                                // A prompt can stay open for minutes. A stop
                                // that arrived while it did wins over the
                                // approval: the action does not run.
                                if asked && self.desktop.stop_requested() {
                                    return Outcome::Stopped {
                                        reason: "stopped by the user".into(),
                                        steps: steps_before,
                                    };
                                }
                                let acting = Instant::now();
                                if asked {
                                    // Answering the prompt may have moved
                                    // focus. Put it back only if it did:
                                    // activating an app costs a few hundred
                                    // milliseconds.
                                    if let Some(id) = &front {
                                        if self.desktop.frontmost().as_deref() != Some(id.as_str()) {
                                            self.desktop.activate(id);
                                        }
                                    }
                                }
                                let (text, failed) = if self.options.dry_run {
                                    ("Dry run: the action was not executed.".to_string(), false)
                                } else if let Some((credential, part)) = &fill {
                                    // The password is fetched here, after
                                    // the gate, and goes to the desktop
                                    // and nowhere else.
                                    match self.fill_now(&approved, credential, *part) {
                                        Ok(()) => (
                                            format!(
                                                "Filled in the {} of {:?}. You are not shown it.",
                                                part.name(),
                                                credential.name
                                            ),
                                            false,
                                        ),
                                        Err(error) => (
                                            format!("The credential could not be filled in: {error:#}"),
                                            true,
                                        ),
                                    }
                                } else {
                                    match self.desktop.perform(&approved, &frame) {
                                        Ok(()) => ("Done.".to_string(), false),
                                        Err(error) => (format!("The action failed: {error:#}"), true),
                                    }
                                };
                                self.timings.action += acting.elapsed();
                                if !failed {
                                    self.setback = false;
                                }
                                if !self.options.dry_run {
                                    agent_pointer = match approved.action() {
                                        Action::Click { at, .. }
                                        | Action::Move { at }
                                        | Action::Scroll { at, .. } => Some(frame.to_screen(*at)),
                                        Action::Drag { to, .. } => Some(frame.to_screen(*to)),
                                        _ => agent_pointer,
                                    };
                                    // Where the agent left the pointer is
                                    // where it is expected to be found.
                                    if matches!(
                                        approved.action(),
                                        Action::Click { .. }
                                            | Action::Move { .. }
                                            | Action::Scroll { .. }
                                            | Action::Drag { .. }
                                    ) {
                                        last_pointer =
                                            agent_pointer.map(|p| (i64::from(p.x), i64::from(p.y)));
                                    }
                                    // A new tab or window is the
                                    // agent's own to load pages into.
                                    if let Action::Key { keys } = approved.action() {
                                        let plain = keys.to_lowercase().replace(' ', "");
                                        if matches!(
                                            plain.as_str(),
                                            "cmd+t" | "cmd+n" | "cmd+shift+n" | "shift+cmd+n"
                                        ) {
                                            self.own_tab = true;
                                        }
                                    }
                                    has_acted = true;
                                    acted = true;
                                }
                                self.ui.report(&Report::Result { ok: !failed, text: text.clone() });
                                if !failed {
                                    done_so_far.push(step.describe());
                                }
                                // Text and keys that another action of
                                // this call follows are settled quickly.
                                let keyboard =
                                    matches!(step.action, Action::Key { .. } | Action::Type { .. });
                                let followed = index + 1 < planned.run.min(steps.len());
                                self.settle(keyboard && followed && !failed);
                                screen_may_have_changed = true;
                                if failed {
                                    results.push(ActionResult::failed(text));
                                    stopped = Some("an earlier action in this call failed");
                                    break;
                                }
                                results.push(ActionResult::ok(text));
                            }
                        }
                    }
                }
            }

            // Everything that did not run, and why.
            let not_run = stopped.or_else(|| planned.held.map(|held| held_reason(held, false)));
            if let Some(reason) = not_run {
                for step in steps.iter().skip(results.len()) {
                    self.ui
                        .report(&Report::Skipped { action: step.action.describe(), reason: reason.into() });
                    self.trace(&format!("{number}\tnot run: {}", step.action.describe()));
                }
            }

            let text = batch_feedback(&steps, &results, not_run);
            let is_error = results.iter().any(|result| result.failed);
            let feedback = if screen_may_have_changed {
                match self.after_step(number, &mut frame, text, is_error, acted) {
                    Ok(feedback) => feedback,
                    Err(error) => return Outcome::Failed { error: format!("{error:#}"), steps: number },
                }
            } else {
                Feedback { text, is_error, follow_up: Vec::new() }
            };
            // Answering a question about what may be sent took the user's
            // hand to the mouse. That is not taking the Mac over.
            if std::mem::take(&mut self.asked_meanwhile) {
                last_pointer = None;
                self.desktop.user_input_seen();
            }
            // A task whose actions have stopped having any effect is stuck.
            // Going on would spend the rest of its steps on the same thing.
            let limit = self.config.agent.stall_steps;
            // From outlines, actions without effect mean the outline does
            // not match what is on the screen: on with screenshots.
            if outlined && self.idle_steps >= 2 {
                self.handover =
                    Some(handover_note(&done_so_far, "the last actions changed nothing on the screen"));
                return Outcome::Done { summary: String::new(), steps: number };
            }
            if limit > 0 && self.idle_steps >= limit {
                return Outcome::Failed {
                    error: format!(
                        "stuck: the last {} steps acted on the screen and nothing on it changed",
                        self.idle_steps
                    ),
                    steps: number,
                };
            }
            turns.push(feedback_turn(&reply, feedback));
        }
    }

    /// Takes the screenshot that follows a step and packages the feedback.
    /// `acted` says whether the step performed anything on the screen; if
    /// it did and the screen looks as it did before, the model is told.
    fn after_step(
        &mut self,
        number: u32,
        frame: &mut Frame,
        mut text: String,
        is_error: bool,
        acted: bool,
    ) -> Result<Feedback> {
        let shot = self.shoot(&format!("step-{number:03}"))?;
        frame.image = shot.image.size;
        frame.screen = shot.screen;
        match (&self.seen_before, &self.seen) {
            (Some(before), Some(now)) if before.same_screen(now) => {
                if acted {
                    self.idle_steps += 1;
                }
            }
            _ => self.idle_steps = 0,
        }
        // Near the limit a task has to make each turn count. On a real Mac
        // one ended a single turn short, having spent several on a wait
        // or one click each.
        let left = self.config.agent.max_steps.saturating_sub(number);
        if (1..=6).contains(&left) {
            text.push_str(&format!(
                "\n\nNote: {left} of the {} turns this task may take are left. Put every action you are \
                 sure of into one turn, and leave out waits and looks you can do without.",
                self.config.agent.max_steps
            ));
        }
        if self.idle_steps >= 2 {
            text.push_str(&format!(
                "\n\nNote: nothing visible changed on the screen after your last {} calls. If something \
                 should have changed, your actions are not having an effect: try another way, ask the \
                 user, or finish.",
                self.idle_steps
            ));
            self.trace(&format!("{number}\tno change on the screen for {} steps", self.idle_steps));
        }
        // From outlines the model is given the window anew, in words, and
        // the picture stays here.
        if self.outline.is_some() {
            frame.image = Size { w: shot.screen.w, h: shot.screen.h };
            let now = self.read_outline().unwrap_or_else(|| Outline {
                text:
                    "The window in front can no longer be read as an outline. Send \"use_screen\" to go on \
                       with screenshots."
                        .to_string(),
                targets: Vec::new(),
            });
            let follow_up = vec![Part::Text(now.text.clone())];
            self.outline = Some(now);
            return Ok(Feedback { text, is_error, follow_up });
        }
        if self.pointer.is_some() {
            self.shown = Some(shot.image.clone());
        }
        Ok(Feedback {
            text,
            is_error,
            follow_up: vec![Part::Text(self.caption("The screen now:")), Part::Image(shot.image)],
        })
    }
}

/// Why the rest of a call was not run, in words for the model.
fn held_reason(held: Held, commands: bool) -> &'static str {
    match held {
        Held::ScreenChanged => {
            "earlier actions in this call changed the screen; look at what you are shown next and send \
             it again if it is still needed"
        }
        Held::TerminalNotFirst if commands => {
            "\"done\", \"ask\" and \"use_screen\" only run in a call of their own, after you have seen \
             the result of your commands"
        }
        Held::TerminalNotFirst => {
            "\"done\" and \"ask\" only run in a call of their own, after you have seen the result of \
             your actions"
        }
        Held::AfterTerminal => "nothing runs after \"ask\" in the same call",
        Held::TooMany => "a call runs at most 8 actions",
    }
}

/// What became of one action of a batch.
struct ActionResult {
    text: String,
    failed: bool,
}

impl ActionResult {
    fn ok(text: impl Into<String>) -> ActionResult {
        ActionResult { text: text.into(), failed: false }
    }

    fn failed(text: impl Into<String>) -> ActionResult {
        ActionResult { text: text.into(), failed: true }
    }
}

/// The report sent to the model after a batch.
///
/// A single action keeps the plain one-line result. Several actions get a
/// numbered list that says for each whether it ran, so the model never has
/// to guess how far its plan got.
fn batch_feedback(steps: &[Step], results: &[ActionResult], not_run: Option<&str>) -> String {
    if steps.len() == 1 {
        if let Some(result) = results.first() {
            return result.text.clone();
        }
    }
    let mut lines = Vec::with_capacity(steps.len());
    for (index, step) in steps.iter().enumerate() {
        let outcome = match results.get(index) {
            Some(result) => result.text.clone(),
            None => format!("Not run: {}.", not_run.unwrap_or("the call ended early")),
        };
        lines.push(format!("{}. {}: {outcome}", index + 1, step.action.describe()));
    }
    lines.join("\n")
}

/// Builds the turn that answers `reply`.
///
/// Every tool call needs a result, so calls beyond the first are answered as
/// skipped. A reply without tool calls is answered with a plain user turn.
fn feedback_turn(reply: &AssistantTurn, feedback: Feedback) -> Turn {
    if reply.tool_calls.is_empty() {
        let mut parts = vec![Part::Text(if feedback.is_error {
            format!("Error: {}", feedback.text)
        } else {
            feedback.text
        })];
        parts.extend(feedback.follow_up);
        return Turn::User(parts);
    }
    let mut results = Vec::with_capacity(reply.tool_calls.len());
    for (index, call) in reply.tool_calls.iter().enumerate() {
        results.push(if index == 0 {
            ToolResult { call_id: call.id.clone(), text: feedback.text.clone(), is_error: feedback.is_error }
        } else {
            ToolResult {
                call_id: call.id.clone(),
                text: "Skipped: only the first action of a turn runs. Send one action per turn.".into(),
                is_error: true,
            }
        });
    }
    Turn::ToolResults { results, follow_up: feedback.follow_up }
}
