//! The `clawdive` command line.

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use clawdive::agent::{Agent, Outcome, RunOptions};
use clawdive::approval::{self, ApprovalUi};
use clawdive::config::{
    self, AskWhere, Config, Confirm, ConfirmUi, Coordinates, Preset, Provider, ToolMode, Typing,
};
use clawdive::desktop::{self, mock::MockDesktop, Desktop};
use clawdive::llm::{self, Part, Request, Turn};
use clawdive::ui::{Report, TerminalUi, Ui};
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

#[derive(Parser)]
#[command(
    name = "clawdive",
    version = env!("CLAWDIVE_VERSION"),
    about = "A desktop agent for macOS that works with any model."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Carry out one task.
    Run {
        /// The task, in plain language.
        #[arg(required = true)]
        task: Vec<String>,
        #[command(flatten)]
        settings: Settings,
        #[command(flatten)]
        run: RunFlags,
    },
    /// Carry out tasks one after another, read from the terminal.
    Chat {
        #[command(flatten)]
        settings: Settings,
        #[command(flatten)]
        run: RunFlags,
    },
    /// Run as the engine behind a host app, exchanging JSON Lines on
    /// standard input and output. The host captures the screen, performs
    /// actions and asks the user; the engine decides and gates.
    Engine {
        #[command(flatten)]
        settings: Settings,
        /// Ask the model and gate actions, but tell the host to perform nothing.
        #[arg(long)]
        dry_run: bool,
        /// Save every screenshot and a step log to this directory.
        #[arg(long)]
        trace_dir: Option<PathBuf>,
    },
    /// Run as a Model Context Protocol server on standard input and output,
    /// so that another agent (OpenClaw, Claude Code, any MCP client) can
    /// hand ClawDive tasks. The caller chooses the task; the model, the
    /// approval gate and where prompts go stay as configured here.
    Mcp {
        #[command(flatten)]
        settings: Settings,
        /// Decide on actions but perform none, for every task.
        #[arg(long)]
        dry_run: bool,
        /// Save every screenshot and a step log to this directory.
        #[arg(long)]
        trace_dir: Option<PathBuf>,
        /// Seconds a call waits for a task before answering "still
        /// running". Keep it below the client's time limit for a tool call.
        #[arg(long, default_value_t = clawdive::mcp::DEFAULT_WAIT_SECS)]
        wait_secs: u64,
        /// Serve over HTTP instead, for an agent that cannot launch programs
        /// on this Mac (one in a container, say). Start it yourself and
        /// leave it running. Every request must carry the token.
        #[arg(long)]
        http: bool,
        /// The address to listen on with --http, in place of `[mcp] listen`.
        #[arg(long, requires = "http")]
        listen: Option<String>,
        /// Make a new token for --http, save it and print it. An earlier
        /// token stops working. Starts no server.
        #[arg(long, conflicts_with_all = ["http", "listen"])]
        new_token: bool,
        /// Print the token for --http, making one if there is none yet.
        /// Starts no server. The Mac app uses this for its Copy button.
        #[arg(long, conflicts_with_all = ["http", "listen", "new_token"])]
        token: bool,
    },
    /// Check permissions, the screenshot pipeline and the model connection.
    Doctor {
        #[command(flatten)]
        settings: Settings,
        /// In place of the checks: wait this many seconds, then say what
        /// ClawDive can read of the app in front, of its page's address
        /// and of what is under the pointer. For finding out why a
        /// button's name or a page is not seen. Nothing is clicked.
        #[arg(long, value_name = "SECONDS", num_args = 0..=1, default_missing_value = "5")]
        look: Option<u64>,
        /// In place of the checks: say how much of the screen is blanked
        /// right now because apps you keep private have windows on it. As
        /// one line of JSON, with a sentence for a person beside it. A
        /// task started from this terminal would see the rest.
        #[arg(long, conflicts_with = "look")]
        blanked: bool,
    },
    /// Find out which coordinate system the model answers in: it is asked
    /// to click a few things on a picture of a screen, in each system.
    /// Nothing is clicked. With the wrong setting a model looks as if it
    /// could not click at all.
    Calibrate {
        #[command(flatten)]
        settings: Settings,
        /// Save the system that works to the config file.
        #[arg(long)]
        set: bool,
    },
    /// Write a config file for a preset.
    Init {
        /// Which service to configure.
        #[arg(long, value_enum)]
        preset: Preset,
        /// Where to write it. Defaults to ~/.config/clawdive/config.toml.
        #[arg(long)]
        path: Option<PathBuf>,
        /// Overwrite an existing file.
        #[arg(long)]
        force: bool,
    },
    /// Set up and test approval prompts on your phone.
    Approval {
        #[command(subcommand)]
        command: ApprovalCommand,
    },
    /// The record of what each task did: every model call, action and
    /// result, kept on this Mac so that a change to it shows.
    Record {
        #[command(subcommand)]
        command: RecordCommand,
    },
    /// Look for a newer release of ClawDive, or install it. Nothing is
    /// asked of anyone until you run this, or switch it on in the app.
    Update {
        #[command(subcommand)]
        command: UpdateCommand,
    },
    /// Saved tasks: tasks kept as a name and steps, to be carried out
    /// again. Made from a recording of you doing the task, or written by
    /// hand.
    Task {
        #[command(subcommand)]
        command: TaskCommand,
    },
    /// Sign-in details ClawDive may fill in for you: stored on this Mac,
    /// typed by ClawDive itself, and never shown to a model.
    Credential {
        #[command(subcommand)]
        command: CredentialCommand,
    },
    /// Show or change which web sites ClawDive may use: the sites it uses
    /// without asking, the sites it never uses, and what happens with the
    /// rest.
    Sites {
        #[command(subcommand)]
        command: SitesCommand,
    },
    /// Show or change which apps ClawDive may use, and for what.
    Apps {
        #[command(subcommand)]
        command: AppsCommand,
    },
    /// Turn a recording of speech into text with the model under
    /// `[models.voice]`, and print the text. The Mac app uses this for a
    /// dictated task when `[voice] engine = "model"`.
    Transcribe {
        /// The recording: wav, m4a, mp3, flac, ogg or webm.
        file: PathBuf,
        #[command(flatten)]
        settings: Settings,
    },
    /// Keep API keys in the macOS Keychain, where ClawDive finds them
    /// without a terminal having to set them.
    Key {
        #[command(subcommand)]
        command: KeyCommand,
    },
    /// Run the server for other agents (`clawdive mcp --http`) at login,
    /// without a terminal.
    Service {
        #[command(subcommand)]
        command: ServiceCommand,
    },
    /// Print the configuration after applying the file and flags.
    Config {
        #[command(flatten)]
        settings: Settings,
        /// Print the config file's settings as JSON, with whether they are
        /// usable and the presets a model can be chosen from. For programs.
        #[arg(long)]
        json: bool,
    },
    /// Change settings in the config file, keeping the rest of it as it is.
    /// Refuses a change that would leave a file ClawDive cannot use.
    Set {
        /// Settings as path=value, such as agent.confirm=always or
        /// privacy.redact=false. A value is read as JSON where it is JSON
        /// (true, 120, ["a","b"]) and as text otherwise.
        pairs: Vec<String>,
        /// Settings as one JSON object of path to value; null removes one.
        #[arg(long)]
        json: Option<String>,
        /// Replace the model's settings with this preset's.
        #[arg(long)]
        model_preset: Option<String>,
        /// Give command-line tools a model of their own, from this preset.
        #[arg(long)]
        commander_preset: Option<String>,
        /// Give finding positions on the screen a model of its own, from
        /// this preset.
        #[arg(long)]
        pointer_preset: Option<String>,
        /// Config file to change instead of ~/.config/clawdive/config.toml.
        #[arg(long, env = "CLAWDIVE_CONFIG")]
        config: Option<PathBuf>,
    },
    /// Choose which command-line tools ClawDive may use in place of the
    /// screen. Shows the tools it knows that are installed on this Mac and
    /// asks which it may use; nothing is used until you say so.
    Tools {
        #[command(flatten)]
        settings: Settings,
        /// Show what is installed and what is allowed, and change nothing.
        #[arg(long)]
        list: bool,
        /// The same as JSON, for programs.
        #[arg(long)]
        json: bool,
        /// Allow these tools without being asked, by name, separated by
        /// commas; "all" for every one that was found.
        #[arg(long, value_delimiter = ',')]
        allow: Vec<String>,
        /// With --allow: let their reading commands run without approval.
        #[arg(long, requires = "allow")]
        read_freely: bool,
        /// Stop using these tools, by name, separated by commas.
        #[arg(long, value_delimiter = ',')]
        remove: Vec<String>,
    },
}

/// What `clawdive tools` was asked to do without questions.
struct ToolChoice {
    list: bool,
    allow: Vec<String>,
    read_freely: bool,
    remove: Vec<String>,
}

#[derive(Subcommand)]
enum TaskCommand {
    /// Show the saved tasks.
    List {
        /// As JSON, for programs.
        #[arg(long)]
        json: bool,
    },
    /// Show one saved task: its steps, how it is approved, what it may use.
    Show {
        /// Its name.
        name: String,
        /// As JSON, for programs.
        #[arg(long)]
        json: bool,
    },
    /// Work out a task's steps from a recording of you doing it: a folder
    /// of screenshots, with a list of your clicks and key presses if the
    /// recorder kept one. The pictures in which you did something are sent
    /// to the model. Nothing is saved unless you say so.
    Derive {
        /// The recording's folder.
        recording: PathBuf,
        /// Keep the task under the name the model gave it, or `--name`.
        #[arg(long)]
        save: bool,
        /// The name to keep it under.
        #[arg(long)]
        name: Option<String>,
        /// Print the task as JSON, for programs.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        settings: Settings,
    },
    /// Keep a task, given as JSON or as the TOML of a task file, on
    /// standard input or in a file.
    Save {
        /// Read the task from this file instead of standard input.
        #[arg(long)]
        file: Option<PathBuf>,
        /// Replace a saved task of the same name.
        #[arg(long)]
        replace: bool,
    },
    /// Remove a saved task.
    Remove {
        /// Its name.
        name: String,
    },
    /// Carry out a saved task.
    Run {
        /// Its name.
        name: String,
        #[command(flatten)]
        settings: Settings,
        #[command(flatten)]
        run: RunFlags,
    },
    /// Have a saved task start by itself, or stop it from doing so. The
    /// Mac app starts it while the app runs; without the app, see `due`.
    Schedule {
        /// The task's name.
        name: String,
        /// A time of day, on a 24-hour clock: 08:30. Give it more than
        /// once for several times a day.
        #[arg(long)]
        at: Vec<String>,
        /// The days: "mon-fri", "weekdays", "mon,wed", "weekend". Every
        /// day if left out.
        #[arg(long)]
        days: Option<String>,
        /// How many minutes late a start may still happen, when the Mac
        /// was asleep or busy at the time. 60 unless set.
        #[arg(long)]
        late: Option<u32>,
        /// Keep the schedule but start nothing.
        #[arg(long, conflicts_with_all = ["resume", "remove"])]
        pause: bool,
        /// Start again after a pause.
        #[arg(long, conflicts_with = "remove")]
        resume: bool,
        /// Take the schedule off the task.
        #[arg(long, conflicts_with_all = ["at", "days", "late"])]
        remove: bool,
    },
    /// Show which scheduled tasks are due now and which start next. With
    /// --run, carry out the due ones, one after another: for a timer of
    /// your own on a Mac where the app does not run.
    Due {
        /// As JSON, for programs.
        #[arg(long)]
        json: bool,
        /// Take the due starts: each is handed out once, and whoever takes
        /// it is expected to run the task.
        #[arg(long)]
        claim: bool,
        /// Take the due starts and carry the tasks out.
        #[arg(long, conflicts_with = "json")]
        run: bool,
        #[command(flatten)]
        settings: Settings,
        #[command(flatten)]
        flags: RunFlags,
    },
}

#[derive(Subcommand)]
enum CredentialCommand {
    /// Show the stored credentials: their names, what each is for, and its
    /// user name. Never a password.
    List {
        /// As JSON, for programs.
        #[arg(long)]
        json: bool,
    },
    /// Store a credential. The password is asked for and not shown; it can
    /// also be piped in. It goes into the Keychain.
    Add {
        /// A name for it: lower-case letters, digits and dashes.
        name: String,
        /// The web site it is for, such as github.com. It is filled in
        /// only on pages of that site.
        #[arg(long, conflicts_with = "app")]
        site: Option<String>,
        /// The app it is for, if not a web site. It is filled in only
        /// while that app is in front.
        #[arg(long)]
        app: Option<String>,
        /// The user name that goes with the password.
        #[arg(long, default_value = "")]
        username: String,
        /// Replace a stored credential of the same name.
        #[arg(long)]
        replace: bool,
    },
    /// Remove a stored credential and its password.
    Remove {
        /// Its name.
        name: String,
    },
}

#[derive(Subcommand)]
enum SitesCommand {
    /// Show the two lists and what happens with a site that is on neither.
    List {
        /// Config file to read instead of ~/.config/clawdive/config.toml.
        #[arg(long, env = "CLAWDIVE_CONFIG")]
        config: Option<PathBuf>,
    },
    /// Let ClawDive use these sites without asking. A site stands for its
    /// subdomains too, and may go on with the start of a path:
    /// wikipedia.org, github.com/rust-lang.
    Allow {
        /// The sites.
        #[arg(required = true)]
        sites: Vec<String>,
        /// Config file to change instead of ~/.config/clawdive/config.toml.
        #[arg(long, env = "CLAWDIVE_CONFIG")]
        config: Option<PathBuf>,
    },
    /// Keep ClawDive off these sites. It is refused there and you are not asked.
    Block {
        /// The sites.
        #[arg(required = true)]
        sites: Vec<String>,
        /// Config file to change instead of ~/.config/clawdive/config.toml.
        #[arg(long, env = "CLAWDIVE_CONFIG")]
        config: Option<PathBuf>,
    },
    /// Take these sites off both lists.
    Remove {
        /// The sites.
        #[arg(required = true)]
        sites: Vec<String>,
        /// Config file to change instead of ~/.config/clawdive/config.toml.
        #[arg(long, env = "CLAWDIVE_CONFIG")]
        config: Option<PathBuf>,
    },
    /// Say where an address stands with the lists. Exits with 1 for one
    /// that ClawDive would not use.
    Check {
        /// The address, such as https://example.com/page.
        address: String,
        /// Config file to read instead of ~/.config/clawdive/config.toml.
        #[arg(long, env = "CLAWDIVE_CONFIG")]
        config: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum AppsCommand {
    /// Show the lists and what happens with an app that is on none.
    List {
        /// Config file to read instead of ~/.config/clawdive/config.toml.
        #[arg(long, env = "CLAWDIVE_CONFIG")]
        config: Option<PathBuf>,
    },
    /// Let ClawDive use these apps without asking. An app is given by its
    /// name as in the Dock, or by its bundle identifier.
    Allow {
        /// The apps.
        #[arg(required = true)]
        apps: Vec<String>,
        /// What it may do there. "full": everything. "read": look around,
        /// with typing and changing asked about.
        #[arg(long, default_value = "full")]
        right: String,
        /// Config file to change instead of ~/.config/clawdive/config.toml.
        #[arg(long, env = "CLAWDIVE_CONFIG")]
        config: Option<PathBuf>,
    },
    /// Keep ClawDive out of these apps. It is refused there and you are not asked.
    Never {
        /// The apps.
        #[arg(required = true)]
        apps: Vec<String>,
        /// Config file to change instead of ~/.config/clawdive/config.toml.
        #[arg(long, env = "CLAWDIVE_CONFIG")]
        config: Option<PathBuf>,
    },
    /// Take these apps off every list.
    Remove {
        /// The apps.
        #[arg(required = true)]
        apps: Vec<String>,
        /// Config file to change instead of ~/.config/clawdive/config.toml.
        #[arg(long, env = "CLAWDIVE_CONFIG")]
        config: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum KeyCommand {
    /// Store a key under the name the configuration uses for it, such as
    /// ANTHROPIC_API_KEY. The value is asked for and not shown; it can
    /// also be piped in.
    Set {
        /// The name, as in `api_key_env` in the config file.
        name: String,
    },
    /// Remove a stored key.
    Remove {
        /// The name it was stored under.
        name: String,
    },
    /// Show the keys the configuration names and where each is found.
    List {
        #[command(flatten)]
        settings: Settings,
        /// As JSON, for programs.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum ServiceCommand {
    /// Start the server now and at every login from now on.
    Install {
        #[command(flatten)]
        settings: Settings,
        /// The address to listen on, in place of `[mcp] listen`.
        #[arg(long)]
        listen: Option<String>,
    },
    /// Stop the server and do not start it at login any more.
    Uninstall,
    /// Stop the server and start it again, as after a change of settings
    /// or of permissions.
    Restart,
    /// Show whether the server runs, and the end of its log.
    Status,
}

#[derive(Subcommand)]
enum UpdateCommand {
    /// Ask GitHub for the latest release and say whether it is newer than
    /// this copy.
    Check {
        /// Print the finding as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Download the latest release's app, check it, and put it in place
    /// of the app at this path. The app in use is kept beside it.
    Install {
        /// The app to replace, such as /Applications/ClawDive.app.
        #[arg(long, value_name = "PATH")]
        app: PathBuf,
        /// Install it even if it is signed differently from the app in
        /// use, which means granting the app its permissions again.
        #[arg(long)]
        accept_new_signature: bool,
        /// Print the outcome as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum RecordCommand {
    /// List the recorded tasks, the most recent last.
    List {
        /// How many of the most recent tasks to show.
        #[arg(long, default_value_t = 20)]
        last: usize,
        #[command(flatten)]
        settings: Settings,
    },
    /// Show what one task did, step by step. Without an id, the last task.
    Show {
        /// The task's id, or the start of it, as `record list` shows it.
        task: Option<String>,
        /// Print the events as they are stored, one JSON object per line.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        settings: Settings,
    },
    /// Check that the record has not been changed: that every event
    /// follows on the one before it, that each finished task ends as it
    /// was sealed, and that the index ends where the Keychain says it does.
    Verify {
        #[command(flatten)]
        settings: Settings,
    },
}

#[derive(Subcommand)]
enum ApprovalCommand {
    /// Print a fresh, random topic and how to use it.
    NewTopic,
    /// Send a test prompt to your phone and wait for the answer.
    Test {
        #[command(flatten)]
        settings: Settings,
    },
    /// Send your phone a plain notice with nothing to answer, for a script
    /// that needs you at the Mac. Does nothing, and says so, where prompts
    /// are set to appear on the screen only.
    Notify {
        /// What the notice says.
        text: String,
        /// Its title.
        #[arg(long, default_value = "ClawDive")]
        title: String,
        #[command(flatten)]
        settings: Settings,
    },
    /// Check that the record of approval prompts has not been changed:
    /// that every entry follows on the one before it, and that the record
    /// ends where the Keychain says it does.
    Verify {
        /// An entry's number and hash from somewhere else, to check the
        /// record against: what a phone notification shows as
        /// "Log entry 57:9f2c41d0a3b1".
        #[arg(long, value_name = "NUMBER:HASH")]
        expect: Option<String>,
        #[command(flatten)]
        settings: Settings,
    },
    /// Show the record of approval prompts: when each was raised, how it
    /// was settled, on which channel, and how long it took.
    Log {
        /// How many of the most recent prompts to show.
        #[arg(long, default_value_t = 20)]
        last: usize,
        #[command(flatten)]
        settings: Settings,
    },
}

/// Flags that choose and adjust the configuration.
#[derive(Args, Default)]
struct Settings {
    /// Config file to read instead of ~/.config/clawdive/config.toml.
    #[arg(long, env = "CLAWDIVE_CONFIG")]
    config: Option<PathBuf>,
    /// Start from a preset's model settings instead of the file's.
    #[arg(long, value_enum)]
    preset: Option<Preset>,
    /// Wire protocol of the model server.
    #[arg(long, value_enum)]
    provider: Option<Provider>,
    /// API root of the model server.
    #[arg(long)]
    base_url: Option<String>,
    /// Model identifier.
    #[arg(long)]
    model: Option<String>,
    /// Environment variable that holds the API key.
    #[arg(long)]
    api_key_env: Option<String>,
    /// How the model is asked for actions.
    #[arg(long, value_enum)]
    tool_mode: Option<ToolMode>,
    /// Coordinate system the model answers in.
    #[arg(long, value_enum)]
    coordinates: Option<Coordinates>,
    /// Send only this many most-recent screenshots.
    #[arg(long)]
    keep_images: Option<usize>,
    /// Most steps in one run.
    #[arg(long)]
    max_steps: Option<u32>,
    /// When to ask before acting.
    #[arg(long, value_enum)]
    confirm: Option<Confirm>,
    /// Where confirmation prompts appear.
    #[arg(long, value_enum)]
    confirm_ui: Option<ConfirmUi>,
    /// How text is entered: through the clipboard, or key by key.
    #[arg(long, value_enum)]
    typing: Option<Typing>,
    /// Where approval prompts go: this Mac's screen, your phone, or both.
    #[arg(long, value_enum)]
    approval: Option<AskWhere>,
    /// Which tasks have their result checked by one more model call when
    /// the model calls them done.
    #[arg(long, value_enum)]
    completion_check: Option<clawdive::config::CompletionCheck>,
}

/// Flags for a single run.
#[derive(Args, Default)]
struct RunFlags {
    /// Ask the model and show its actions, but do not execute them.
    #[arg(long)]
    dry_run: bool,
    /// Seconds to wait before starting, to switch to another app.
    #[arg(long, default_value_t = 0)]
    delay: u64,
    /// Save every screenshot and a step log to this directory.
    #[arg(long)]
    trace_dir: Option<PathBuf>,
    /// Show the model's text and step results.
    #[arg(short, long)]
    verbose: bool,
}

impl Settings {
    /// Builds the configuration: defaults, then the file, then flags.
    fn resolve(&self) -> Result<Config> {
        let mut config = match &self.config {
            Some(path) => Config::load(path)?,
            None => match config::default_path() {
                Some(path) if path.exists() => Config::load(&path)?,
                _ => Config::default(),
            },
        };
        if let Some(preset) = self.preset {
            config.model = preset.model_config();
        }
        let m = &mut config.model;
        if let Some(provider) = self.provider {
            m.provider = provider;
        }
        if let Some(base_url) = &self.base_url {
            m.base_url = base_url.clone();
        }
        if let Some(model) = &self.model {
            m.model = model.clone();
        }
        if let Some(variable) = &self.api_key_env {
            m.api_key_env = variable.clone();
        }
        if let Some(tool_mode) = self.tool_mode {
            m.tool_mode = tool_mode;
        }
        if let Some(coordinates) = self.coordinates {
            m.coordinates = coordinates;
        }
        if let Some(keep) = self.keep_images {
            m.keep_images = Some(keep);
        }
        if let Some(max_steps) = self.max_steps {
            config.agent.max_steps = max_steps;
        }
        if let Some(confirm) = self.confirm {
            config.agent.confirm = confirm;
        }
        if let Some(confirm_ui) = self.confirm_ui {
            config.agent.confirm_ui = confirm_ui;
        }
        if let Some(typing) = self.typing {
            config.agent.typing = typing;
        }
        if let Some(ask) = self.approval {
            config.approval.ask = ask;
        }
        if let Some(check) = self.completion_check {
            config.agent.completion_check = check;
        }
        Ok(config)
    }
}

fn use_mock_desktop() -> bool {
    std::env::var("CLAWDIVE_MOCK_DESKTOP").is_ok_and(|value| value == "1")
}

/// The stand-in desktop. CLAWDIVE_MOCK_SCREEN names a picture to show as
/// its screen, for trying a model on a realistic one without a Mac.
fn mock_desktop() -> Result<Box<dyn Desktop>> {
    let mut desktop = match std::env::var_os("CLAWDIVE_MOCK_SCREEN") {
        Some(file) => MockDesktop::showing(std::path::Path::new(&file), 1)?,
        None => MockDesktop::new(),
    };
    // A window for the stand-in desktop to describe, as a host would: for
    // trying a model on the outline of a window.
    if let Some(file) = std::env::var_os("CLAWDIVE_MOCK_TREE") {
        let file = std::path::Path::new(&file);
        let text = std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
        let value: serde_json::Value =
            serde_json::from_str(&text).with_context(|| format!("{} is not JSON", file.display()))?;
        desktop.tree = Some(
            clawdive::desktop::WindowTree::from_wire(&value)
                .with_context(|| format!("{} describes no window", file.display()))?,
        );
    }
    Ok(Box::new(desktop))
}

fn open_desktop(typing: Typing) -> Result<Box<dyn Desktop>> {
    if use_mock_desktop() {
        return mock_desktop();
    }
    desktop::native(typing)
}

/// The desktop for a task. It holds the screen until the task is over, so
/// that a task started meanwhile from somewhere else is turned away.
fn open_task_desktop(typing: Typing, holder: &str, frame: bool) -> Result<Box<dyn Desktop>> {
    if use_mock_desktop() {
        return mock_desktop();
    }
    desktop::native_for_task(typing, holder, frame)
}

/// Checks the macOS permissions a run needs and explains how to grant them.
#[cfg(target_os = "macos")]
fn check_permissions(needs_input: bool) -> Result<()> {
    use clawdive::desktop::macos;
    if use_mock_desktop() {
        return Ok(());
    }
    if !macos::screen_recording_granted() {
        macos::request_screen_recording();
        bail!(
            "Screen Recording is not granted. Enable it for the app that runs clawdive (your \
             terminal) in System Settings > Privacy & Security > Screen Recording, then restart \
             that app"
        );
    }
    if needs_input && !macos::accessibility_granted() {
        bail!(
            "Accessibility is not granted, so mouse and keyboard events would be ignored. Enable it \
             for the app that runs clawdive (your terminal) in System Settings > Privacy & Security > \
             Accessibility. Use --dry-run to try clawdive without it"
        );
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn check_permissions(_needs_input: bool) -> Result<()> {
    Ok(())
}

fn exit_code(outcome: &Outcome) -> ExitCode {
    match outcome {
        Outcome::Done { .. } => ExitCode::SUCCESS,
        Outcome::Failed { .. } => ExitCode::from(1),
        Outcome::StepLimit { .. } => ExitCode::from(2),
        Outcome::Stopped { .. } => ExitCode::from(130),
    }
}

fn print_outcome(outcome: &Outcome) {
    match outcome {
        Outcome::Done { summary, steps } => {
            eprintln!("finished in {steps} step(s)");
            if !summary.is_empty() {
                println!("{summary}");
            }
        }
        Outcome::StepLimit { steps } => {
            eprintln!("stopped: reached the limit of {steps} steps (raise it with --max-steps)");
        }
        Outcome::Stopped { reason, steps } => eprintln!("stopped after {steps} step(s): {reason}"),
        Outcome::Failed { error, steps } => eprintln!("failed after {steps} step(s): {error}"),
    }
}

fn run_task(config: &Config, flags: &RunFlags, task: &str, countdown: bool) -> Result<Outcome> {
    let model = llm::build(&config.model)?;
    let mut desktop =
        open_task_desktop(config.agent.typing, "a task from the command line", config.app.screen_frame)?;
    let mut ui = TerminalUi { verbose: flags.verbose, dialogs: config.agent.confirm_ui == ConfirmUi::Dialog };

    ui.report(&Report::Info(llm::jobs_line(&model.describe(), &config.models)));
    if flags.dry_run {
        ui.report(&Report::Info("dry run: actions are shown but not executed".into()));
    }
    if config.agent.confirm == Confirm::Never {
        ui.report(&Report::Info("confirmation is off: every action runs without asking".into()));
    }
    if config.agent.stop_corner && !use_mock_desktop() {
        ui.report(&Report::Info(
            "to stop: move the pointer into the top-left corner, or press Ctrl-C here".into(),
        ));
    }
    // Tools the user has not been asked about yet. A hint, not a question:
    // a task should not wait on it.
    if config.tools.is_empty() && std::io::stdin().is_terminal() && !use_mock_desktop() {
        let names: Vec<&str> = clawdive::catalogue::found().iter().map(|tool| tool.known.name).collect();
        if !names.is_empty() {
            ui.report(&Report::Info(format!(
                "installed here: {}. Run `clawdive tools` to let ClawDive use them in place of the screen, \
                 which is much faster",
                names.join(", ")
            )));
        }
    }
    if countdown {
        for remaining in (1..=flags.delay).rev() {
            eprint!("\rstarting in {remaining}s ");
            let _ = std::io::stderr().flush();
            std::thread::sleep(Duration::from_secs(1));
        }
        if flags.delay > 0 {
            eprintln!("\rstarting now      ");
        }
    }

    // Every approval prompt goes through the approval interface, which
    // delivers it to the screen, the user's phone or both, and records it.
    if config.approval.ask != AskWhere::Screen {
        ui.report(&Report::Info(format!(
            "approval prompts go to your phone through {}",
            config.approval.ntfy.server
        )));
    }
    let mut approvals =
        ApprovalUi::new(&mut ui, &config.approval, task)?.with_origin(approval::Origin::Terminal);
    let ui: &mut dyn Ui = &mut approvals;

    let options = RunOptions { dry_run: flags.dry_run, trace_dir: flags.trace_dir.clone(), unwatched: false };
    let mut commands = clawdive::commands::Setup::from_config(config)?;
    for notice in commands.notices() {
        ui.report(&Report::Info(notice));
    }
    let commander = commands.commander.as_deref().unwrap_or(model.as_ref());
    {
        use clawdive::commands::CommandRunner;
        let names: Vec<&str> = commands.tools.tools().iter().map(|tool| tool.name.as_str()).collect();
        if !names.is_empty() {
            ui.report(&Report::Info(format!(
                "command-line tools: {} (decided by {})",
                names.join(", "),
                commander.describe()
            )));
        }
    }
    let mut agent = Agent::new(model.as_ref(), desktop.as_mut(), ui, config, options)
        .with_commands(commander, commands.mode, &mut commands.tools)
        .with_record(clawdive::record::TaskRecord::from_config(&config.record, "terminal"));
    let outcome = agent.run_words(task);
    let recorded = agent.record_trace();
    let (totals, timings) = (agent.totals, agent.timings);
    approval::notify_finished(&config.approval, &outcome);

    print_outcome(&outcome);
    // What the run cost and where the time went.
    for line in totals.summary() {
        eprintln!("{line}");
    }
    if totals.calls > 0 {
        eprintln!("{}", timings.summary(totals.calls));
    }
    if let Some(trace) = recorded {
        eprintln!("record: {} (clawdive record show {})", trace, &trace[..trace.len().min(8)]);
    }
    Ok(outcome)
}

fn command_run(settings: &Settings, flags: &RunFlags, task: &[String]) -> Result<ExitCode> {
    let config = settings.resolve()?;
    config.validate()?;
    check_permissions(!flags.dry_run)?;
    let outcome = run_task(&config, flags, &task.join(" "), true)?;
    Ok(exit_code(&outcome))
}

fn command_chat(settings: &Settings, flags: &RunFlags) -> Result<ExitCode> {
    let config = settings.resolve()?;
    config.validate()?;
    check_permissions(!flags.dry_run)?;
    let interactive = std::io::stdin().is_terminal();
    if interactive {
        eprintln!("Type a task and press Return. An empty line or \"exit\" quits.");
    }
    let stdin = std::io::stdin();
    loop {
        if interactive {
            eprint!("task> ");
            let _ = std::io::stderr().flush();
        }
        let mut line = String::new();
        if stdin.lock().read_line(&mut line).context("reading the task")? == 0 {
            break;
        }
        let task = line.trim();
        if task.is_empty() || matches!(task, "exit" | "quit") {
            break;
        }
        run_task(&config, flags, task, true)?;
    }
    Ok(ExitCode::SUCCESS)
}

/// Serves a host app until it closes the connection. Problems found before
/// the first message are reported to the host as a `fatal` line, since the
/// host cannot see standard error.
fn command_engine(settings: &Settings, dry_run: bool, trace_dir: Option<PathBuf>) -> Result<ExitCode> {
    let setup = settings.resolve().and_then(|config| {
        config.validate()?;
        let model = llm::build(&config.model)?;
        Ok((config, model))
    });
    let (config, model) = match setup {
        Ok(setup) => setup,
        Err(error) => {
            println!("{}", serde_json::json!({"type": "fatal", "error": format!("{error:#}")}));
            return Ok(ExitCode::from(1));
        }
    };
    let options = RunOptions { dry_run, trace_dir, unwatched: false };
    let input = Box::new(std::io::BufReader::new(std::io::stdin()));
    let output = Box::new(std::io::stdout());
    // The host's screen is the user's, shared with tasks started elsewhere.
    let lock = if use_mock_desktop() { None } else { clawdive::desktop::lock::default_path() };
    // Before each task the file is read again, so that a change to the
    // lists made elsewhere holds from the next task on.
    let reload = || settings.resolve().ok().filter(|config| config.validate().is_ok());
    clawdive::engine::serve(&config, &reload, model.as_ref(), options, lock, input, output)?;
    Ok(ExitCode::SUCCESS)
}

/// How `clawdive mcp` was asked to serve.
struct McpTransport {
    http: bool,
    listen: Option<String>,
    new_token: bool,
    token: bool,
}

fn command_mcp(
    settings: &Settings,
    dry_run: bool,
    trace_dir: Option<PathBuf>,
    wait_secs: u64,
    transport: &McpTransport,
) -> Result<ExitCode> {
    if transport.token {
        // The one that is in use, so that a caller already set up keeps
        // working. A new one only where there is none.
        let token = match clawdive::mcp::read_token() {
            Ok(token) => token,
            Err(_) => clawdive::mcp::new_token()?.0,
        };
        println!("{token}");
        return Ok(ExitCode::SUCCESS);
    }
    if transport.new_token {
        let (token, path) = clawdive::mcp::new_token()?;
        println!("{token}");
        eprintln!("Saved to {} for `clawdive mcp --http` to read.", path.display());
        eprintln!("Treat it as a password: whoever has it can start tasks on this Mac.");
        eprintln!("A client sends it with every request, as the header");
        eprintln!("   Authorization: Bearer <token>");
        return Ok(ExitCode::SUCCESS);
    }
    let config = settings.resolve()?;
    config.validate()?;
    // Here the tasks come from another program, which may itself be acting
    // on text it read somewhere. The approval gate is what stands between
    // that and a sent message or a deleted file, so it stays on.
    if config.agent.confirm == Confirm::Never {
        bail!(
            "`clawdive mcp` does not run with confirm = \"never\": its tasks come from another program, and \
             consequential actions must stay subject to approval. Use confirm = \"risky\" or \"always\""
        );
    }
    // A bad key or address should show when the server starts, not on the
    // first task.
    let model = llm::build(&config.model)?;
    if transport.http {
        eprintln!("clawdive mcp: {}", model.describe());
    } else {
        eprintln!("clawdive mcp: {}; serving on standard input and output", model.describe());
    }
    drop(model);

    if config.mcp.agent_may_approve {
        eprintln!(
            "clawdive mcp: warning: [mcp] agent_may_approve is on. The agent that starts tasks can also \
             answer their approval prompts, and ClawDive cannot tell whether it asked you first."
        );
    }
    let typing = config.agent.typing;
    let frame = config.app.screen_frame;
    if frame && !use_mock_desktop() && !desktop::frame::ScreenFrame::for_this_engine(true).available() {
        eprintln!(
            "clawdive mcp: no frame is drawn around the screen while a task works: that takes the engine inside ClawDive.app, which this one is not."
        );
    }
    let needs_input = !dry_run;
    let open: clawdive::mcp::OpenDesktop = std::sync::Arc::new(move || {
        // Checked per task, so that a missing permission comes back to the
        // caller as that task's error, with the way to grant it.
        check_permissions(needs_input)?;
        open_task_desktop(typing, "a task from another agent", frame)
    });
    let options =
        clawdive::mcp::Options { run: RunOptions { dry_run, trace_dir, unwatched: true }, wait_secs };
    if transport.http {
        report_permissions();
        let http = clawdive::mcp::HttpOptions {
            listen: transport.listen.clone().unwrap_or_else(|| config.mcp.listen.clone()),
            token: clawdive::mcp::read_token()?,
            allow_lan: config.mcp.allow_lan,
            abandon_after: (config.mcp.abandon_after_secs > 0)
                .then(|| Duration::from_secs(config.mcp.abandon_after_secs)),
        };
        clawdive::mcp::serve_http(&config, options, open, &http)?;
        return Ok(ExitCode::SUCCESS);
    }
    let input = Box::new(std::io::BufReader::new(std::io::stdin()));
    let output = Box::new(std::io::stdout());
    clawdive::mcp::serve(&config, options, open, input, output)?;
    Ok(ExitCode::SUCCESS)
}

/// Reads a key's value: typed without being shown, or piped in.
fn read_secret(name: &str) -> Result<String> {
    let mut value = String::new();
    if std::io::stdin().is_terminal() {
        eprint!("Value for {name} (not shown as you type or paste): ");
        std::io::stderr().flush().ok();
        // The terminal stops showing what is typed until the line is in.
        let echo = |setting: &str| {
            let _ = std::process::Command::new("/bin/stty").arg(setting).status();
        };
        echo("-echo");
        let read = std::io::stdin().lock().read_line(&mut value);
        echo("echo");
        eprintln!();
        read.context("reading the value")?;
    } else {
        std::io::stdin().lock().read_line(&mut value).context("reading the value")?;
    }
    Ok(value.trim().to_string())
}

/// The names of the keys a configuration uses, each once.
fn key_names(config: &Config) -> Vec<String> {
    let mut names = vec![config.model.api_key_env.clone()];
    if let Some(commander) = &config.models.commander {
        names.push(commander.api_key_env.clone());
    }
    names.retain(|name| !name.is_empty());
    names.dedup();
    names
}

fn command_key(command: &KeyCommand) -> Result<ExitCode> {
    use clawdive::secrets::{self, Keychain};
    let keychain = || -> Result<Keychain> {
        let keychain = Keychain::login();
        if !cfg!(target_os = "macos") || !keychain.exists() {
            bail!(
                "the Keychain is a macOS feature. Here, set the variable in the environment, or put a line \
                 NAME=value into {}",
                secrets::env_file()
                    .map_or_else(|| "the env file".to_string(), |file| file.display().to_string())
            );
        }
        Ok(keychain)
    };
    match command {
        KeyCommand::Set { name } => {
            let keychain = keychain()?;
            if !secrets::is_name(name) {
                bail!("{name:?} is not a name a key can have: use capital letters, digits and underscores");
            }
            let value = read_secret(name)?;
            if value.is_empty() {
                bail!("no value was given, so nothing was stored");
            }
            keychain.set(name, &value)?;
            eprintln!("Stored {name} in the Keychain. ClawDive reads it from there when {name} is not set.");
            Ok(ExitCode::SUCCESS)
        }
        KeyCommand::Remove { name } => {
            if keychain()?.remove(name)? {
                eprintln!("Removed {name} from the Keychain.");
                Ok(ExitCode::SUCCESS)
            } else {
                eprintln!("There is no {name} in the Keychain.");
                Ok(ExitCode::from(1))
            }
        }
        KeyCommand::List { settings, json } => {
            let config = settings.resolve()?;
            let found: Vec<(String, Option<secrets::Source>)> = key_names(&config)
                .into_iter()
                .map(|name| {
                    let source = secrets::find(&name).map(|(_, source)| source);
                    (name, source)
                })
                .collect();
            if *json {
                let keys: Vec<serde_json::Value> = found
                    .iter()
                    .map(|(name, source)| {
                        let source = source.map(|source| match source {
                            secrets::Source::Environment => "environment",
                            secrets::Source::Keychain => "keychain",
                            secrets::Source::File => "file",
                        });
                        serde_json::json!({"name": name, "source": source})
                    })
                    .collect();
                let has_keychain = cfg!(target_os = "macos") && Keychain::login().exists();
                println!("{}", serde_json::json!({"keys": keys, "keychain": has_keychain}));
                return Ok(ExitCode::SUCCESS);
            }
            if found.is_empty() {
                println!("The configuration names no key (a local model needs none).");
            }
            for (name, source) in &found {
                match source {
                    Some(source) => println!("{name}: {}", source.describe()),
                    None => println!("{name}: not found"),
                }
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn command_service(_command: &ServiceCommand) -> Result<ExitCode> {
    bail!("`clawdive service` sets up a macOS launch agent and works on macOS only")
}

#[cfg(target_os = "macos")]
fn command_service(command: &ServiceCommand) -> Result<ExitCode> {
    use clawdive::service::{self, Launchd, Plan};
    let home = service::home()?;
    let (plist, log) = (service::plist_path(&home), service::log_path(&home));
    let launchd = Launchd::for_this_user()?;
    let show = |launchd: &Launchd| -> Result<bool> {
        let state = launchd.state()?;
        match &state {
            None => println!("The service is not installed."),
            Some(state) if state.running => {
                println!(
                    "The server is running (process {}).",
                    state.pid.map_or("?".into(), |pid| pid.to_string())
                );
            }
            Some(state) => match state.last_exit {
                Some(code) => println!(
                    "The server is not running: it ended with status {code} and is started again every 30 \
                     seconds. The log below says why."
                ),
                None => println!("The server is not running yet."),
            },
        }
        let lines = service::log_tail(&log, 12);
        if !lines.is_empty() {
            println!("\nThe end of {}:", log.display());
            for line in lines {
                println!("  {line}");
            }
        }
        Ok(state.is_some_and(|state| state.running))
    };
    match command {
        ServiceCommand::Install { settings, listen } => {
            let config = settings.resolve()?;
            config.validate()?;
            if config.agent.confirm == Confirm::Never {
                bail!("the server does not run with confirm = \"never\"; use \"risky\" or \"always\"");
            }
            // The service has no terminal's variables: what it needs has to
            // be where it can find it by itself.
            let token_file = clawdive::mcp::token_path()
                .filter(|path| std::fs::read_to_string(path).is_ok_and(|text| !text.trim().is_empty()));
            if token_file.is_none() {
                bail!("there is no token for callers yet. Make one first: clawdive mcp --new-token");
            }
            let program = std::env::current_exe()
                .and_then(|program| program.canonicalize())
                .context("finding this program's own file")?;
            if service::is_build_output(&program) {
                bail!(
                    "this copy of clawdive is a build inside a source tree ({}), which the next build \
                     replaces. Install it first (cargo install --path crates/clawdive) and run that copy",
                    program.display()
                );
            }
            for name in key_names(&config) {
                match clawdive::secrets::find(&name) {
                    Some((_, clawdive::secrets::Source::Environment)) => eprintln!(
                        "warning: {name} is set in this terminal only, and the service will not see it. \
                         Store it where the service finds it: clawdive key set {name}"
                    ),
                    Some(_) => {}
                    None if config.model.provider == Provider::Anthropic => {}
                    None => eprintln!(
                        "warning: {name} was not found, so the server will not start. Store it: clawdive key \
                         set {name}"
                    ),
                }
            }
            let plan = Plan {
                program,
                config: settings.config.clone().map(|path| path.canonicalize().unwrap_or(path)),
                listen: listen.clone(),
                path: std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin:/usr/sbin:/sbin".into()),
                log: log.clone(),
            };
            for file in [&plist, &log] {
                if let Some(directory) = file.parent() {
                    std::fs::create_dir_all(directory)
                        .with_context(|| format!("creating {}", directory.display()))?;
                }
            }
            if launchd.state()?.is_some() {
                launchd.unload()?;
            }
            std::fs::write(&plist, plan.plist()).with_context(|| format!("writing {}", plist.display()))?;
            launchd.load(&plist)?;
            println!("Installed. The server starts now and at every login: {}", plan.arguments().join(" "));
            println!();
            println!("macOS grants Screen Recording and Accessibility to the program that asks, and that is");
            println!("now clawdive itself, not your terminal. The server asks for both when it starts. In");
            println!("System Settings > Privacy & Security, turn clawdive on under Screen Recording and");
            println!("under Accessibility, then run: clawdive service restart");
            println!("After an update of clawdive macOS may want both granted again.");
            println!();
            std::thread::sleep(Duration::from_secs(2));
            show(&launchd)?;
            Ok(ExitCode::SUCCESS)
        }
        ServiceCommand::Uninstall => {
            let known = launchd.state()?.is_some();
            if known {
                launchd.unload()?;
            }
            let had_file = plist.exists();
            if had_file {
                std::fs::remove_file(&plist).with_context(|| format!("removing {}", plist.display()))?;
            }
            if known || had_file {
                println!(
                    "Stopped. The server no longer starts at login. Its log stays at {}.",
                    log.display()
                );
            } else {
                println!("The service was not installed.");
            }
            Ok(ExitCode::SUCCESS)
        }
        ServiceCommand::Restart => {
            if launchd.state()?.is_none() {
                bail!("the service is not installed. Install it with: clawdive service install");
            }
            launchd.restart()?;
            std::thread::sleep(Duration::from_secs(2));
            show(&launchd)?;
            Ok(ExitCode::SUCCESS)
        }
        ServiceCommand::Status => Ok(if show(&launchd)? { ExitCode::SUCCESS } else { ExitCode::from(1) }),
    }
}

/// Says in the server's log which permissions it has, and asks macOS for
/// the ones it lacks, which puts this program on the lists in System
/// Settings. A server started at login has no terminal to borrow them from.
#[cfg(target_os = "macos")]
fn report_permissions() {
    use clawdive::desktop::macos;
    if use_mock_desktop() {
        return;
    }
    let screen = macos::screen_recording_granted();
    let input = macos::accessibility_granted();
    let word = |granted: bool| if granted { "granted" } else { "NOT granted" };
    eprintln!("clawdive mcp: Screen Recording {}, Accessibility {}", word(screen), word(input));
    if !screen {
        macos::request_screen_recording();
    }
    if !input {
        macos::request_accessibility();
    }
    if !screen || !input {
        eprintln!(
            "clawdive mcp: tasks will fail until both are granted to the program that runs this server, in \
             System Settings > Privacy & Security. Restart the server afterwards."
        );
    }
}

#[cfg(not(target_os = "macos"))]
fn report_permissions() {}

fn command_transcribe(file: &std::path::Path, settings: &Settings) -> Result<ExitCode> {
    let config = settings.resolve()?;
    config.validate()?;
    let audio = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let name = file.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    println!("{}", clawdive::voice::transcribe(&config, &audio, name)?);
    Ok(ExitCode::SUCCESS)
}

fn command_update(command: &UpdateCommand) -> Result<ExitCode> {
    use clawdive::update;
    let current = env!("CLAWDIVE_VERSION");
    let client = update::client()?;
    match command {
        UpdateCommand::Check { json } => {
            let found = match update::check(&client, current) {
                Ok(found) => found,
                Err(error) if *json => {
                    println!("{}", serde_json::json!({"current": current, "error": format!("{error:#}")}));
                    return Ok(ExitCode::from(1));
                }
                Err(error) => return Err(error),
            };
            if *json {
                println!("{}", found.described());
            } else if found.newer {
                println!("ClawDive {} is available; this is {}.", found.release.version, found.current);
                println!("{}", found.release.page);
                if let Some(why) = found.not_installable() {
                    println!("It cannot be installed from here: {why}.");
                }
            } else {
                println!(
                    "This is ClawDive {}. The latest release is {}: there is nothing newer.",
                    found.current, found.release.version
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        UpdateCommand::Install { app, accept_new_signature, json } => {
            let outcome = update::check(&client, current)
                .map_err(update::NotInstalled::Failed)
                .and_then(|found| update::install(&client, &found, app, *accept_new_signature));
            match outcome {
                Ok(installed) => {
                    if *json {
                        println!(
                            "{}",
                            serde_json::json!({
                                "installed": installed.version,
                                "previous": installed.previous.display().to_string(),
                                "keeps_permissions": installed.keeps_permissions,
                            })
                        );
                    } else {
                        println!("ClawDive {} is in place at {}.", installed.version, app.display());
                        println!("The app that was there is kept as {}.", installed.previous.display());
                        if !installed.keeps_permissions {
                            println!(
                                "It is signed differently from the one before: grant Screen Recording and \
                                 Accessibility again when it asks."
                            );
                        }
                    }
                    Ok(ExitCode::SUCCESS)
                }
                Err(error) => {
                    let differently = matches!(error, update::NotInstalled::SignedDifferently { .. });
                    if *json {
                        println!(
                            "{}",
                            serde_json::json!({"error": error.to_string(), "signed_differently": differently})
                        );
                    } else {
                        eprintln!("error: {error}");
                        if differently {
                            eprintln!("To install it anyway, add --accept-new-signature.");
                        }
                    }
                    Ok(ExitCode::from(1))
                }
            }
        }
    }
}

fn command_record(command: &RecordCommand) -> Result<ExitCode> {
    use clawdive::record;
    let folder = |settings: &Settings| -> Result<Option<std::path::PathBuf>> {
        let config = settings.resolve()?;
        let dir = record::record_dir(&config.record);
        if dir.is_none() {
            eprintln!("no record of tasks is kept: it is turned off under [record]");
        }
        Ok(dir)
    };
    match command {
        RecordCommand::List { last, settings } => {
            let Some(dir) = folder(settings)? else { return Ok(ExitCode::from(1)) };
            let tasks = record::tasks(&dir)?;
            eprintln!("{} ({} tasks recorded)", dir.display(), tasks.len());
            for task in tasks.iter().skip(tasks.len().saturating_sub(*last)) {
                println!(
                    "{}  {:<12}  {:<8}  {}  {}",
                    task.at.get(..19).unwrap_or(&task.at),
                    task.outcome.as_deref().unwrap_or("open"),
                    task.origin,
                    task.trace.get(..8).unwrap_or(&task.trace),
                    record::cut(&record::task_words(&dir, task), 70)
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        RecordCommand::Show { task, json, settings } => {
            let Some(dir) = folder(settings)? else { return Ok(ExitCode::from(1)) };
            let (listed, events) = record::events(&dir, task.as_deref())?;
            eprintln!("{}", dir.join(&listed.file).display());
            for event in &events {
                if *json {
                    println!("{event}");
                } else {
                    println!("{}", record::line(event));
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        RecordCommand::Verify { settings } => {
            let Some(dir) = folder(settings)? else { return Ok(ExitCode::from(1)) };
            let keychain = clawdive::secrets::keychain_in_use().then(clawdive::secrets::Keychain::login);
            let anchor = keychain.as_ref().and_then(record::anchor_in);
            let checked = record::check(&dir, anchor.as_ref())?;
            eprintln!("{}", dir.display());
            println!("{} tasks, {} events", checked.tasks, checked.events);
            for remark in &checked.remarks {
                println!("note: {remark}");
            }
            if !checked.open.is_empty() {
                let ids: Vec<&str> =
                    checked.open.iter().map(|trace| trace.get(..8).unwrap_or(trace)).collect();
                println!(
                    "note: {} task(s) were never sealed, because they were cut short or are running now: {}. \
                     Nothing vouches for the end of their record",
                    ids.len(),
                    ids.join(", ")
                );
            }
            for problem in &checked.problems {
                println!("CHANGED: {problem}");
            }
            if checked.intact() {
                println!("the record is as it was written");
                Ok(ExitCode::SUCCESS)
            } else {
                println!("the record has been changed since it was written");
                Ok(ExitCode::from(1))
            }
        }
    }
}

fn command_approval(command: &ApprovalCommand) -> Result<ExitCode> {
    match command {
        ApprovalCommand::NewTopic => {
            let topic = approval::new_topic()?;
            println!("{topic}");
            eprintln!();
            eprintln!("1. Install the ntfy app on your phone and subscribe to this topic.");
            eprintln!("2. Add this to your config file:");
            eprintln!();
            eprintln!("   [approval]");
            eprintln!("   ask = \"remote\"    # or \"both\"");
            eprintln!();
            eprintln!("   [approval.ntfy]");
            eprintln!("   topic = \"{topic}\"");
            eprintln!();
            eprintln!("3. Run `clawdive approval test`.");
            eprintln!();
            eprintln!("Anyone who knows the topic can approve actions on this Mac. Treat it as a password.");
            Ok(ExitCode::SUCCESS)
        }
        ApprovalCommand::Verify { expect, settings } => {
            let config = settings.resolve()?;
            let Some(path) = approval::audit_log_path(&config.approval) else {
                eprintln!("the approval log is turned off");
                return Ok(ExitCode::from(1));
            };
            let expected = match expect {
                Some(text) => Some(clawdive::auditchain::Head::parse(text).with_context(|| {
                    format!("{text:?} is not an entry's number and hash, such as 57:9f2c41d0a3b1")
                })?),
                None => None,
            };
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
            };
            let anchor = approval::AuditLog::anchored(Some(path.clone())).anchor();
            let (lines, sound) = approval::verify_log(&text, anchor.as_ref(), expected.as_ref());
            eprintln!("{}", path.display());
            for line in lines {
                println!("{line}");
            }
            Ok(if sound { ExitCode::SUCCESS } else { ExitCode::from(1) })
        }
        ApprovalCommand::Log { last, settings } => {
            let config = settings.resolve()?;
            let Some(path) = approval::audit_log_path(&config.approval) else {
                eprintln!("the approval log is turned off");
                return Ok(ExitCode::from(1));
            };
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
            };
            let entries = approval::read_audit_log(&text);
            eprintln!("{} ({} prompts recorded)", path.display(), entries.len());
            for entry in entries.iter().skip(entries.len().saturating_sub(*last)) {
                println!("{}", approval::audit_line(entry));
            }
            Ok(ExitCode::SUCCESS)
        }
        ApprovalCommand::Notify { text, title, settings } => {
            let config = settings.resolve()?;
            // A phone that is not asked about actions is not told about
            // anything else either: the user chose the screen.
            if config.approval.ask == AskWhere::Screen {
                eprintln!("not sent: [approval] ask is \"screen\", so the phone is not used.");
                return Ok(ExitCode::from(1));
            }
            if config.approval.ntfy.topic.trim().is_empty() {
                eprintln!("not sent: no topic is set under [approval.ntfy].");
                return Ok(ExitCode::from(1));
            }
            let text: String = text.chars().take(1500).collect();
            approval::Ntfy::new(&config.approval.ntfy)?
                .notify(title, &text, "bell")
                .context("sending the notice")?;
            eprintln!("sent.");
            Ok(ExitCode::SUCCESS)
        }
        ApprovalCommand::Test { settings } => {
            let mut config = settings.resolve()?;
            if config.approval.ask == AskWhere::Screen {
                config.approval.ask = AskWhere::Remote;
            }
            // Only the approval settings matter here, not the model's.
            let check = Config { approval: config.approval.clone(), ..test_config() };
            check.validate()?;
            let ntfy = approval::Ntfy::new(&config.approval.ntfy)?;
            let seconds = config.approval.timeout_secs;
            let open_for = Duration::from_secs(seconds);
            // The test's own name on the server, so that its end can take
            // the question's place like a real one's.
            let sequence =
                format!("clawdive-test-{}", approval::new_topic()?.trim_start_matches("clawdive-"));
            let text = format!(
                "This is a test. Tap Allow or Deny; nothing will happen on your Mac.\n\nYou can answer for \
                 {}. Each button works once. No answer declines.",
                approval::valid_for(open_for, None)
            );
            let mut question = ntfy
                .ask("ClawDive: test prompt", &text, open_for, &sequence)
                .context("sending the test prompt")?;
            eprintln!("sent. Waiting up to {seconds} s for your answer…");
            let deadline = std::time::Instant::now() + open_for;
            loop {
                if std::time::Instant::now() >= deadline {
                    let _ = ntfy.settle(
                        &sequence,
                        "Test expired: nobody answered",
                        "The buttons of the test do nothing any more.",
                        "hourglass",
                        3,
                    );
                    eprintln!("no answer in time. In a real run this would decline the action.");
                    return Ok(ExitCode::from(1));
                }
                if let Some(answer) = question.poll() {
                    let word = if answer.approved { "allowed" } else { "denied" };
                    let _ = ntfy.settle(
                        &sequence,
                        &format!("Test {word} from your phone"),
                        "The buttons of the test do nothing any more.",
                        if answer.approved { "white_check_mark" } else { "x" },
                        2,
                    );
                    println!("{word}");
                    if let Some(message) = &answer.message_id {
                        eprintln!("the answer was ntfy message {message}.");
                    }
                    eprintln!("remote approval works.");
                    return Ok(ExitCode::SUCCESS);
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

/// A configuration whose model settings are valid, for checking the rest.
fn test_config() -> Config {
    Config { model: Preset::Anthropic.model_config(), ..Config::default() }
}

fn command_init(preset: Preset, path: Option<PathBuf>, force: bool) -> Result<ExitCode> {
    let path = match path.or_else(config::default_path) {
        Some(path) => path,
        None => bail!("cannot tell where the config file goes: HOME is not set. Pass --path"),
    };
    if path.exists() && !force {
        bail!("{} already exists. Pass --force to overwrite it", path.display());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    std::fs::write(&path, Config::template(preset)).with_context(|| format!("writing {}", path.display()))?;
    println!("wrote {}", path.display());
    let model = preset.model_config();
    if model.model.is_empty() {
        println!("next: open it and set `model` to a vision-capable model on that server");
    }
    if !model.api_key_env.is_empty() {
        println!("next: export {} with your API key", model.api_key_env);
    }
    println!("then: clawdive doctor");
    Ok(ExitCode::SUCCESS)
}

/// Reads one answer from standard input. `None` at its end.
fn answer(question: &str) -> Option<String> {
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim().to_string()),
    }
}

fn command_set(
    pairs: &[String],
    json: Option<&str>,
    model_preset: Option<&str>,
    commander_preset: Option<&str>,
    pointer_preset: Option<&str>,
    file: Option<PathBuf>,
) -> Result<ExitCode> {
    use clawdive::settings::{self, Changes};
    let file = file
        .or_else(config::default_path)
        .context("cannot tell where the config file is: HOME is not set")?;
    let preset = |name: Option<&str>| match name {
        None => Ok(None),
        Some(name) => {
            settings::preset(name).map(Some).with_context(|| format!("there is no preset {name:?}"))
        }
    };
    let mut changes = Changes {
        model_preset: preset(model_preset)?,
        commander_preset: preset(commander_preset)?,
        pointer_preset: preset(pointer_preset)?,
        set: Vec::new(),
    };
    if let Some(json) = json {
        let object: serde_json::Value = serde_json::from_str(json).context("--json is not valid JSON")?;
        let object = object.as_object().context("--json must be an object of setting to value")?;
        changes.set.extend(object.iter().map(|(path, value)| (path.clone(), value.clone())));
    }
    for pair in pairs {
        let (path, value) =
            pair.split_once('=').with_context(|| format!("{pair:?} is not of the form path=value"))?;
        // JSON where it is JSON, text otherwise: privacy.redact=false and
        // model.model=claude-opus-5-5 both do what they look like.
        let value =
            serde_json::from_str(value).unwrap_or_else(|_| serde_json::Value::String(value.to_string()));
        changes.set.push((path.trim().to_string(), value));
    }
    let presets = [changes.model_preset, changes.commander_preset, changes.pointer_preset];
    if changes.set.is_empty() && presets.iter().all(Option::is_none) {
        bail!("nothing to change. Give settings as path=value, such as agent.confirm=always");
    }
    settings::apply(&file, &changes)?;
    eprintln!("saved to {}", file.display());
    Ok(ExitCode::SUCCESS)
}

/// The config file a command reads or changes, and its settings: the
/// built-in ones where the file is not there yet.
fn lists_file(file: &Option<PathBuf>) -> Result<(PathBuf, Config)> {
    let file = file
        .clone()
        .or_else(config::default_path)
        .context("cannot tell where the config file is: HOME is not set")?;
    let config = if file.exists() { Config::load(&file)? } else { Config::default() };
    Ok((file, config))
}

/// One list, a line per entry, or a note that it is empty.
fn print_list(title: &str, entries: &[String]) {
    println!("{title}");
    if entries.is_empty() {
        println!("  (none)");
    }
    for entry in entries {
        println!("  {entry}");
    }
}

fn unlisted_note(unlisted: config::Unlisted, what: &str) -> String {
    match unlisted {
        config::Unlisted::Ask => format!("Any other {what}: you are asked, once per task."),
        config::Unlisted::Allow => format!("Any other {what}: used without asking."),
        config::Unlisted::Block => format!("Any other {what}: not used, and you are not asked."),
    }
}

/// Reads a password: asked for without showing it on a terminal, or one
/// line from standard input. Only the line's end is taken off; a password
/// may begin or end with a blank.
fn read_password(what: &str) -> Result<clawdive::credentials::Secret> {
    let mut value = String::new();
    if std::io::stdin().is_terminal() {
        eprint!("Password for {what} (not shown as you type or paste): ");
        std::io::stderr().flush().ok();
        let echo = |setting: &str| {
            let _ = std::process::Command::new("/bin/stty").arg(setting).status();
        };
        echo("-echo");
        let read = std::io::stdin().lock().read_line(&mut value);
        echo("echo");
        eprintln!();
        read.context("reading the password")?;
    } else {
        std::io::stdin().lock().read_line(&mut value).context("reading the password")?;
    }
    let trimmed = value.trim_end_matches(['\n', '\r']).to_string();
    Ok(clawdive::credentials::Secret::new(trimmed))
}

fn command_credential(command: &CredentialCommand) -> Result<ExitCode> {
    use clawdive::credentials::{Credential, Vault};
    let vault = Vault::of_the_user()?;
    match command {
        CredentialCommand::List { json } => {
            let credentials = vault.list()?;
            if *json {
                let listed: Vec<serde_json::Value> = credentials
                    .iter()
                    .map(|credential| {
                        serde_json::json!({
                            "name": credential.name,
                            "site": credential.site,
                            "app": credential.app,
                            "username": credential.username,
                        })
                    })
                    .collect();
                println!("{}", serde_json::json!({"credentials": listed}));
                return Ok(ExitCode::SUCCESS);
            }
            if credentials.is_empty() {
                println!("No credentials are stored. Add one with `clawdive credential add`.");
            }
            for credential in &credentials {
                let user = if credential.username.is_empty() {
                    "a password only".to_string()
                } else {
                    format!("user name {}", credential.username)
                };
                println!("{}  for {}  ({user})", credential.name, credential.place());
            }
            Ok(ExitCode::SUCCESS)
        }
        CredentialCommand::Add { name, site, app, username, replace } => {
            let credential = Credential {
                name: name.trim().to_lowercase(),
                site: site.clone().unwrap_or_default().trim().to_string(),
                app: app.clone().unwrap_or_default().trim().to_string(),
                username: username.clone(),
            };
            // Checked before the password is asked for.
            credential.validate()?;
            let password = read_password(&credential.name)?;
            vault.add(&credential, &password, *replace)?;
            eprintln!(
                "Stored {:?} for {}. The password is in the Keychain; ClawDive fills it in itself, into a \
                 password field, and no model is shown it.",
                credential.name,
                credential.place()
            );
            Ok(ExitCode::SUCCESS)
        }
        CredentialCommand::Remove { name } => {
            if vault.remove(name.trim())? {
                eprintln!("Removed {name:?} and its password.");
                Ok(ExitCode::SUCCESS)
            } else {
                eprintln!("There is no credential named {name:?}.");
                Ok(ExitCode::from(1))
            }
        }
    }
}

/// A saved task as a person reads it.
fn print_task(task: &clawdive::saved::SavedTask) {
    use clawdive::saved::Approval;
    println!("{}", task.name.trim());
    if !task.about.trim().is_empty() {
        println!("  {}", task.about.trim());
    }
    for (number, step) in task.steps.iter().enumerate() {
        let asked = if step.ask { "  [asked about on every run]" } else { "" };
        println!("  {}. {}{asked}", number + 1, step.text.trim());
    }
    println!(
        "  Approval: {}",
        match task.approval {
            Approval::Usual => "as you configured it",
            Approval::None => "none; it uses only the apps and sites below and the ones on your lists",
        }
    );
    if !task.apps.is_empty() {
        println!("  Apps: {}", task.apps.join(", "));
    }
    if !task.sites.is_empty() {
        println!("  Sites: {}", task.sites.join(", "));
    }
    if !task.credentials.is_empty() {
        println!("  Credentials it may fill in unasked: {}", task.credentials.join(", "));
    }
    if let Some(schedule) = &task.schedule {
        println!(
            "  Starts by itself: {}, at most {} minutes late",
            schedule.describe(),
            schedule.late_minutes
        );
    }
}

fn command_task(command: &TaskCommand) -> Result<ExitCode> {
    use clawdive::saved::{SavedTask, Store};
    let store = Store::of_the_user()?;
    match command {
        TaskCommand::List { json } => {
            let (tasks, broken) = store.list()?;
            if *json {
                // Each task as it is kept, with its schedule in words.
                let described: Vec<serde_json::Value> = tasks
                    .iter()
                    .map(|task| {
                        let mut value = serde_json::to_value(task).unwrap_or_default();
                        if let Some(schedule) = &task.schedule {
                            value["schedule_text"] = serde_json::json!(schedule.describe());
                        }
                        value
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::json!({
                        "tasks": described,
                        "unreadable": broken,
                        "folder": store.dir().display().to_string(),
                    })
                );
                return Ok(ExitCode::SUCCESS);
            }
            if tasks.is_empty() {
                println!("No saved tasks yet. They are kept in {}", store.dir().display());
            }
            for task in &tasks {
                let about = task.about.trim();
                println!(
                    "{}  ({} steps){}{about}",
                    task.name.trim(),
                    task.steps.len(),
                    if about.is_empty() { "" } else { "  " }
                );
                if let Some(schedule) = &task.schedule {
                    println!("    starts by itself: {}", schedule.describe());
                }
            }
            for problem in &broken {
                eprintln!("not usable: {problem}");
            }
            Ok(ExitCode::SUCCESS)
        }
        TaskCommand::Show { name, json } => {
            let task = store.find(name)?.with_context(|| format!("there is no saved task named {name:?}"))?;
            if *json {
                println!("{}", serde_json::to_string(&task)?);
            } else {
                print_task(&task);
            }
            Ok(ExitCode::SUCCESS)
        }
        TaskCommand::Derive { recording, save, name, json, settings } => {
            let config = settings.resolve()?;
            config.validate()?;
            let model = llm::build(&config.model)?;
            let mut derived = clawdive::derive::derive(recording, &config, model.as_ref())?;
            if let Some(name) = name {
                derived.task.name = name.trim().to_string();
                derived.task.validate()?;
            }
            if *json {
                println!(
                    "{}",
                    serde_json::json!({
                        "task": derived.task,
                        "frames": derived.frames,
                        "pictures": derived.pictures,
                        "passed": derived.passed,
                    })
                );
            } else {
                eprintln!(
                    "{} of the recording's {} frames were sent to {}",
                    derived.pictures,
                    derived.frames,
                    model.describe()
                );
                if !derived.passed.is_empty() {
                    eprintln!("left out, as only looked at: {}", derived.passed.join(", "));
                }
                print_task(&derived.task);
            }
            if *save {
                let file = store.save(&derived.task, false)?;
                eprintln!("saved to {}", file.display());
            } else if !*json {
                eprintln!("Not saved. Run this again with --save to keep it, or edit and keep it with `clawdive task save`.");
            }
            Ok(ExitCode::SUCCESS)
        }
        TaskCommand::Save { file, replace } => {
            let text = match file {
                Some(file) => {
                    std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?
                }
                None => {
                    let mut text = String::new();
                    std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut text)
                        .context("reading the task from standard input")?;
                    text
                }
            };
            // JSON if it is JSON, a task file otherwise.
            let task: SavedTask = if text.trim_start().starts_with('{') {
                serde_json::from_str(&text).context("the task is not valid JSON")?
            } else {
                toml::from_str(&text).context("the task is neither JSON nor a task file")?
            };
            let file = store.save(&task, *replace)?;
            eprintln!("saved {:?} to {}", task.name.trim(), file.display());
            Ok(ExitCode::SUCCESS)
        }
        TaskCommand::Remove { name } => {
            if store.remove(name)? {
                eprintln!("removed {name:?}");
                Ok(ExitCode::SUCCESS)
            } else {
                eprintln!("there is no saved task named {name:?}");
                Ok(ExitCode::from(1))
            }
        }
        TaskCommand::Schedule { name, at, days, late, pause, resume, remove } => {
            use clawdive::schedule::{parse_days, parse_time, Schedule};
            let mut task =
                store.find(name)?.with_context(|| format!("there is no saved task named {name:?}"))?;
            if *remove {
                if task.schedule.take().is_none() {
                    eprintln!("{:?} had no schedule.", task.name.trim());
                    return Ok(ExitCode::SUCCESS);
                }
                store.save(&task, true)?;
                eprintln!("{:?} no longer starts by itself.", task.name.trim());
                return Ok(ExitCode::SUCCESS);
            }
            let mut schedule = task.schedule.take().unwrap_or_default();
            if !at.is_empty() {
                schedule.at = at.iter().map(|time| parse_time(time)).collect::<Result<Vec<_>>>()?;
            }
            if let Some(days) = days {
                schedule.days = parse_days(days)?;
            }
            if let Some(late) = late {
                schedule.late_minutes = *late;
            }
            if *pause {
                schedule.paused = true;
            }
            if *resume {
                schedule.paused = false;
            }
            schedule.validate()?;
            let said = schedule.describe();
            let unasked = task.unasked();
            task.schedule = Some(Schedule { ..schedule });
            store.save(&task, true)?;
            eprintln!("{:?} starts by itself: {said}.", task.name.trim());
            eprintln!(
                "The Mac app starts it while the app is running and the screen is unlocked, after a countdown \
                 you can stop. Without the app: `clawdive task due --run`, from a timer of your own."
            );
            if unasked {
                eprintln!(
                    "This task runs without questions. On a schedule it then runs with nobody asked and \
                     possibly nobody watching, held only by its own apps and sites, your lists and its limits."
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        TaskCommand::Due { json, claim, run, settings, flags } => {
            use clawdive::schedule::{look, now, written};
            let outlook = look(&store, now(), *claim || *run)?;
            if *json {
                let due: Vec<serde_json::Value> = outlook
                    .due
                    .iter()
                    .map(|due| {
                        serde_json::json!({
                            "name": due.task.name.trim(),
                            "planned": written(due.planned),
                            "start_by": written(due.start_by),
                            "unasked": due.task.unasked(),
                        })
                    })
                    .collect();
                let missed: Vec<serde_json::Value> = outlook
                    .missed
                    .iter()
                    .map(|(name, planned)| serde_json::json!({"name": name, "planned": written(*planned)}))
                    .collect();
                let next = outlook
                    .next
                    .as_ref()
                    .map(|(name, at)| serde_json::json!({"name": name, "at": written(*at)}));
                println!(
                    "{}",
                    serde_json::json!({"due": due, "missed": missed, "next": next, "now": written(now()), "claimed": *claim})
                );
                return Ok(ExitCode::SUCCESS);
            }
            for (name, planned) in &outlook.missed {
                eprintln!(
                    "missed: {name:?} was to start at {} and it is too late for that now",
                    planned.format("%H:%M on %A")
                );
            }
            if outlook.due.is_empty() {
                println!("Nothing is due.");
            }
            for due in &outlook.due {
                println!(
                    "due: {:?}, planned for {}{}",
                    due.task.name.trim(),
                    due.planned.format("%H:%M"),
                    if *claim || *run { "" } else { " (not taken; --claim or --run takes it)" }
                );
            }
            if let Some((name, at)) = &outlook.next {
                println!("next: {name:?} at {}", at.format("%H:%M on %A"));
            }
            if !*run || outlook.due.is_empty() {
                return Ok(ExitCode::SUCCESS);
            }
            let config = settings.resolve()?;
            config.validate()?;
            check_permissions(!flags.dry_run)?;
            let mut all_done = true;
            for due in &outlook.due {
                // Another task may have taken its time: a start that is
                // too late by now is let go.
                if now() > due.start_by {
                    eprintln!("missed: {:?} could not start in time", due.task.name.trim());
                    all_done = false;
                    continue;
                }
                let outcome = run_task(&config, flags, due.task.name.trim(), false)?;
                all_done &= matches!(&outcome, Outcome::Done { summary, .. } if !summary.starts_with("Not achieved:"));
            }
            Ok(if all_done { ExitCode::SUCCESS } else { ExitCode::from(1) })
        }
        TaskCommand::Run { name, settings, run } => {
            let task = store.find(name)?.with_context(|| format!("there is no saved task named {name:?}"))?;
            let config = settings.resolve()?;
            config.validate()?;
            check_permissions(!run.dry_run)?;
            // Its name is how a saved task is started, here as anywhere.
            let outcome = run_task(&config, run, task.name.trim(), true)?;
            Ok(exit_code(&outcome))
        }
    }
}

fn command_sites(command: &SitesCommand) -> Result<ExitCode> {
    use clawdive::lists::{self, List, Lists, Ruling};
    let change = |file: &Option<PathBuf>, sites: &[String], onto: Option<List>| -> Result<ExitCode> {
        let (file, _) = lists_file(file)?;
        let written = lists::change(&file, sites, true, onto)?;
        let what = match onto {
            Some(List::SitesAllow) => "allowed",
            Some(_) => "blocked",
            None => "taken off the lists",
        };
        eprintln!("{what}: {}. Saved to {}", written.join(", "), file.display());
        Ok(ExitCode::SUCCESS)
    };
    match command {
        SitesCommand::List { config } => {
            let (_, config) = lists_file(config)?;
            print_list("Used without asking:", &config.sites.allow);
            print_list("Never used:", &config.sites.block);
            println!("{}", unlisted_note(config.sites.unlisted, "site"));
            Ok(ExitCode::SUCCESS)
        }
        SitesCommand::Allow { sites, config } => change(config, sites, Some(List::SitesAllow)),
        SitesCommand::Block { sites, config } => change(config, sites, Some(List::SitesBlock)),
        SitesCommand::Remove { sites, config } => change(config, sites, None),
        SitesCommand::Check { address, config } => {
            let (_, config) = lists_file(config)?;
            // An address written without https:// is read as a browser would.
            let place = clawdive_core::sites::typed_place(address, true)
                .with_context(|| format!("{address:?} is not a web address"))?;
            match Lists::from_config(&config)?.site(&place) {
                Ruling::Free => {
                    println!("{}: used without asking", place.site());
                    Ok(ExitCode::SUCCESS)
                }
                Ruling::Ask(site) => {
                    println!("{site}: on neither list, so you are asked, once per task");
                    Ok(ExitCode::SUCCESS)
                }
                Ruling::Refuse(_) => {
                    println!("{}: not used, and you are not asked", place.site());
                    Ok(ExitCode::from(1))
                }
            }
        }
    }
}

fn command_apps(command: &AppsCommand) -> Result<ExitCode> {
    use clawdive::lists::{self, List};
    let change = |file: &Option<PathBuf>, apps: &[String], onto: Option<List>| -> Result<ExitCode> {
        let (file, _) = lists_file(file)?;
        let written = lists::change(&file, apps, false, onto)?;
        let what = match onto {
            Some(List::AppsFull) => "allowed for everything",
            Some(List::AppsRead) => "allowed for looking around",
            Some(_) => "never used",
            None => "taken off the lists",
        };
        eprintln!("{what}: {}. Saved to {}", written.join(", "), file.display());
        Ok(ExitCode::SUCCESS)
    };
    match command {
        AppsCommand::List { config } => {
            let (_, config) = lists_file(config)?;
            print_list("Used for everything:", &config.apps.full);
            print_list("Used for looking around; typing and changing are asked about:", &config.apps.read);
            print_list("Never used:", &config.apps.never);
            println!("{}", unlisted_note(config.apps.unlisted, "app"));
            if !config.privacy.private_apps.is_empty() {
                println!(
                    "Kept private as well, under [privacy]: never used, and blanked in screenshots: {}",
                    config.privacy.private_apps.join(", ")
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        AppsCommand::Allow { apps, right, config } => {
            let list = match clawdive_core::apps::Right::parse(right) {
                Some(clawdive_core::apps::Right::Full) => List::AppsFull,
                Some(clawdive_core::apps::Right::Read) => List::AppsRead,
                None => bail!("--right takes full or read, not {right:?}"),
            };
            change(config, apps, Some(list))
        }
        AppsCommand::Never { apps, config } => change(config, apps, Some(List::AppsNever)),
        AppsCommand::Remove { apps, config } => change(config, apps, None),
    }
}

/// What `clawdive tools --list` shows, as JSON.
fn command_tools_json(settings: &Settings) -> Result<ExitCode> {
    use clawdive::catalogue;
    let config = settings.resolve()?;
    let found: Vec<serde_json::Value> = catalogue::found()
        .iter()
        .map(|tool| {
            let entry = config.tools.get(tool.known.name);
            serde_json::json!({
                "name": tool.known.name,
                "about": tool.known.about,
                "path": tool.path.display().to_string(),
                "in_use": entry.is_some(),
                "can_read_freely": !tool.known.reads.is_empty(),
                "reads_freely": entry.is_some_and(|entry| !entry.safe.is_empty()),
                "reads_in_words": tool.known.reads_in_words,
            })
        })
        .collect();
    let by_hand: Vec<&String> = config
        .tools
        .keys()
        .filter(|name| !catalogue::KNOWN.iter().any(|known| known.name == *name))
        .collect();
    println!("{}", serde_json::json!({"found": found, "by_hand": by_hand}));
    Ok(ExitCode::SUCCESS)
}

fn command_tools(settings: &Settings, choice: &ToolChoice) -> Result<ExitCode> {
    use clawdive::catalogue::{self, Found};
    let file = settings
        .config
        .clone()
        .or_else(config::default_path)
        .context("cannot tell where the config file is: HOME is not set")?;
    let config = settings.resolve()?;
    let found = catalogue::found();
    let allowed = |name: &str| config.tools.contains_key(name);

    println!("ClawDive can use command-line tools in place of the screen. Where one of them can do");
    println!("a task, the task takes seconds, not a minute, and no screenshot leaves this Mac.");
    println!();
    if found.is_empty() {
        let known: Vec<&str> = catalogue::KNOWN.iter().map(|known| known.name).collect();
        println!("None of the tools ClawDive knows is installed here. It knows: {}.", known.join(", "));
        println!("Any other program can be added by hand under [tools] in {}.", file.display());
    } else {
        println!("Installed on this Mac:");
        println!();
        for (index, Found { known, path }) in found.iter().enumerate() {
            let state = if allowed(known.name) { "in use" } else { "not used" };
            println!("  {}. {:<10} {}", index + 1, known.name, known.about);
            println!("     {:<10} {} ({state})", "", path.display());
        }
    }
    let by_hand: Vec<&String> = config
        .tools
        .keys()
        .filter(|name| !catalogue::KNOWN.iter().any(|known| known.name == *name))
        .collect();
    if !by_hand.is_empty() {
        let names: Vec<&str> = by_hand.iter().map(|name| name.as_str()).collect();
        println!();
        println!("Also in use, added by hand: {}.", names.join(", "));
    }
    if choice.list || (found.is_empty() && choice.remove.is_empty()) {
        return Ok(ExitCode::SUCCESS);
    }
    println!();

    // Which tools, and whether each may read without asking.
    let pick = |words: &[String]| -> Result<Vec<&Found>> {
        if words.iter().any(|word| word.eq_ignore_ascii_case("all")) {
            return Ok(found.iter().collect());
        }
        let mut picked = Vec::new();
        for word in words {
            let by_number = word.parse::<usize>().ok().and_then(|number| found.get(number.wrapping_sub(1)));
            let tool = by_number.or_else(|| found.iter().find(|tool| tool.known.name == word.as_str()));
            match tool {
                Some(tool) if !picked.iter().any(|seen: &&Found| seen.known.name == tool.known.name) => {
                    picked.push(tool)
                }
                Some(_) => {}
                None => bail!("{word:?} is not one of the tools listed above"),
            }
        }
        Ok(picked)
    };
    let questions = choice.allow.is_empty() && choice.remove.is_empty();
    let picked = if questions {
        println!("Nothing is used until you say so. Before a tool does anything, ClawDive shows you the");
        println!("exact command and waits for your yes, on this Mac or on your phone.");
        println!();
        let reply = answer(
            "Which may ClawDive use? Numbers or names separated by spaces, \"all\", or just Return to change nothing: ",
        )
        .unwrap_or_default();
        let words: Vec<String> =
            reply.split([' ', ',']).filter(|word| !word.is_empty()).map(str::to_string).collect();
        pick(&words)?
    } else {
        pick(&choice.allow)?
    };

    let mut entries = Vec::new();
    let mut summary = Vec::new();
    for Found { known, .. } in &picked {
        let read_freely = if known.reads.is_empty() {
            false
        } else if questions {
            println!();
            println!("{} can also read without asking: {}.", known.name, known.reads_in_words);
            let reply = answer("Let it? Everything else it does is still put to you first. [y/N] ")
                .unwrap_or_default();
            matches!(reply.to_ascii_lowercase().as_str(), "y" | "yes")
        } else {
            choice.read_freely
        };
        entries.push((known.name.to_string(), catalogue::entry(known, read_freely)));
        summary.push(if read_freely {
            format!("  {:<10} in use. Reading runs without asking; everything else asks first.", known.name)
        } else {
            format!("  {:<10} in use. Every command asks first.", known.name)
        });
    }
    for name in &choice.remove {
        if !allowed(name) {
            bail!("{name:?} is not in use");
        }
        summary.push(format!("  {name:<10} no longer used."));
    }
    if entries.is_empty() && choice.remove.is_empty() {
        println!();
        println!("Nothing changed.");
        return Ok(ExitCode::SUCCESS);
    }
    catalogue::save(&file, &entries, &choice.remove)?;
    println!();
    println!("Saved to {}:", file.display());
    for line in summary {
        println!("{line}");
    }
    println!();
    println!(
        "Change this any time: `clawdive tools` to add, `clawdive tools --remove NAME` to stop using one."
    );
    Ok(ExitCode::SUCCESS)
}

fn command_config(settings: &Settings) -> Result<ExitCode> {
    let config = settings.resolve()?;
    print!("{}", toml::to_string_pretty(&config).context("serialising the configuration")?);
    if let Err(error) = config.validate() {
        eprintln!("\nnot usable yet: {error}");
        return Ok(ExitCode::from(1));
    }
    Ok(ExitCode::SUCCESS)
}

/// Runs each check, prints a line per check, and fails if any failed.
/// Tries the model in both coordinate systems and says which to use.
fn command_calibrate(settings: &Settings, set: bool) -> Result<ExitCode> {
    use clawdive::calibrate::{self, Verdict};
    use std::io::Write;
    let config = settings.resolve()?;
    let model = llm::build(&config.model)?;
    let name = |coordinates: config::Coordinates| match coordinates {
        config::Coordinates::ImagePixels => "image_pixels",
        config::Coordinates::Normalized1000 => "normalized_1000",
    };
    eprintln!("model: {}", model.describe());
    eprint!("asking it to click four things on a picture of a screen, in each coordinate system ");
    let scores = calibrate::run(&config, model.as_ref(), &mut |mark| {
        eprint!("{mark}");
        let _ = std::io::stderr().flush();
    })?;
    eprintln!();
    for score in &scores {
        println!("{:16} {} of {} clicks landed", name(score.coordinates), score.hits, score.of);
        for miss in &score.misses {
            println!("    {miss}");
        }
    }
    let now = config.model.coordinates;
    let chosen = match calibrate::verdict(&scores) {
        Verdict::Use(coordinates) => coordinates,
        Verdict::Either => {
            println!("This model answers well in both. \"{}\" is set and can stay.", name(now));
            return Ok(ExitCode::SUCCESS);
        }
        Verdict::Neither => {
            println!(
                "This model did not land its clicks in either system. It may not be able to point at things on \
                 a screen, or it may not see images at all."
            );
            return Ok(ExitCode::from(1));
        }
    };
    if chosen == now {
        println!("This model answers in \"{}\", which is what is set.", name(now));
        return Ok(ExitCode::SUCCESS);
    }
    println!("This model answers in \"{}\", but \"{}\" is set.", name(chosen), name(now));
    if !set {
        println!(
            "To change it: clawdive set model.coordinates={}  (or run this again with --set)",
            name(chosen)
        );
        return Ok(ExitCode::from(1));
    }
    let file = settings
        .config
        .clone()
        .or_else(config::default_path)
        .context("cannot tell where the config file is: HOME is not set")?;
    let changes = clawdive::settings::Changes {
        model_preset: None,
        commander_preset: None,
        pointer_preset: None,
        set: vec![("model.coordinates".to_string(), serde_json::Value::String(name(chosen).to_string()))],
    };
    clawdive::settings::apply(&file, &changes)?;
    println!("Saved to {}.", file.display());
    Ok(ExitCode::SUCCESS)
}

/// Says how much of the screen is blanked now for a task from this
/// terminal: which private apps have windows on it, and what share of the
/// screen those take. The answer is one line of JSON on standard output,
/// for a script, and a sentence beside it for a person.
fn command_blanked(settings: &Settings) -> Result<ExitCode> {
    let config = settings.resolve()?;
    let guard = clawdive::screenguard::ScreenGuard::new(&config.privacy)?;
    let mut desktop = open_desktop(config.agent.typing)?;
    // As a task does it: the private apps are named, the picture is
    // taken, and then the windows are listed. Without a list of windows
    // nothing can be said, and nothing is.
    desktop.keep_out(guard.private_apps());
    let mut through_app = false;
    let now = if guard.wants_windows() {
        let screen = desktop.capture().context("looking at the screen")?.screen;
        through_app = desktop.private_left_out();
        desktop.windows().map(|windows| guard.blanked(&windows, screen))
    } else {
        None
    };
    let now = now.unwrap_or(clawdive::screenguard::Blanked { apps: Vec::new(), share: 0.0, mostly: false });
    let (apps, share, mostly) = (now.apps, now.share, now.mostly);
    println!(
        "{}",
        serde_json::json!({
            "apps": apps,
            "share": (share * 100.0).round() / 100.0,
            "mostly": mostly,
            // How a private app's window is kept out of the picture: left
            // out of it, or blacked out whole where it stands.
            "private_windows": if through_app { "left_out" } else { "blacked_out" },
        })
    );
    if apps.is_empty() {
        eprintln!("No app you keep private has a window on the screen.");
    } else {
        eprintln!(
            "{} of the screen is blanked for a task from this terminal: the windows of {}.{}",
            format_args!("{:.0}%", share * 100.0),
            apps.join(", "),
            if mostly { " Hide or quit it before a task that needs the screen." } else { "" }
        );
    }
    if guard.wants_windows() {
        eprintln!(
            "{}",
            if through_app {
                "Screenshots are taken through the app, without the windows of private apps: what lies over \
                 such a window is shown as it is."
            } else {
                "Screenshots are taken with screencapture: a private app's window is blacked out whole, also \
                 where another window lies over it. The engine inside ClawDive.app, with Screen Recording \
                 granted, leaves such windows out of the picture instead."
            }
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn command_doctor(settings: &Settings) -> Result<ExitCode> {
    let mut failures = 0u32;
    let mut check = |name: &str, result: Result<String>| match result {
        Ok(detail) => println!("ok    {name}: {detail}"),
        Err(error) => {
            failures += 1;
            println!("FAIL  {name}: {error:#}");
        }
    };

    check(
        "platform",
        if cfg!(target_os = "macos") {
            Ok("macOS".into())
        } else if use_mock_desktop() {
            Ok("not macOS; using the mock desktop".into())
        } else {
            Err(anyhow::anyhow!("clawdive controls macOS only"))
        },
    );

    let config = settings.resolve();
    let config = match config {
        Ok(config) => {
            check(
                "config",
                config.validate().map(|()| format!("{} ({})", config.model.model, config.model.base_url)),
            );
            Some(config)
        }
        Err(error) => {
            check("config", Err(error));
            None
        }
    };

    #[cfg(target_os = "macos")]
    if !use_mock_desktop() {
        use clawdive::desktop::macos;
        check(
            "screen recording",
            if macos::screen_recording_granted() {
                Ok("granted".into())
            } else {
                macos::request_screen_recording();
                Err(anyhow::anyhow!(
                    "not granted. Enable your terminal in System Settings > Privacy & Security > \
                     Screen Recording, then restart it"
                ))
            },
        );
        check(
            "accessibility",
            if macos::accessibility_granted() {
                Ok("granted".into())
            } else {
                Err(anyhow::anyhow!(
                    "not granted. Enable your terminal in System Settings > Privacy & Security > \
                     Accessibility"
                ))
            },
        );
    }

    let screen_config = config.as_ref().map(|c| c.screen.clone()).unwrap_or_default();
    check(
        "screenshot",
        open_desktop(Typing::Keys).and_then(|mut desktop| {
            let capture = desktop.capture()?;
            let shot = desktop::prepare(&capture, &screen_config)?;
            Ok(format!(
                "screen {}x{} points, sent as {}x{} JPEG ({} KB)",
                shot.screen.w,
                shot.screen.h,
                shot.image.size.w,
                shot.image.size.h,
                shot.jpeg.len() / 1024
            ))
        }),
    );

    // Private apps are blanked from the list of windows on the screen. If
    // that list cannot be had, tasks stop before the first screenshot, so
    // this is worth knowing before a task is started.
    let private_apps = config
        .as_ref()
        .map(|c| c.privacy.private_apps.clone())
        .unwrap_or_else(|| clawdive::config::PrivacyConfig::default().private_apps);
    if !private_apps.is_empty() {
        check(
            "private apps",
            open_desktop(Typing::Keys).and_then(|mut desktop| {
                let windows = desktop.windows().ok_or_else(|| {
                    anyhow::anyhow!(
                        "the list of windows on the screen cannot be read, so tasks that use the \
                         screen will not start. Set private_apps = [] under [privacy] to do without"
                    )
                })?;
                let guard = clawdive::screenguard::ScreenGuard::new(&clawdive::config::PrivacyConfig {
                    private_apps: private_apps.clone(),
                    ..Default::default()
                })?;
                let mut open: Vec<&str> = windows
                    .iter()
                    .filter(|window| guard.is_private(&window.app, &window.id))
                    .map(|window| window.app.as_str())
                    .collect();
                open.dedup();
                Ok(match open.is_empty() {
                    true => format!(
                        "{} kept out of screenshots, none of them on the screen now",
                        private_apps.len()
                    ),
                    false => format!(
                        "{} kept out of screenshots; on the screen now and blanked: {}",
                        private_apps.len(),
                        open.join(", ")
                    ),
                })
            }),
        );
    }

    if config.as_ref().is_none_or(|c| c.privacy.redact_screen) {
        check(
            "secrets on the screen",
            open_desktop(Typing::Keys).and_then(|mut desktop| {
                desktop.capture()?;
                Ok(match desktop.read_text()? {
                    Some(lines) => {
                        format!("text on the screen is read here and checked ({} lines now)", lines.len())
                    }
                    None => {
                        "this desktop cannot read text in a screenshot, so secrets on the screen are sent as \
                             they are; the Mac app can read it"
                            .to_string()
                    }
                })
            }),
        );
    }

    // The record of what each task does: where it is, and that it can be
    // written, since a task nobody watches does not run without it.
    if let Some(config) = config.as_ref() {
        match clawdive::record::record_dir(&config.record) {
            None => println!("note  task record: turned off; no record is kept of what tasks do"),
            Some(dir) => check(
                "task record",
                std::fs::create_dir_all(&dir)
                    .and_then(|()| tempfile::tempfile_in(&dir).map(|_| ()))
                    .with_context(|| format!("{} cannot be written to", dir.display()))
                    .and_then(|()| clawdive::record::tasks(&dir))
                    .map(|tasks| format!("{} ({} tasks recorded)", dir.display(), tasks.len())),
            ),
        }
    }

    // The guard model, where there is one: tried on made-up text, so that
    // a model too small for the job shows here and not in a task.
    if let Some((config, guard)) = config.as_ref().and_then(|c| Some((c, c.models.guard.as_ref()?))) {
        if !config.privacy.guard.enabled {
            println!("note  privacy check: [models.guard] is set, but enabled = false under [privacy.guard]");
        } else {
            use clawdive::privacycheck::{try_out, Reader};
            check(
                "privacy check",
                llm::build(guard).and_then(|model| {
                    try_out(Reader::Own(model), &config.privacy.guard).map_err(|error| anyhow::anyhow!(error))
                }),
            );
            // From a desktop that cannot read the text in a screenshot,
            // the guard has nothing to read, and nothing is sent unread.
            let reads_screen = config.privacy.guard.checks.contains(&clawdive::config::GuardCheck::Screen);
            let can_read = open_desktop(Typing::Keys)
                .and_then(|mut desktop| {
                    desktop.capture()?;
                    desktop.read_text()
                })
                .is_ok_and(|lines| lines.is_some());
            if reads_screen && !can_read {
                println!(
                    "note  privacy check: this desktop cannot read the text in a screenshot, so from here no \
                     screenshot is sent to a model elsewhere while the check covers the screen; the Mac app \
                     can read it"
                );
            }
            if !config.privacy.guard.always && clawdive::llm::http::on_this_machine(&config.model.base_url) {
                println!(
                    "note  privacy check: the main model is on this Mac, so screenshots are not checked; \
                     always = true under [privacy.guard] checks them all the same"
                );
            }
        }
    }

    if let Some(config) = config.as_ref() {
        let tools = clawdive::commands::ToolBox::from_config(&config.tools);
        use clawdive::commands::CommandRunner;
        for tool in tools.tools() {
            check(&format!("tool {}", tool.name), Ok(tool.path.display().to_string()));
        }
        for missing in &tools.missing {
            check("tool", Err(anyhow::anyhow!("{missing}")));
        }
    }

    if let Some(config) = config.as_ref().filter(|c| c.validate().is_ok()) {
        check(
            "model",
            llm::build(&config.model).and_then(|model| {
                let turns = [Turn::User(vec![Part::Text("Reply with the single word: ready".into())])];
                let request = Request { system: "You are a connection test.", turns: &turns, tools: &[] };
                let reply = model.complete(&request)?;
                // A setup problem the server itself reveals, such as a
                // context window too small for screenshots, fails the check.
                if let Some(notice) = model.notices().into_iter().next() {
                    bail!("{}", notice.trim_start_matches("warning: "));
                }
                Ok(format!("{} replied {:?}", model.describe(), reply.text.trim()))
            }),
        );
    }

    if failures == 0 {
        println!("\nall checks passed");
        Ok(ExitCode::SUCCESS)
    } else {
        println!("\n{failures} check(s) failed");
        Ok(ExitCode::from(1))
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match &cli.command {
        Command::Run { task, settings, run } => command_run(settings, run, task),
        Command::Chat { settings, run } => command_chat(settings, run),
        Command::Engine { settings, dry_run, trace_dir } => {
            command_engine(settings, *dry_run, trace_dir.clone())
        }
        Command::Mcp { settings, dry_run, trace_dir, wait_secs, http, listen, new_token, token } => {
            let transport =
                McpTransport { http: *http, listen: listen.clone(), new_token: *new_token, token: *token };
            command_mcp(settings, *dry_run, trace_dir.clone(), *wait_secs, &transport)
        }
        Command::Approval { command } => command_approval(command),
        Command::Record { command } => command_record(command),
        Command::Update { command } => command_update(command),
        Command::Task { command } => command_task(command),
        Command::Credential { command } => command_credential(command),
        Command::Sites { command } => command_sites(command),
        Command::Apps { command } => command_apps(command),
        Command::Key { command } => command_key(command),
        Command::Transcribe { file, settings } => command_transcribe(file, settings),
        Command::Service { command } => command_service(command),
        Command::Doctor { look: Some(seconds), .. } => {
            clawdive::desktop::look(Duration::from_secs((*seconds).min(60)), &mut |line| println!("{line}"));
            Ok(ExitCode::SUCCESS)
        }
        Command::Doctor { settings, look: None, blanked: true } => command_blanked(settings),
        Command::Doctor { settings, look: None, blanked: false } => command_doctor(settings),
        Command::Calibrate { settings, set } => command_calibrate(settings, *set),
        Command::Init { preset, path, force } => command_init(*preset, path.clone(), *force),
        Command::Config { settings, json: false } => command_config(settings),
        Command::Config { settings, json: true } => {
            match settings.config.clone().or_else(config::default_path) {
                Some(file) => {
                    println!("{}", clawdive::settings::describe(&file));
                    Ok(ExitCode::SUCCESS)
                }
                None => Err(anyhow::anyhow!("cannot tell where the config file is: HOME is not set")),
            }
        }
        Command::Set { pairs, json, model_preset, commander_preset, pointer_preset, config } => command_set(
            pairs,
            json.as_deref(),
            model_preset.as_deref(),
            commander_preset.as_deref(),
            pointer_preset.as_deref(),
            config.clone(),
        ),
        Command::Tools { settings, json: true, .. } => command_tools_json(settings),
        Command::Tools { settings, list, allow, read_freely, remove, .. } => {
            let choice = ToolChoice {
                list: *list,
                allow: allow.clone(),
                read_freely: *read_freely,
                remove: remove.clone(),
            };
            command_tools(settings, &choice)
        }
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::from(1)
        }
    }
}
