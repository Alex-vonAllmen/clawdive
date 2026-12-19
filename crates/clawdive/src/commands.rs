//! Command-line tools the agent may use in place of the screen.
//!
//! Driving the screen is the slow way to do most things. Where a program
//! the user has installed can do the task, the agent runs it instead: no
//! screenshot is taken, and none leaves the Mac.
//!
//! Running a program is a bigger capability than clicking, so the rules
//! are tighter than for the screen:
//!
//! * Only programs the user listed under `[tools]` can be run.
//! * A program is started directly with its arguments. There is no shell,
//!   so no pipes, redirection, expansion or chaining.
//! * A command needs the user's approval unless it matches a pattern the
//!   user marked as safe for that tool. A tool's own help is free.
//! * Running takes the gate's [`Approved`] token, like every action on the
//!   desktop, so a command cannot be started around the gate.
//! * Each command has a time limit and an output limit, and gets a small,
//!   fixed environment rather than this process's own.

use crate::config::ToolConfig;
use anyhow::{anyhow, bail, Context, Result};
use clawdive_core::action::Action;
use clawdive_core::policy::Approved;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Most bytes kept of what a command writes, per stream.
const MAX_OUTPUT_BYTES: usize = 64 * 1024;
/// Most characters of a command's output passed on to the model.
const MAX_OUTPUT_CHARS: usize = 12_000;
/// Folders searched for a tool after the `PATH`. A program started by an
/// app or by another agent often has a shorter `PATH` than a terminal.
const EXTRA_DIRS: &[&str] =
    &["/opt/homebrew/bin", "/usr/local/bin", "~/go/bin", "~/.local/bin", "~/.cargo/bin"];
/// Variables a command always gets, if this process has them.
const BASE_ENV: &[&str] = &["HOME", "USER", "LOGNAME", "LANG", "LC_ALL", "TMPDIR", "PATH"];

/// A program the agent may run.
#[derive(Debug, Clone)]
pub struct Tool {
    /// The name the model uses.
    pub name: String,
    /// The program's file.
    pub path: PathBuf,
    /// What it is for, in a sentence.
    pub about: String,
    /// How to use it, if the user wrote that down.
    pub usage: String,
    safe: Vec<Vec<String>>,
    env: Vec<String>,
    timeout: Duration,
}

/// What a command did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    /// The exit status, if the program ended by itself.
    pub status: Option<i32>,
    /// What it wrote to standard output.
    pub stdout: String,
    /// What it wrote to standard error.
    pub stderr: String,
    /// Output beyond the limit was dropped.
    pub truncated: bool,
    /// The program was stopped because it ran too long.
    pub timed_out: bool,
}

impl CommandOutput {
    /// Whether the command did what it was asked, as far as its exit status
    /// says.
    pub fn succeeded(&self) -> bool {
        self.status == Some(0) && !self.timed_out
    }

    /// The result as the model reads it.
    pub fn for_model(&self) -> String {
        let mut text = if self.timed_out {
            "The command ran too long and was stopped.".to_string()
        } else {
            match self.status {
                Some(0) => "The command succeeded.".to_string(),
                Some(code) => format!("The command failed with exit status {code}."),
                None => "The command was ended by a signal.".to_string(),
            }
        };
        for (label, stream) in [("Output", &self.stdout), ("Error output", &self.stderr)] {
            let stream = stream.trim_end();
            if stream.is_empty() {
                continue;
            }
            let total = stream.chars().count();
            if total > MAX_OUTPUT_CHARS {
                let shown: String = stream.chars().take(MAX_OUTPUT_CHARS).collect();
                text.push_str(&format!(
                    "\n\n{label} (first {MAX_OUTPUT_CHARS} of {total} characters):\n{shown}"
                ));
            } else {
                text.push_str(&format!("\n\n{label}:\n{stream}"));
            }
        }
        if self.truncated {
            text.push_str("\n\n(The command wrote more than is kept; the rest was dropped.)");
        }
        text
    }
}

/// Runs commands for the agent, and says which need no approval.
pub trait CommandRunner {
    /// The tools that may be run.
    fn tools(&self) -> &[Tool];
    /// Whether the user has marked this very command as safe to run unasked.
    fn is_safe(&self, program: &str, args: &[String]) -> bool;
    /// Runs an approved command. An error means it could not be started.
    fn run(&mut self, approved: &Approved) -> Result<CommandOutput>;
}

/// Whether a command only asks a tool for its own help or version: at most
/// a few plain words naming a subcommand, then `--help`; or `help` followed
/// by such words; or `--version` alone.
///
/// Kept narrow on purpose. `--help` after other options is not counted,
/// because not every program stops at it.
fn asks_for_help(args: &[String]) -> bool {
    let word = |arg: &String| {
        !arg.is_empty()
            && arg.len() <= 40
            && arg.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            && !arg.starts_with('-')
    };
    match args {
        [only] if only == "--version" || only == "--help" => true,
        [first, rest @ ..] if first == "help" => rest.len() <= 4 && rest.iter().all(word),
        [words @ .., last] if last == "--help" => words.len() <= 4 && words.iter().all(word),
        _ => false,
    }
}

/// Whether `args` match one of the user's patterns. In a pattern, `*`
/// stands for exactly one argument and a final `**` for any further
/// arguments, including none; every other word must match exactly.
fn matches(pattern: &[String], args: &[String]) -> bool {
    let (fixed, open) = match pattern.split_last() {
        Some((last, fixed)) if last == "**" => (fixed, true),
        _ => (pattern, false),
    };
    if args.len() < fixed.len() || (!open && args.len() != fixed.len()) {
        return false;
    }
    fixed.iter().zip(args).all(|(word, arg)| word == "*" || word == arg)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|home| !home.is_empty()).map(PathBuf::from)
}

fn is_program(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().is_ok_and(|data| data.is_file() && data.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Finds a program by name: on the `PATH`, then in a few usual folders.
pub fn find(name: &str) -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect::<Vec<_>>());
    let extra = EXTRA_DIRS.iter().filter_map(|dir| match dir.strip_prefix("~/") {
        Some(rest) => home().map(|home| home.join(rest)),
        None => Some(PathBuf::from(dir)),
    });
    on_path
        .unwrap_or_default()
        .into_iter()
        .chain(extra)
        .map(|dir| dir.join(name))
        .find(|path| is_program(path))
}

/// The user's tools, as far as they are installed.
#[derive(Debug, Default)]
pub struct ToolBox {
    tools: Vec<Tool>,
    /// Listed tools that were not found, with the reason.
    pub missing: Vec<String>,
}

impl ToolBox {
    /// Looks up each listed tool. One that is not installed is left out and
    /// noted in `missing`; that is not an error, since a config file may be
    /// shared between machines.
    pub fn from_config(tools: &BTreeMap<String, ToolConfig>) -> ToolBox {
        let mut found = ToolBox::default();
        for (name, tool) in tools {
            let path = if tool.path.is_empty() {
                find(name)
            } else {
                Some(PathBuf::from(&tool.path)).filter(|path| is_program(path))
            };
            match path {
                Some(path) => found.tools.push(Tool {
                    name: name.clone(),
                    path,
                    about: tool.about.clone(),
                    usage: tool.usage.clone(),
                    safe: tool
                        .safe
                        .iter()
                        .map(|pattern| pattern.split_whitespace().map(str::to_string).collect())
                        .collect(),
                    env: tool.env.clone(),
                    timeout: Duration::from_secs(tool.timeout_secs),
                }),
                None if tool.path.is_empty() => found.missing.push(format!("{name}: not installed")),
                None => found.missing.push(format!("{name}: {} is not a program", tool.path)),
            }
        }
        found
    }

    fn tool(&self, name: &str) -> Option<&Tool> {
        self.tools.iter().find(|tool| tool.name == name)
    }
}

/// What a front end needs to give the agent its command-line stage: the
/// user's tools, and the commander's own model if one is configured.
pub struct Setup {
    /// The user's tools, as far as they are installed.
    pub tools: ToolBox,
    /// The model named under `[models.commander]`. `None` leaves the job to
    /// the main model.
    pub commander: Option<Box<dyn crate::llm::Model>>,
    /// How the commander is asked for actions.
    pub mode: crate::config::ToolMode,
}

impl Setup {
    /// Reads the tools and the commander from the configuration. The
    /// commander's model is only built when there is a tool for it to use.
    pub fn from_config(config: &crate::config::Config) -> Result<Setup> {
        let tools = ToolBox::from_config(&config.tools);
        let (commander, mode) = match &config.models.commander {
            Some(model) if !tools.tools.is_empty() => (Some(crate::llm::build(model)?), model.tool_mode),
            _ => (None, config.model.tool_mode),
        };
        Ok(Setup { tools, commander, mode })
    }

    /// One line per listed tool that cannot be used, for the user.
    pub fn notices(&self) -> Vec<String> {
        self.tools.missing.iter().map(|missing| format!("a listed tool cannot be used: {missing}")).collect()
    }
}

/// The date and time on this machine, for the model: the weekday, the local
/// time and its offset from UTC. Without it a model asked about "today" or
/// "the last 24 hours" has to spend a command finding out.
pub fn now_for_model() -> String {
    let local = Command::new("/bin/date")
        .arg("+%A %Y-%m-%d %H:%M %Z (UTC%z)")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|text| !text.is_empty());
    local.unwrap_or_else(|| format!("{} (UTC)", crate::approval::now_rfc3339()))
}

/// Reads up to the limit from a stream, then keeps reading and dropping, so
/// that the program never blocks on a full pipe.
fn drain(mut stream: impl Read) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut buffer = [0u8; 8192];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let room = MAX_OUTPUT_BYTES.saturating_sub(kept.len());
                kept.extend_from_slice(&buffer[..read.min(room)]);
                truncated |= read > room;
            }
        }
    }
    (kept, truncated)
}

impl CommandRunner for ToolBox {
    fn tools(&self) -> &[Tool] {
        &self.tools
    }

    fn is_safe(&self, program: &str, args: &[String]) -> bool {
        let Some(tool) = self.tool(program) else { return false };
        asks_for_help(args) || tool.safe.iter().any(|pattern| matches(pattern, args))
    }

    fn run(&mut self, approved: &Approved) -> Result<CommandOutput> {
        let Action::Run { program, args } = approved.action() else {
            bail!("not a command");
        };
        let tool = self
            .tool(program)
            .with_context(|| format!("{program:?} is not one of the tools that may be run"))?;

        // No shell, and not this process's environment: it may hold keys
        // that are none of the tool's business.
        let mut command = Command::new(&tool.path);
        command.args(args).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for name in BASE_ENV.iter().copied().chain(tool.env.iter().map(String::as_str)) {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command.env("TERM", "dumb").env("NO_COLOR", "1");
        if let Some(home) = home().filter(|home| home.is_dir()) {
            command.current_dir(home);
        }
        let mut child = command.spawn().with_context(|| format!("starting {}", tool.path.display()))?;
        let stdout = child.stdout.take().map(|stream| std::thread::spawn(move || drain(stream)));
        let stderr = child.stderr.take().map(|stream| std::thread::spawn(move || drain(stream)));

        let deadline = Instant::now() + tool.timeout;
        let (status, timed_out) = loop {
            match child.try_wait() {
                Ok(Some(status)) => break (status.code(), false),
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break (None, true);
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(error) => return Err(anyhow!("waiting for {program}: {error}")),
            }
        };
        let collect = |reader: Option<std::thread::JoinHandle<(Vec<u8>, bool)>>| {
            reader.and_then(|reader| reader.join().ok()).unwrap_or_default()
        };
        let ((out, out_cut), (err, err_cut)) = (collect(stdout), collect(stderr));
        Ok(CommandOutput {
            status,
            stdout: String::from_utf8_lossy(&out).into_owned(),
            stderr: String::from_utf8_lossy(&err).into_owned(),
            truncated: out_cut || err_cut,
            timed_out,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clawdive_core::action::Step;
    use clawdive_core::policy::{authorize_in, Authorization, ConfirmMode, Facts};

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    fn tool(path: &str, safe: &[&str]) -> ToolConfig {
        ToolConfig {
            path: path.into(),
            safe: safe.iter().map(|s| s.to_string()).collect(),
            ..ToolConfig::default()
        }
    }

    fn approved(program: &str, args: &[&str]) -> Approved {
        let action =
            Action::Run { program: program.into(), args: args.iter().map(|s| s.to_string()).collect() };
        let step = Step { action, declared_consequential: false, note: None, lands_on: None };
        match authorize_in(ConfirmMode::Risky, step, Facts::command(false), |_, _| true) {
            Authorization::Approved(approved) => approved,
            Authorization::Declined(_) => panic!("the test said yes"),
        }
    }

    #[test]
    fn a_tools_own_help_is_free_and_nothing_dressed_up_as_help_is() {
        for free in [
            "--help",
            "--version",
            "help",
            "help gmail",
            "gmail --help",
            "gmail send --help",
            "help gmail send",
        ] {
            assert!(asks_for_help(&words(free)), "{free}");
        }
        for not in [
            "",
            "gmail send",
            "-h",
            "gmail send --to sam@example.com --help",
            "gmail send --force --help",
            "--help gmail send",
            "help --force",
            "gmail send a b c --help",
            "version",
        ] {
            assert!(!asks_for_help(&words(not)), "{not}");
        }
    }

    #[test]
    fn patterns_match_whole_arguments() {
        let pattern = |text: &str| words(text);
        assert!(matches(&pattern("gmail search *"), &words("gmail search from:sam")));
        assert!(!matches(&pattern("gmail search *"), &words("gmail search")));
        assert!(!matches(&pattern("gmail search *"), &words("gmail search a b")));
        assert!(!matches(&pattern("gmail search *"), &words("gmail send from:sam")));
        // A final ** takes whatever follows, including nothing.
        assert!(matches(&pattern("calendar list **"), &words("calendar list")));
        assert!(matches(&pattern("calendar list **"), &words("calendar list --days 7 --json")));
        assert!(!matches(&pattern("calendar list **"), &words("calendar delete --all")));
        // Elsewhere ** is an ordinary word, and words match whole or not at all.
        assert!(!matches(&pattern("** list"), &words("calendar list")));
        assert!(!matches(&pattern("gmail sea*"), &words("gmail search")));
        assert!(matches(&pattern("status"), &words("status")));
        assert!(!matches(&pattern(""), &words("status")));
        assert!(matches(&pattern(""), &[]));
    }

    #[test]
    fn only_listed_tools_run_and_only_what_was_marked_safe_runs_unasked() {
        let mut listed = BTreeMap::new();
        listed.insert("echo".to_string(), tool("/bin/echo", &["hello *", "list **"]));
        listed.insert("nowhere".to_string(), tool("", &[]));
        listed.insert("notaprogram".to_string(), tool("/etc/hosts", &[]));
        let mut tools = ToolBox::from_config(&listed);
        let names: Vec<&str> = tools.tools().iter().map(|tool| tool.name.as_str()).collect();
        assert_eq!(names, vec!["echo"]);
        assert_eq!(tools.missing.len(), 2, "{:?}", tools.missing);

        assert!(tools.is_safe("echo", &words("hello there")));
        assert!(tools.is_safe("echo", &words("list a b c")));
        assert!(tools.is_safe("echo", &words("--help")));
        assert!(!tools.is_safe("echo", &words("goodbye there")));
        // Nothing is safe for a program that is not listed, help included.
        assert!(!tools.is_safe("rm", &words("--help")));
        assert!(!tools.is_safe("nowhere", &words("--help")));

        let output = tools.run(&approved("echo", &["one", "two words", "$HOME", ";", "ls"])).unwrap();
        assert!(output.succeeded());
        // Arguments arrive as they are: no shell expands or splits them.
        assert_eq!(output.stdout, "one two words $HOME ; ls\n");
        assert!(tools.run(&approved("rm", &["-rf", "x"])).is_err());
        assert!(tools.run(&approved("nowhere", &[])).is_err());
    }

    #[test]
    fn a_command_is_bounded_and_gets_a_small_environment() {
        let mut listed = BTreeMap::new();
        listed.insert(
            "sleep".to_string(),
            ToolConfig { path: "/bin/sleep".into(), timeout_secs: 1, ..ToolConfig::default() },
        );
        listed.insert(
            "false".to_string(),
            tool(if Path::new("/usr/bin/false").exists() { "/usr/bin/false" } else { "/bin/false" }, &[]),
        );
        listed.insert(
            "env".to_string(),
            ToolConfig {
                path: "/usr/bin/env".into(),
                env: vec!["CARGO_PKG_NAME".into()],
                ..ToolConfig::default()
            },
        );
        let mut tools = ToolBox::from_config(&listed);
        assert!(tools.missing.is_empty(), "{:?}", tools.missing);

        let started = Instant::now();
        let slow = tools.run(&approved("sleep", &["30"])).unwrap();
        assert!(slow.timed_out && !slow.succeeded());
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(slow.for_model().contains("ran too long"));

        let failed = tools.run(&approved("false", &[])).unwrap();
        assert_eq!(failed.status, Some(1));
        assert!(failed.for_model().starts_with("The command failed with exit status 1."));

        // Cargo sets many variables for a test; only the named one and the
        // few basics get through.
        let environment = tools.run(&approved("env", &[])).unwrap();
        assert!(environment.stdout.contains("CARGO_PKG_NAME=clawdive"));
        assert!(environment.stdout.contains("TERM=dumb"));
        assert!(!environment.stdout.contains("CARGO_MANIFEST_DIR"));
    }

    #[test]
    fn the_model_is_told_the_day_and_the_time() {
        let now = now_for_model();
        // A weekday, a date, a time and the offset from UTC.
        let weekday = now.split(' ').next().unwrap_or_default();
        assert!(
            ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"].contains(&weekday),
            "{now}"
        );
        assert!(now.contains("(UTC"), "{now}");
        assert!(now.contains(&crate::approval::now_rfc3339()[..4]), "{now}");
    }

    #[test]
    fn long_output_is_cut_for_the_model_and_says_so() {
        let output = CommandOutput {
            status: Some(0),
            stdout: "x".repeat(MAX_OUTPUT_CHARS + 500),
            stderr: "a warning\n".into(),
            truncated: true,
            timed_out: false,
        };
        let text = output.for_model();
        assert!(text.starts_with("The command succeeded."));
        assert!(text.contains(&format!("first {MAX_OUTPUT_CHARS} of {} characters", MAX_OUTPUT_CHARS + 500)));
        assert!(text.contains("Error output:\na warning"));
        assert!(text.ends_with("the rest was dropped.)"));
        assert!(text.chars().count() < MAX_OUTPUT_CHARS + 400);
    }
}
