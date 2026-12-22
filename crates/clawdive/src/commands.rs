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
//!
//! Three tools are built in and need no installing: `fetch` reads a public
//! web page as text and `download` saves one into the Downloads folder (see
//! [`crate::web`]), and `applescript` runs a script through macOS's own
//! `osascript`. They go through the same gate. `fetch` only reads and is
//! never asked about, as loading an address in a browser is not; a download
//! is asked about unless the user said otherwise; a script always is.

use crate::config::{BuiltinsConfig, ToolConfig};
use crate::lists::{Lists, Ruling};
use crate::web;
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

/// A tool that is part of ClawDive, not a program the user installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    /// Read a public web address as text.
    Fetch,
    /// Save a public web address as a file in the Downloads folder.
    Download,
    /// Run an AppleScript, or JavaScript for Automation, with `osascript`.
    AppleScript,
}

/// How long a request of the web tools may take.
const WEB_TIMEOUT: Duration = Duration::from_secs(40);
/// How long a script may run.
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(60);
/// How much of a page `fetch` prints at a time, in characters. Below the
/// limit on a command's output, so that the note about the rest is kept.
const PAGE_CHARS: usize = 10_000;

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
    /// Set for a tool that is built in; `path` is then empty.
    pub builtin: Option<Builtin>,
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
    /// The web address a command would load, if it is one of the tools
    /// that load one. The agent checks it against the user's list of sites
    /// before the command is put to the gate.
    fn web_address(&self, _program: &str, _args: &[String]) -> Option<String> {
        None
    }
    /// Hands the runner the user's lists of sites with this task's answers,
    /// for the redirects a request meets on its way.
    fn use_lists(&mut self, _lists: &Lists) {}
}

/// The address among the arguments of `fetch` or `download`: the first
/// argument that is neither an option nor an option's value.
fn address_arg(args: &[String]) -> Option<&String> {
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--find" | "--from" | "--name" | "--as" => {
                rest.next();
            }
            option if option.starts_with("--") => {}
            _ => return Some(arg),
        }
    }
    None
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
    /// A download needs the user's approval.
    download_asks: bool,
    /// Where downloads go. `None` is the user's Downloads folder.
    pub downloads: Option<PathBuf>,
    /// Lets the web tools reach this machine. For tests, which serve their
    /// pages from it; never set from the configuration.
    pub web_reaches_this_machine: bool,
    /// The user's lists of sites, with the answers of the task that is
    /// running. A redirect is followed only to a site they leave free.
    lists: Lists,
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
                    builtin: None,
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

    /// Adds the built-in tools the user has not switched off. A tool the
    /// user listed under the same name keeps its place.
    pub fn with_builtins(mut self, builtins: &BuiltinsConfig) -> ToolBox {
        self.download_asks = builtins.download_asks;
        let mut add = |name: &str, builtin: Builtin, about: &str, usage: &str| {
            if self.tools.iter().any(|tool| tool.name == name) {
                return;
            }
            self.tools.push(Tool {
                name: name.to_string(),
                path: PathBuf::new(),
                about: about.to_string(),
                usage: usage.to_string(),
                safe: Vec::new(),
                env: Vec::new(),
                timeout: WEB_TIMEOUT,
                builtin: Some(builtin),
            });
        };
        if builtins.web {
            add(
                "fetch",
                Builtin::Fetch,
                "Built in. Reads a public web page or file and prints it as text, with no browser and no \
                 screenshot. It only reads. The user is asked only about a site that is not on their list \
                 of sites, once per task.",
                "fetch URL                the page as text, each link with its address\n\
                 fetch URL --find WORDS   only the lines that contain WORDS, with their neighbours\n\
                 fetch URL --from N       the next part of a long page, starting at character N\n\
                 fetch URL --raw          the source as it is: for feeds, JSON and the like\n\
                 To search the web: fetch https://html.duckduckgo.com/html/?q=WORDS+JOINED+BY+PLUS",
            );
            add(
                "download",
                Builtin::Download,
                "Built in. Saves a public web address as a file in the user's Downloads folder. It never \
                 overwrites a file.",
                "download URL [--name \"File name.md\"] [--as markdown]\n\
                 --as markdown turns a web page, or captions and transcripts (.vtt, .srt), into readable \
                 Markdown before saving.",
            );
        }
        if builtins.applescript && (cfg!(target_os = "macos") || builtins.applescript_anywhere) {
            add(
                "applescript",
                Builtin::AppleScript,
                "Built in. Runs an AppleScript on this Mac: the direct way to ask an app for something or \
                 have it do something it supports, without clicking through it. The user is asked about most scripts. \
                 It is not a way to look at the screen: for what is in the windows of the apps that are \
                 open, send \"use_screen\". Name the app a script works with; a script that goes through \
                 every process, or reads whichever app is in front, is not run while the user keeps apps \
                 private.",
                "applescript SCRIPT       the whole script as one argument; it may have several lines\n\
                 applescript --jxa SCRIPT the same in JavaScript for Automation\n\
                 For example: applescript \"tell application \\\"Safari\\\" to get URL of front document\"",
            );
        }
        self
    }

    fn downloads_folder(&self) -> Result<PathBuf> {
        match &self.downloads {
            Some(folder) => Ok(folder.clone()),
            None => {
                home().map(|home| home.join("Downloads")).context("the Downloads folder could not be found")
            }
        }
    }

    /// Runs a built-in tool. What goes wrong with the request itself is
    /// output for the model to read and act on, not a failure to start.
    fn run_builtin(&self, builtin: Builtin, args: &[String]) -> CommandOutput {
        let result = match builtin {
            Builtin::Fetch => self.fetch(args),
            Builtin::Download => self.download(args),
            Builtin::AppleScript => return script(args),
        };
        match result {
            Ok(stdout) => CommandOutput {
                status: Some(0),
                stdout,
                stderr: String::new(),
                truncated: false,
                timed_out: false,
            },
            Err(error) => CommandOutput {
                status: Some(1),
                stdout: String::new(),
                stderr: format!("{error:#}"),
                truncated: false,
                timed_out: false,
            },
        }
    }

    /// Fetches an address the gate has let through. Where it redirects, the
    /// user's lists decide again: a redirect is followed to a site they
    /// leave free. To one that is blocked it is not, and to one the user
    /// would be asked about neither, since nobody can be asked in the
    /// middle of a request; the model is told the address and can fetch it
    /// itself, which puts the question.
    fn get(&self, address: &str, limit: usize) -> Result<web::Fetched> {
        let may_follow = |to: &web::Address| -> Result<()> {
            let Some(place) = clawdive_core::sites::place(&to.text()) else { return Ok(()) };
            match self.lists.site(&place) {
                Ruling::Free => Ok(()),
                Ruling::Refuse(why) => bail!("the address redirects to {}. {why}", to.text()),
                Ruling::Ask(site) => bail!(
                    "the address redirects to {site}, which is not on the user's list of sites, so the \
                     redirect was not followed. If the task needs it, fetch that address itself: {}",
                    to.text()
                ),
            }
        };
        web::get_where(address, limit, WEB_TIMEOUT, !self.web_reaches_this_machine, &may_follow)
    }

    fn fetch(&self, args: &[String]) -> Result<String> {
        let mut address = None;
        let (mut find, mut from, mut raw) = (None, 0usize, false);
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            match arg.as_str() {
                "--find" => find = Some(rest.next().context("--find needs the words to look for")?.clone()),
                "--from" => {
                    from = rest
                        .next()
                        .and_then(|n| n.parse().ok())
                        .context("--from needs a number of characters")?
                }
                "--raw" => raw = true,
                other if other.starts_with("--") => bail!("fetch has no option {other}"),
                other if address.is_none() => address = Some(other.to_string()),
                other => bail!("fetch takes one address; {other:?} is one too many"),
            }
        }
        let address = address.context("fetch needs an address: fetch https://…")?;
        let fetched = self.get(&address, web::MAX_PAGE_BYTES)?;
        let Ok(body) = std::str::from_utf8(&fetched.body).map(str::to_string).or_else(|error| {
            // A page cut at the limit may end in the middle of a character.
            let valid = error.valid_up_to();
            if valid + 4 >= fetched.body.len() && valid > 0 {
                Ok(String::from_utf8_lossy(&fetched.body[..valid]).into_owned())
            } else {
                Err(error)
            }
        }) else {
            bail!(
                "{} is not text ({}, {} bytes). To keep it, save it with: download {}",
                fetched.address.text(),
                if fetched.kind.is_empty() { "unknown kind" } else { &fetched.kind },
                fetched.body.len(),
                fetched.address.text()
            );
        };
        let text = if raw {
            body
        } else if web::is_captions(&fetched.address, &fetched.kind, &body) {
            web::captions_to_markdown(&body)
        } else if web::is_html(&fetched.kind, &body) {
            web::html_to_text(&body, Some(&fetched.address))
        } else {
            body
        };
        let mut out = format!("From {}", fetched.address.text());
        if fetched.truncated {
            out.push_str(&format!(" (only its first {} MB were read)", web::MAX_PAGE_BYTES / (1024 * 1024)));
        }
        out.push_str("\n\n");
        if let Some(find) = find {
            out.push_str(&web::lines_with(&text, &find, 20));
            return Ok(out);
        }
        let total = text.chars().count();
        if from >= total && total > 0 {
            bail!("the page has only {total} characters");
        }
        let shown: String = text.chars().skip(from).take(PAGE_CHARS).collect();
        let end = from + shown.chars().count();
        out.push_str(&shown);
        if from > 0 || end < total {
            out.push_str(&format!(
                "\n\n(Characters {from} to {end} of {total}.{} To look something up in all of it: fetch {} --find WORDS)",
                if end < total { format!(" The next part: fetch {} --from {end}.", fetched.address.text()) } else { String::new() },
                fetched.address.text()
            ));
        }
        Ok(out)
    }

    fn download(&self, args: &[String]) -> Result<String> {
        let mut address = None;
        let (mut name, mut convert) = (None, false);
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            match arg.as_str() {
                "--name" => name = Some(rest.next().context("--name needs a file name")?.clone()),
                "--as" => match rest.next().map(String::as_str) {
                    Some("markdown" | "md" | "text") => convert = true,
                    other => bail!("--as takes markdown, not {other:?}"),
                },
                other if other.starts_with("--") => bail!("download has no option {other}"),
                other if address.is_none() => address = Some(other.to_string()),
                other => bail!("download takes one address; {other:?} is one too many"),
            }
        }
        let address = address.context("download needs an address: download https://…")?;
        let fetched = self.get(&address, web::MAX_DOWNLOAD_BYTES)?;
        if fetched.truncated {
            bail!("the file is larger than {} MB and was not saved", web::MAX_DOWNLOAD_BYTES / (1024 * 1024));
        }
        let mut content = fetched.body;
        let mut note = "";
        if convert {
            let body = String::from_utf8(content).map_err(|_| {
                anyhow!("it is not text, so it cannot be turned into Markdown; leave out --as")
            })?;
            let converted = if web::is_captions(&fetched.address, &fetched.kind, &body) {
                note = " as paragraphs by speaker";
                web::captions_to_markdown(&body)
            } else if web::is_html(&fetched.kind, &body) {
                note = " as text with its links";
                web::html_to_text(&body, Some(&fetched.address))
            } else {
                body
            };
            content = format!("{}\n", converted.trim_end()).into_bytes();
        }
        // The name asked for, or the last part of the address.
        let from_address = fetched
            .address
            .rest
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or("download")
            .to_string();
        let mut wanted = web::safe_file_name(&name.unwrap_or(from_address));
        if convert && !wanted.to_ascii_lowercase().ends_with(".md") {
            let stem = wanted.rsplit_once('.').map_or(wanted.as_str(), |(stem, _)| stem).to_string();
            wanted = format!("{stem}.md");
        }
        let folder = self.downloads_folder()?;
        std::fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;
        let (stem, extension) = match wanted.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() => (stem.to_string(), format!(".{extension}")),
            _ => (wanted.clone(), String::new()),
        };
        // Never over a file that is there: a number is added instead.
        let mut saved = None;
        for copy in 1..200 {
            let candidate =
                folder.join(if copy == 1 { wanted.clone() } else { format!("{stem} {copy}{extension}") });
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&candidate) {
                Ok(mut file) => {
                    use std::io::Write;
                    file.write_all(&content).with_context(|| format!("writing {}", candidate.display()))?;
                    saved = Some(candidate);
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error).with_context(|| format!("creating {}", candidate.display())),
            }
        }
        let saved = saved.context("too many files of that name are already there")?;
        let mut out = format!(
            "Saved {} bytes from {}{note} to {}",
            content.len(),
            fetched.address.text(),
            saved.display()
        );
        if let Ok(text) = std::str::from_utf8(&content) {
            let start: String = text.chars().take(400).collect();
            out.push_str(&format!("\n\nIt begins:\n{start}"));
        }
        Ok(out)
    }
}

/// Runs a script with `osascript`.
fn script(args: &[String]) -> CommandOutput {
    let failed = |text: &str| CommandOutput {
        status: Some(2),
        stdout: String::new(),
        stderr: text.to_string(),
        truncated: false,
        timed_out: false,
    };
    let (language, script) = match args {
        [script] => (None, script),
        [flag, script] if flag == "--jxa" => (Some("JavaScript"), script),
        _ => {
            return failed(
                "applescript takes the whole script as one argument, with --jxa before it for JavaScript",
            )
        }
    };
    let osascript = Path::new("/usr/bin/osascript");
    if !is_program(osascript) {
        return failed("AppleScript needs macOS: /usr/bin/osascript is not there");
    }
    let mut command = Command::new(osascript);
    if let Some(language) = language {
        command.args(["-l", language]);
    }
    command.arg("-e").arg(script);
    match run_program(command, &[], SCRIPT_TIMEOUT) {
        Ok(output) => output,
        Err(error) => failed(&format!("{error:#}")),
    }
}

/// Starts a program with a small, fixed environment, waits for it up to
/// `timeout` and collects what it writes.
fn run_program(mut command: Command, extra_env: &[String], timeout: Duration) -> Result<CommandOutput> {
    let program = command.get_program().to_string_lossy().into_owned();
    // No shell, and not this process's environment: it may hold keys
    // that are none of the tool's business.
    command.env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for name in BASE_ENV.iter().copied().chain(extra_env.iter().map(String::as_str)) {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.env("TERM", "dumb").env("NO_COLOR", "1");
    if let Some(home) = home().filter(|home| home.is_dir()) {
        command.current_dir(home);
    }
    let mut child = command.spawn().with_context(|| format!("starting {program}"))?;
    let stdout = child.stdout.take().map(|stream| std::thread::spawn(move || drain(stream)));
    let stderr = child.stderr.take().map(|stream| std::thread::spawn(move || drain(stream)));

    let deadline = Instant::now() + timeout;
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
        let mut tools = ToolBox::from_config(&config.tools);
        // CLAWDIVE_BUILTINS=off leaves the built-in tools out whatever the
        // config says: for tests of the screen stage, and for a quick try
        // without them.
        if std::env::var("CLAWDIVE_BUILTINS").map_or(true, |value| value != "off") {
            tools = tools.with_builtins(&config.builtins);
        }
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
        match tool.builtin {
            // Reading a public address is what loading it in a browser is.
            Some(Builtin::Fetch) => true,
            Some(Builtin::Download) => !self.download_asks,
            // A script can do whatever the user can.
            Some(Builtin::AppleScript) => false,
            None => asks_for_help(args) || tool.safe.iter().any(|pattern| matches(pattern, args)),
        }
    }

    fn web_address(&self, program: &str, args: &[String]) -> Option<String> {
        match self.tool(program)?.builtin? {
            Builtin::Fetch | Builtin::Download => address_arg(args).cloned(),
            Builtin::AppleScript => None,
        }
    }

    fn use_lists(&mut self, lists: &Lists) {
        self.lists = lists.clone();
    }

    fn run(&mut self, approved: &Approved) -> Result<CommandOutput> {
        let Action::Run { program, args } = approved.action() else {
            bail!("not a command");
        };
        let tool = self
            .tool(program)
            .with_context(|| format!("{program:?} is not one of the tools that may be run"))?;
        if let Some(builtin) = tool.builtin {
            return Ok(self.run_builtin(builtin, args));
        }
        let mut command = Command::new(&tool.path);
        command.args(args);
        run_program(command, &tool.env, tool.timeout)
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
        let step = Step {
            action,
            declared_consequential: false,
            note: None,
            lands_on: None,
            off_site: None,
            off_app: None,
            caution: None,
        };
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

    /// Serves a few fixed pages from this machine, and returns its address.
    fn serve_pages() -> String {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut request = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                reader.read_line(&mut request).unwrap();
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
                    line.clear();
                }
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                let long: String = (1..=400).map(|n| format!("<p>Line {n} of the long page.</p>")).collect();
                let (status, kind, body): (&str, &str, Vec<u8>) = match path.as_str() {
                    "/page" => (
                        "200 OK",
                        "text/html; charset=utf-8",
                        b"<html><head><title>Show</title></head><body><h1>Episodes</h1>\
                          <a href=\"/ep.vtt\">Transcript</a><script>ignored()</script></body></html>"
                            .to_vec(),
                    ),
                    "/long" => ("200 OK", "text/html", format!("<html><body>{long}</body></html>").into_bytes()),
                    "/feed.xml" => ("200 OK", "application/rss+xml", b"<rss><item><title>One</title></item></rss>".to_vec()),
                    "/ep.vtt" => (
                        "200 OK",
                        "text/vtt",
                        b"WEBVTT\n\n00:01.000 --> 00:02.000\n<v Joe>Hello.\n\n00:02.000 --> 00:03.000\n<v Tracy>Hi, Joe.\n"
                            .to_vec(),
                    ),
                    "/bytes" => ("200 OK", "application/octet-stream", vec![0, 159, 146, 150, 255, 254, 0, 1]),
                    "/moved" => ("302 Found", "text/plain", Vec::new()),
                    _ => ("404 Not Found", "text/plain", b"nothing here".to_vec()),
                };
                let location = if path == "/moved" { "Location: /page\r\n" } else { "" };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{location}Connection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        address
    }

    fn builtins() -> (ToolBox, tempfile::TempDir) {
        let folder = tempfile::tempdir().unwrap();
        let mut tools = ToolBox::default()
            .with_builtins(&BuiltinsConfig { applescript_anywhere: true, ..BuiltinsConfig::default() });
        tools.downloads = Some(folder.path().to_path_buf());
        tools.web_reaches_this_machine = true;
        (tools, folder)
    }

    #[test]
    fn the_built_in_tools_are_offered_and_only_fetch_runs_unasked() {
        let (tools, _folder) = builtins();
        let names: Vec<&str> = tools.tools().iter().map(|tool| tool.name.as_str()).collect();
        assert_eq!(names, ["fetch", "download", "applescript"]);
        assert!(tools.is_safe("fetch", &words("https://example.com")));
        assert!(!tools.is_safe("download", &words("https://example.com/a.vtt")));
        assert!(!tools.is_safe("applescript", &["beep".to_string()]));

        // The user can let downloads through, and switch each kind off.
        let free = ToolBox::default()
            .with_builtins(&BuiltinsConfig { download_asks: false, ..BuiltinsConfig::default() });
        assert!(free.is_safe("download", &words("https://example.com/a.vtt")));
        let none = ToolBox::default().with_builtins(&BuiltinsConfig {
            web: false,
            applescript: false,
            ..BuiltinsConfig::default()
        });
        assert!(none.tools().is_empty());

        // A tool the user listed under the same name keeps its place.
        let mut listed = BTreeMap::new();
        listed.insert("fetch".to_string(), tool("/bin/echo", &[]));
        let own = ToolBox::from_config(&listed).with_builtins(&BuiltinsConfig::default());
        assert_eq!(own.tools().iter().filter(|tool| tool.name == "fetch").count(), 1);
        assert!(own.tool("fetch").unwrap().builtin.is_none());
    }

    #[test]
    fn fetch_reads_a_page_as_text_and_looks_things_up_in_it() {
        let address = serve_pages();
        let (mut tools, _folder) = builtins();
        let mut run = |args: &[&str]| tools.run(&approved("fetch", args)).unwrap();

        let page = run(&[&format!("{address}/page")]);
        assert!(page.succeeded(), "{page:?}");
        assert!(page.stdout.starts_with(&format!("From {address}/page\n\nTitle: Show")), "{}", page.stdout);
        assert!(page.stdout.contains("# Episodes"));
        assert!(page.stdout.contains(&format!("[Transcript]({address}/ep.vtt)")));
        assert!(!page.stdout.contains("ignored"));

        // A redirect is followed, and the address it led to is named.
        let moved = run(&[&format!("{address}/moved")]);
        assert!(moved.stdout.starts_with(&format!("From {address}/page")), "{}", moved.stdout);

        // A long page comes in parts, each saying where the next begins.
        let long = run(&[&format!("{address}/long")]);
        assert!(long.stdout.contains("Line 1 of the long page."));
        assert!(!long.stdout.contains("Line 400 of the long page."));
        assert!(
            long.stdout.contains(&format!("The next part: fetch {address}/long --from 10000.")),
            "{}",
            &long.stdout[long.stdout.len() - 300..]
        );
        let rest = run(&[&format!("{address}/long"), "--from", "10000"]);
        assert!(rest.stdout.contains("Line 400 of the long page."));
        let found = run(&[&format!("{address}/long"), "--find", "Line 399 "]);
        assert!(found.stdout.contains("1 line(s) contain"), "{}", found.stdout);
        assert!(found.stdout.contains("Line 399 of the long page."));

        // Captions read as speech; a feed is left as it is with --raw.
        let captions = run(&[&format!("{address}/ep.vtt")]);
        assert!(captions.stdout.contains("**Joe:** Hello.\n\n**Tracy:** Hi, Joe."), "{}", captions.stdout);
        let feed = run(&[&format!("{address}/feed.xml"), "--raw"]);
        assert!(feed.stdout.contains("<rss><item><title>One</title></item></rss>"));

        // What goes wrong is said in words the model can act on.
        let bytes = run(&[&format!("{address}/bytes")]);
        assert!(!bytes.succeeded());
        assert!(
            bytes.stderr.contains("is not text") && bytes.stderr.contains("download"),
            "{}",
            bytes.stderr
        );
        let missing = run(&[&format!("{address}/nothing")]);
        assert!(missing.stderr.contains("status 404"), "{}", missing.stderr);
        assert!(run(&[]).stderr.contains("needs an address"));
        assert!(run(&["file:///etc/passwd"]).stderr.contains("only http and https"));
    }

    #[test]
    fn fetch_does_not_reach_this_machine_or_the_local_network() {
        let address = serve_pages();
        let mut tools = ToolBox::default().with_builtins(&BuiltinsConfig::default());
        let refused = tools.run(&approved("fetch", &[&format!("{address}/page")])).unwrap();
        assert!(!refused.succeeded());
        assert!(refused.stderr.contains("on this machine or the local network"), "{}", refused.stderr);
        assert!(refused.stdout.is_empty());
    }

    #[test]
    fn download_saves_into_the_downloads_folder_and_never_over_a_file() {
        let address = serve_pages();
        let (mut tools, folder) = builtins();
        let mut run = |args: &[&str]| tools.run(&approved("download", args)).unwrap();

        let saved = run(&[&format!("{address}/ep.vtt"), "--as", "markdown", "--name", "Odd Lots: latest"]);
        assert!(saved.succeeded(), "{saved:?}");
        let file = folder.path().join("Odd Lots- latest.md");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "**Joe:** Hello.\n\n**Tracy:** Hi, Joe.\n");
        assert!(
            saved.stdout.contains("as paragraphs by speaker") && saved.stdout.contains("It begins:"),
            "{}",
            saved.stdout
        );

        // The same again goes beside it, not over it.
        run(&[&format!("{address}/ep.vtt"), "--as", "markdown", "--name", "Odd Lots: latest"]);
        assert!(folder.path().join("Odd Lots- latest 2.md").exists());

        // Without a name the file is called what the address calls it, and
        // without --as it is saved as it came.
        run(&[&format!("{address}/bytes")]);
        assert_eq!(
            std::fs::read(folder.path().join("bytes")).unwrap(),
            vec![0, 159, 146, 150, 255, 254, 0, 1]
        );
        // A name cannot lead out of the folder.
        run(&[&format!("{address}/page"), "--name", "../../outside.html"]);
        assert!(folder.path().join("outside.html").exists());
        assert!(run(&[&format!("{address}/bytes"), "--as", "markdown"]).stderr.contains("not text"));
    }

    #[test]
    fn a_script_is_one_argument_and_needs_a_mac() {
        let (mut tools, _folder) = builtins();
        let two = tools.run(&approved("applescript", &["tell", "me"])).unwrap();
        assert!(two.stderr.contains("one argument"), "{}", two.stderr);
        if !cfg!(target_os = "macos") {
            let asked = tools.run(&approved("applescript", &["return 1 + 1"])).unwrap();
            assert!(asked.stderr.contains("needs macOS"), "{}", asked.stderr);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_script_runs_through_osascript() {
        let (mut tools, _folder) = builtins();
        let sum = tools.run(&approved("applescript", &["return 1 + 1"])).unwrap();
        assert!(sum.succeeded(), "{sum:?}");
        assert_eq!(sum.stdout.trim(), "2");
        let jxa = tools.run(&approved("applescript", &["--jxa", "[1, 2, 3].length"])).unwrap();
        assert_eq!(jxa.stdout.trim(), "3");
        let wrong = tools.run(&approved("applescript", &["this is not a script"])).unwrap();
        assert!(!wrong.succeeded());
    }
}
