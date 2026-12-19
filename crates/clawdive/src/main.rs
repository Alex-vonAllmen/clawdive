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
#[command(name = "clawdive", version, about = "A desktop agent for macOS that works with any model.")]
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
        #[arg(long, default_value_t = 45)]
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
    },
    /// Check permissions, the screenshot pipeline and the model connection.
    Doctor {
        #[command(flatten)]
        settings: Settings,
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
enum ApprovalCommand {
    /// Print a fresh, random topic and how to use it.
    NewTopic,
    /// Send a test prompt to your phone and wait for the answer.
    Test {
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
        Ok(config)
    }
}

fn use_mock_desktop() -> bool {
    std::env::var("CLAWDIVE_MOCK_DESKTOP").is_ok_and(|value| value == "1")
}

fn open_desktop(typing: Typing) -> Result<Box<dyn Desktop>> {
    if use_mock_desktop() {
        return Ok(Box::new(MockDesktop::new()));
    }
    desktop::native(typing)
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
    let mut desktop = open_desktop(config.agent.typing)?;
    let mut ui = TerminalUi { verbose: flags.verbose, dialogs: config.agent.confirm_ui == ConfirmUi::Dialog };

    ui.report(&Report::Info(format!("model: {}", model.describe())));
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
    let mut approvals = ApprovalUi::new(&mut ui, &config.approval, task)?;
    let ui: &mut dyn Ui = &mut approvals;

    let options = RunOptions { dry_run: flags.dry_run, trace_dir: flags.trace_dir.clone() };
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
    let mut agent = Agent::new(model.as_ref(), desktop.as_mut(), ui, config, options).with_commands(
        commander,
        commands.mode,
        &mut commands.tools,
    );
    let outcome = agent.run(task);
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
    let options = RunOptions { dry_run, trace_dir };
    let input = Box::new(std::io::BufReader::new(std::io::stdin()));
    let output = Box::new(std::io::stdout());
    clawdive::engine::serve(&config, model.as_ref(), options, input, output)?;
    Ok(ExitCode::SUCCESS)
}

/// How `clawdive mcp` was asked to serve.
struct McpTransport {
    http: bool,
    listen: Option<String>,
    new_token: bool,
}

fn command_mcp(
    settings: &Settings,
    dry_run: bool,
    trace_dir: Option<PathBuf>,
    wait_secs: u64,
    transport: &McpTransport,
) -> Result<ExitCode> {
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
    let needs_input = !dry_run;
    let open: clawdive::mcp::OpenDesktop = std::sync::Arc::new(move || {
        // Checked per task, so that a missing permission comes back to the
        // caller as that task's error, with the way to grant it.
        check_permissions(needs_input)?;
        open_desktop(typing)
    });
    let options = clawdive::mcp::Options { run: RunOptions { dry_run, trace_dir }, wait_secs };
    if transport.http {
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
            let mut question = ntfy
                .ask(
                    "ClawDive: test prompt",
                    "This is a test. Tap Allow or Deny; nothing will happen on your Mac.",
                    Duration::from_secs(seconds),
                )
                .context("sending the test prompt")?;
            eprintln!("sent. Waiting up to {seconds} s for your answer…");
            let deadline = std::time::Instant::now() + Duration::from_secs(seconds);
            loop {
                if let Some(answer) = question.poll() {
                    println!("{}", if answer { "allowed" } else { "denied" });
                    eprintln!("remote approval works.");
                    return Ok(ExitCode::SUCCESS);
                }
                if std::time::Instant::now() >= deadline {
                    eprintln!("no answer in time. In a real run this would decline the action.");
                    return Ok(ExitCode::from(1));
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
    if changes.set.is_empty() && changes.model_preset.is_none() && changes.commander_preset.is_none() {
        bail!("nothing to change. Give settings as path=value, such as agent.confirm=always");
    }
    settings::apply(&file, &changes)?;
    eprintln!("saved to {}", file.display());
    Ok(ExitCode::SUCCESS)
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
                    .filter(|window| guard.is_private(&window.app))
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
        Command::Mcp { settings, dry_run, trace_dir, wait_secs, http, listen, new_token } => {
            let transport = McpTransport { http: *http, listen: listen.clone(), new_token: *new_token };
            command_mcp(settings, *dry_run, trace_dir.clone(), *wait_secs, &transport)
        }
        Command::Approval { command } => command_approval(command),
        Command::Doctor { settings } => command_doctor(settings),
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
        Command::Set { pairs, json, model_preset, commander_preset, config } => command_set(
            pairs,
            json.as_deref(),
            model_preset.as_deref(),
            commander_preset.as_deref(),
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
