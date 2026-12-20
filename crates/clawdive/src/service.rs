//! Running the server for other agents at login, without a terminal.
//!
//! `clawdive mcp --http` has so far been something to start in a terminal
//! and leave running. On a Mac that nobody sits at, that means logging in
//! and opening a terminal after every restart. This module hands the job
//! to macOS: a launch agent starts the server when the user logs in,
//! restarts it if it fails, and writes what it says to a log file.
//!
//! Three things are different for a server that macOS starts:
//!
//! * **Permissions.** Screen Recording and Accessibility are granted to
//!   the program that asks, and that is now `clawdive` itself, not a
//!   terminal. They have to be granted once more, to it. With a build that
//!   is not signed with a stable identity they have to be granted again
//!   after every update, because macOS takes the new file for another
//!   program.
//! * **Keys.** There is no shell to set variables. A key comes from the
//!   Keychain (`clawdive key set`) or the env file; see [`crate::secrets`].
//! * **Programs.** There is no shell to set `PATH` either. The `PATH` of
//!   the terminal that installed the service is written into it, so that
//!   `ant` and the user's command-line tools are found as they were there.

use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The name macOS knows the service by.
pub const LABEL: &str = "dev.clawdive.mcp";

/// What the service runs, and with what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The `clawdive` program, by its full path.
    pub program: PathBuf,
    /// A config file other than the usual one.
    pub config: Option<PathBuf>,
    /// An address to listen on other than the configured one.
    pub listen: Option<String>,
    /// The `PATH` the server and the tools it runs will see.
    pub path: String,
    /// Where what the server says is written.
    pub log: PathBuf,
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

impl Plan {
    /// The words of the command the service runs.
    pub fn arguments(&self) -> Vec<String> {
        let mut arguments = vec![self.program.display().to_string(), "mcp".into(), "--http".into()];
        if let Some(config) = &self.config {
            arguments.push("--config".into());
            arguments.push(config.display().to_string());
        }
        if let Some(listen) = &self.listen {
            arguments.push("--listen".into());
            arguments.push(listen.clone());
        }
        arguments
    }

    /// The launch agent's description, as macOS reads it.
    ///
    /// It holds no secret: the token for callers is read from its file and
    /// API keys from the Keychain when the server starts.
    pub fn plist(&self) -> String {
        let arguments: String = self
            .arguments()
            .iter()
            .map(|argument| format!("        <string>{}</string>\n", xml(argument)))
            .collect();
        let log = xml(&self.log.display().to_string());
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
{arguments}    </array>
    <key>EnvironmentVariables</key>
    <dict>
        <key>PATH</key>
        <string>{path}</string>
    </dict>
    <!-- Started at login, and again if it ends with an error; not more
         often than every 30 seconds, so a broken setup does not spin. -->
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>ThrottleInterval</key>
    <integer>30</integer>
    <!-- Only in a session with a screen: there is nothing to control
         in any other. -->
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>StandardOutPath</key>
    <string>{log}</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>
</dict>
</plist>
"#,
            path = xml(&self.path),
        )
    }
}

/// Where the launch agent's description is kept.
pub fn plist_path(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents").join(format!("{LABEL}.plist"))
}

/// Where the service writes what it says.
pub fn log_path(home: &Path) -> PathBuf {
    home.join("Library/Logs/ClawDive/mcp-server.log")
}

/// The user's home directory.
pub fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .context("HOME is not set, so there is no place for the service's files")
}

/// Whether `program` is a place a service should run from. A build in a
/// source tree's `target` directory is replaced by the next build, and
/// macOS then takes it for another program and withdraws its permissions.
pub fn is_build_output(program: &Path) -> bool {
    let mut parts = program.components().map(|part| part.as_os_str().to_string_lossy().into_owned());
    parts.any(|part| part == "target") && program.to_string_lossy().contains("/target/")
}

/// How the service is doing, as far as macOS knows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct State {
    /// The server is running now.
    pub running: bool,
    /// Its process, while it runs.
    pub pid: Option<u32>,
    /// How it ended the last time it ended.
    pub last_exit: Option<i32>,
}

/// Reads what `launchctl print` says about a service.
pub fn parse_state(printed: &str) -> State {
    let field = |name: &str| {
        printed.lines().find_map(|line| {
            let (key, value) = line.trim().split_once('=')?;
            (key.trim() == name).then(|| value.trim().to_string())
        })
    };
    State {
        running: field("state").as_deref() == Some("running"),
        pid: field("pid").and_then(|pid| pid.parse().ok()),
        last_exit: field("last exit code").and_then(|code| code.split_whitespace().next()?.parse().ok()),
    }
}

/// The last `count` lines of the service's log, oldest first.
pub fn log_tail(log: &Path, count: usize) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(log) else { return Vec::new() };
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(count)..].iter().map(|line| (*line).to_string()).collect()
}

/// macOS's own tool for services, and the user it is asked about.
pub struct Launchd {
    tool: PathBuf,
    domain: String,
}

impl Launchd {
    /// The services of the user who is logged in at the screen.
    pub fn for_this_user() -> Result<Launchd> {
        let output = Command::new("/usr/bin/id").arg("-u").output().context("running `id -u`")?;
        let uid = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !output.status.success() || uid.is_empty() || !uid.chars().all(|c| c.is_ascii_digit()) {
            bail!("could not find out which user this is");
        }
        Ok(Launchd { tool: PathBuf::from("/bin/launchctl"), domain: format!("gui/{uid}") })
    }

    fn run(&self, arguments: &[&str]) -> Result<std::process::Output> {
        Command::new(&self.tool)
            .args(arguments)
            .output()
            .with_context(|| format!("running {}", self.tool.display()))
    }

    fn target(&self) -> String {
        format!("{}/{LABEL}", self.domain)
    }

    /// The service's state, or `None` if macOS does not know it.
    pub fn state(&self) -> Result<Option<State>> {
        let output = self.run(&["print", &self.target()])?;
        Ok(output.status.success().then(|| parse_state(&String::from_utf8_lossy(&output.stdout))))
    }

    /// Stops the service and makes macOS forget it. Fine if it was not
    /// known.
    pub fn unload(&self) -> Result<()> {
        self.run(&["bootout", &self.target()])?;
        // Forgetting takes a moment; a service loaded again too soon is
        // refused.
        for _ in 0..20 {
            if self.state()?.is_none() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        bail!("macOS did not let go of the service; try again in a moment")
    }

    /// Makes the service known to macOS, which starts it at once and at
    /// every login from now on.
    pub fn load(&self, plist: &Path) -> Result<()> {
        // A service the user once disabled stays disabled until told otherwise.
        self.run(&["enable", &self.target()])?;
        let plist = plist.to_str().ok_or_else(|| anyhow!("the service file's path is not plain text"))?;
        let output = self.run(&["bootstrap", &self.domain, plist])?;
        if !output.status.success() {
            bail!(
                "macOS did not accept the service: {}. This needs a session at the Mac's screen; over SSH \
                 it does not work",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(())
    }

    /// Stops the server and starts it again, as after a change of settings.
    pub fn restart(&self) -> Result<()> {
        let output = self.run(&["kickstart", "-k", &self.target()])?;
        if !output.status.success() {
            bail!("the service could not be restarted: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> Plan {
        Plan {
            program: "/Users/sam/.cargo/bin/clawdive".into(),
            config: None,
            listen: None,
            path: "/Users/sam/go/bin:/opt/homebrew/bin:/usr/bin:/bin".into(),
            log: "/Users/sam/Library/Logs/ClawDive/mcp-server.log".into(),
        }
    }

    #[test]
    fn the_service_runs_the_http_server_with_the_installing_shells_path() {
        let plan = plan();
        assert_eq!(plan.arguments(), ["/Users/sam/.cargo/bin/clawdive", "mcp", "--http"]);
        let plist = plan.plist();
        assert!(plist.contains("<string>dev.clawdive.mcp</string>"));
        assert!(plist.contains("        <string>/Users/sam/.cargo/bin/clawdive</string>\n        <string>mcp</string>\n        <string>--http</string>\n    </array>"));
        assert!(plist.contains("<string>/Users/sam/go/bin:/opt/homebrew/bin:/usr/bin:/bin</string>"));
        assert_eq!(plist.matches("/Users/sam/Library/Logs/ClawDive/mcp-server.log").count(), 2);
        assert!(plist.contains("<key>RunAtLoad</key>\n    <true/>"));
        // No key, token or other secret goes into the file.
        for word in ["TOKEN", "KEY", "Bearer", "secret"] {
            assert!(!plist.contains(word), "{word}");
        }
    }

    #[test]
    fn other_settings_and_awkward_characters_are_passed_on_whole() {
        let plan = Plan {
            program: "/Applications/Tools & More/clawdive".into(),
            config: Some("/Users/sam/My <configs>/clawdive.toml".into()),
            listen: Some("127.0.0.1:7788".into()),
            ..plan()
        };
        assert_eq!(
            plan.arguments(),
            [
                "/Applications/Tools & More/clawdive",
                "mcp",
                "--http",
                "--config",
                "/Users/sam/My <configs>/clawdive.toml",
                "--listen",
                "127.0.0.1:7788"
            ]
        );
        let plist = plan.plist();
        assert!(plist.contains("<string>/Applications/Tools &amp; More/clawdive</string>"));
        assert!(plist.contains("<string>/Users/sam/My &lt;configs&gt;/clawdive.toml</string>"));
        assert!(!plist.contains("Tools & More"));
    }

    #[test]
    fn the_files_have_their_usual_places() {
        let home = Path::new("/Users/sam");
        assert_eq!(plist_path(home), Path::new("/Users/sam/Library/LaunchAgents/dev.clawdive.mcp.plist"));
        assert_eq!(log_path(home), Path::new("/Users/sam/Library/Logs/ClawDive/mcp-server.log"));
        assert!(is_build_output(Path::new("/Users/sam/Workdir/clawdive/target/release/clawdive")));
        assert!(!is_build_output(Path::new("/Users/sam/.cargo/bin/clawdive")));
        assert!(!is_build_output(Path::new("/usr/local/bin/clawdive")));
    }

    #[test]
    fn reads_what_macos_says_about_the_service() {
        let running = "gui/501/dev.clawdive.mcp = {\n\tactive count = 1\n\tpath = /Users/sam/Library/LaunchAgents/dev.clawdive.mcp.plist\n\tstate = running\n\n\tprogram = /Users/sam/.cargo/bin/clawdive\n\tpid = 4242\n\tlast exit code = (never exited)\n}\n";
        assert_eq!(parse_state(running), State { running: true, pid: Some(4242), last_exit: None });
        let failed = "gui/501/dev.clawdive.mcp = {\n\tstate = spawn scheduled\n\tlast exit code = 1\n}\n";
        assert_eq!(parse_state(failed), State { running: false, pid: None, last_exit: Some(1) });
        assert_eq!(parse_state(""), State::default());
    }

    #[test]
    fn shows_the_end_of_the_log() {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join("mcp-server.log");
        assert!(log_tail(&log, 3).is_empty());
        std::fs::write(&log, "one\ntwo\nthree\nfour\n").unwrap();
        assert_eq!(log_tail(&log, 3), ["two", "three", "four"]);
        assert_eq!(log_tail(&log, 10), ["one", "two", "three", "four"]);
    }

    /// macOS's own checker accepts the file.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_reads_the_service_file() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("service.plist");
        let awkward = Plan { config: Some("/Users/sam/My <configs> & more/c.toml".into()), ..plan() };
        std::fs::write(&file, awkward.plist()).unwrap();
        let checked = Command::new("/usr/bin/plutil").arg("-lint").arg(&file).output().unwrap();
        assert!(checked.status.success(), "{}", String::from_utf8_lossy(&checked.stdout));
        // And reads back what was put in.
        let read = Command::new("/usr/bin/plutil")
            .args(["-extract", "ProgramArguments.4", "raw", "-o", "-"])
            .arg(&file)
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&read.stdout).trim(), "/Users/sam/My <configs> & more/c.toml");
    }
}
