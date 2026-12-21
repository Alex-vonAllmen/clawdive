//! Where API keys come from.
//!
//! A key is looked for under the name the configuration gives it, such as
//! `ANTHROPIC_API_KEY`, in three places, in this order:
//!
//! 1. the environment, as before;
//! 2. the macOS Keychain, where `clawdive key set` puts it;
//! 3. the file `env` next to the configuration file, in which the Mac app
//!    used to keep it.
//!
//! The second is what lets ClawDive run without a terminal: a service
//! started at login has no shell to set variables for it.
//!
//! What the Keychain does and does not do here: the key is encrypted with
//! the login password and is not in a file that a backup or a dotfiles
//! repository picks up. It is stored and read through macOS's own
//! `security` tool, so any program running as the same user can ask that
//! tool for it without a prompt. It protects the key at rest, not from
//! other software on the account.

use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};

/// The name under which every key is filed in the Keychain.
const SERVICE: &str = "clawdive";
/// `security` exits with this when there is no such item.
const NOT_FOUND: i32 = 44;

/// Whether `name` can name a key: the form of an environment variable.
pub fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// Whether `value` can be stored: visible ASCII without spaces, quotes or
/// backslashes, which is what API keys are made of. The limit keeps the
/// value from being read as anything but one word by the `security` tool.
pub fn is_storable(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 4096
        && value.chars().all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\'' | '\\' | '`'))
}

/// The macOS Keychain, reached through the system's `security` tool.
#[derive(Debug, Clone)]
pub struct Keychain {
    tool: PathBuf,
    /// A keychain file other than the user's login keychain. For tests.
    file: Option<PathBuf>,
}

impl Keychain {
    /// The user's login keychain.
    pub fn login() -> Keychain {
        Keychain { tool: PathBuf::from("/usr/bin/security"), file: None }
    }

    /// A particular keychain file, reached through a particular tool.
    pub fn at(tool: impl Into<PathBuf>, file: Option<PathBuf>) -> Keychain {
        Keychain { tool: tool.into(), file }
    }

    /// Whether there is a Keychain on this machine.
    pub fn exists(&self) -> bool {
        self.tool.is_file()
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(&self.tool);
        command.args(arguments);
        if let Some(file) = &self.file {
            command.arg(file);
        }
        command.stdin(Stdio::null());
        command
    }

    /// The key stored under `name`, or `None` if there is none.
    pub fn get(&self, name: &str) -> Result<Option<String>> {
        if !is_name(name) {
            bail!("{name:?} is not a name a key can have");
        }
        let output = self
            .command(&["find-generic-password", "-s", SERVICE, "-a", name, "-w"])
            .output()
            .with_context(|| format!("running {}", self.tool.display()))?;
        if output.status.code() == Some(NOT_FOUND) {
            return Ok(None);
        }
        if !output.status.success() {
            bail!("the Keychain could not be read: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Ok((!value.is_empty()).then_some(value))
    }

    /// Stores `value` under `name`, replacing what was there.
    ///
    /// The value is handed to the tool on its standard input, not as an
    /// argument, so it does not show in the list of running processes.
    pub fn set(&self, name: &str, value: &str) -> Result<()> {
        if !is_name(name) {
            bail!("{name:?} is not a name a key can have: use capital letters, digits and underscores");
        }
        if !is_storable(value) {
            bail!(
                "the value has spaces, quotes or other characters an API key does not have; it was not \
                 stored"
            );
        }
        let mut line =
            format!("add-generic-password -U -s {SERVICE} -a {name} -l clawdive:{name} -w {value}");
        if let Some(file) = &self.file {
            let file = file
                .to_str()
                .filter(|path| !path.contains([' ', '"', '\\']))
                .ok_or_else(|| anyhow!("the keychain's path has characters that cannot be passed on"))?;
            line.push(' ');
            line.push_str(file);
        }
        line.push('\n');
        let mut child = Command::new(&self.tool)
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("running {}", self.tool.display()))?;
        child.stdin.take().context("no way to hand over the key")?.write_all(line.as_bytes())?;
        let output = child.wait_with_output()?;
        // The tool reports a failed command in words but not in its exit
        // status, so what counts is whether the key is there afterwards.
        match self.get(name) {
            Ok(Some(stored)) if stored == value => Ok(()),
            _ => bail!(
                "the key could not be stored in the Keychain: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        }
    }

    /// Removes the key stored under `name`. `false` if there was none.
    pub fn remove(&self, name: &str) -> Result<bool> {
        if !is_name(name) {
            bail!("{name:?} is not a name a key can have");
        }
        let output = self
            .command(&["delete-generic-password", "-s", SERVICE, "-a", name])
            .output()
            .with_context(|| format!("running {}", self.tool.display()))?;
        if output.status.code() == Some(NOT_FOUND) {
            return Ok(false);
        }
        if !output.status.success() {
            bail!("the key could not be removed: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(true)
    }
}

/// The file in which the Mac app used to keep keys, as `NAME=value` lines.
pub fn env_file() -> Option<PathBuf> {
    Some(crate::config::default_path()?.with_file_name("env"))
}

/// The value of `name` in the text of an env file. Lines may start with
/// `export`, values may be quoted, and `#` starts a comment line.
pub fn in_env_text(text: &str, name: &str) -> Option<String> {
    text.lines().rev().find_map(|line| {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        let value = line.strip_prefix(name)?.trim_start().strip_prefix('=')?.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\'')))
            .unwrap_or(value);
        (!value.is_empty()).then(|| value.to_string())
    })
}

/// Where a key was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// An environment variable.
    Environment,
    /// The macOS Keychain.
    Keychain,
    /// The `env` file next to the configuration file.
    File,
}

impl Source {
    /// The source in words: "set in the environment".
    pub fn describe(self) -> &'static str {
        match self {
            Source::Environment => "set in the environment",
            Source::Keychain => "in the Keychain",
            Source::File => "in the env file next to the configuration",
        }
    }
}

/// Whether the Keychain is consulted. `CLAWDIVE_KEYCHAIN=off` turns it
/// off, for a session in which it is locked, such as one over SSH.
pub fn keychain_in_use() -> bool {
    cfg!(target_os = "macos") && std::env::var("CLAWDIVE_KEYCHAIN").map_or(true, |value| value != "off")
}

/// Looks `name` up in the environment, then in `keychain`, then in the
/// env file at `file`.
pub fn find_in(name: &str, keychain: Option<&Keychain>, file: Option<&Path>) -> Option<(String, Source)> {
    if name.is_empty() {
        return None;
    }
    let present = |value: String| Some(value.trim().to_string()).filter(|value| !value.is_empty());
    if let Some(value) = std::env::var(name).ok().and_then(present) {
        return Some((value, Source::Environment));
    }
    // A Keychain that is locked or missing is passed over: the key may
    // still be in the file.
    let stored = keychain.filter(|_| is_name(name)).and_then(|keychain| keychain.get(name).ok().flatten());
    if let Some(value) = stored {
        return Some((value, Source::Keychain));
    }
    let text = std::fs::read_to_string(file?).ok()?;
    in_env_text(&text, name).map(|value| (value, Source::File))
}

/// Looks `name` up where keys are kept on this machine. Not remembered:
/// use [`key`] for a key that is used again and again.
pub fn find(name: &str) -> Option<(String, Source)> {
    let keychain = keychain_in_use().then(Keychain::login).filter(Keychain::exists);
    find_in(name, keychain.as_ref(), env_file().as_deref())
}

/// The key named `name`, if there is one. Looked up once per run: asking
/// the Keychain starts a program each time.
pub fn key(name: &str) -> Option<String> {
    static FOUND: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    let mut found = FOUND.get_or_init(Mutex::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    found.entry(name.to_string()).or_insert_with(|| find(name).map(|(value, _)| value)).clone()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn names_and_values_that_can_be_stored() {
        for name in ["ANTHROPIC_API_KEY", "OPENAI_API_KEY", "X", "KEY_2"] {
            assert!(is_name(name), "{name}");
        }
        for name in ["", "lower", "2FA", "WITH SPACE", "A-B", "A;B", &"A".repeat(65)] {
            assert!(!is_name(name), "{name}");
        }
        for value in ["sk-ant-api03-AbC_123", "ghp_abc", "a.b/c+d=e:f~g"] {
            assert!(is_storable(value), "{value}");
        }
        for value in ["", "two words", "quo\"te", "back\\slash", "new\nline", "tick`", "it's", "ümlaut"] {
            assert!(!is_storable(value), "{value:?}");
        }
    }

    #[test]
    fn reads_the_env_file_the_app_wrote() {
        let text =
            "# keys\nOPENAI_API_KEY=sk-one\nexport ANTHROPIC_API_KEY=\"sk-two\"\nEMPTY=\nOPENAI_API_KEY_2=x\n";
        assert_eq!(in_env_text(text, "OPENAI_API_KEY").as_deref(), Some("sk-one"));
        assert_eq!(in_env_text(text, "ANTHROPIC_API_KEY").as_deref(), Some("sk-two"));
        assert_eq!(in_env_text(text, "OPENAI_API_KEY_2").as_deref(), Some("x"));
        assert_eq!(in_env_text(text, "EMPTY"), None);
        assert_eq!(in_env_text(text, "MISSING"), None);
        // A name that is only the start of another is not that other.
        assert_eq!(in_env_text("OPENAI_API_KEY_2=x\n", "OPENAI_API_KEY"), None);
        // The last line for a name counts, as in a shell.
        assert_eq!(in_env_text("A=1\nA=2\n", "A").as_deref(), Some("2"));
    }

    /// A stand-in for `security` that keeps each item as a file in a
    /// directory of its own, so that the calls made to the real tool are
    /// exercised on every platform. An item is given up by emptying its
    /// file; an empty file counts as no item.
    #[cfg(unix)]
    pub(crate) fn stand_in(directory: &Path) -> Keychain {
        use std::os::unix::fs::PermissionsExt;
        let tool = directory.join("security");
        let script = r#"#!/bin/sh
items="$(dirname "$0")/items"
mkdir -p "$items"
account() { while [ $# -gt 0 ]; do [ "$1" = "-a" ] && { echo "$2"; return; }; shift; done; }
value() { while [ $# -gt 0 ]; do [ "$1" = "-w" ] && { echo "$2"; return; }; shift; done; }
run() {
  command="$1"; shift
  item="$items/item-$(account "$@")"
  case "$command" in
    find-generic-password) [ -s "$item" ] || exit 44; cat "$item" ;;
    add-generic-password) [ "$(account "$@")" = "REFUSED" ] && { echo "refused" >&2; return; }
      value "$@" > "$item" ;;
    delete-generic-password) [ -s "$item" ] || exit 44; : > "$item" ;;
  esac
}
if [ "$1" = "-i" ]; then read -r line; run $line; else run "$@"; fi
"#;
        std::fs::write(&tool, script).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        Keychain::at(tool, None)
    }

    #[cfg(unix)]
    #[test]
    fn a_key_is_stored_read_replaced_and_removed() {
        let directory = tempfile::tempdir().unwrap();
        let keychain = stand_in(directory.path());
        assert_eq!(keychain.get("OPENAI_API_KEY").unwrap(), None);
        keychain.set("OPENAI_API_KEY", "sk-first").unwrap();
        assert_eq!(keychain.get("OPENAI_API_KEY").unwrap().as_deref(), Some("sk-first"));
        keychain.set("OPENAI_API_KEY", "sk-second").unwrap();
        assert_eq!(keychain.get("OPENAI_API_KEY").unwrap().as_deref(), Some("sk-second"));
        assert!(keychain.remove("OPENAI_API_KEY").unwrap());
        assert!(!keychain.remove("OPENAI_API_KEY").unwrap());
        assert_eq!(keychain.get("OPENAI_API_KEY").unwrap(), None);

        // Nothing that could be read as more than one word is passed on.
        assert!(keychain.set("OPENAI_API_KEY", "two words").is_err());
        assert!(keychain.set("lower", "x").is_err());
        assert!(keychain.get("A B").is_err());
        // A tool that says it failed, without failing, is not believed.
        let error = keychain.set("REFUSED", "sk-x").unwrap_err().to_string();
        assert!(error.contains("could not be stored"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn the_environment_comes_first_then_the_keychain_then_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let keychain = stand_in(directory.path());
        let file = directory.path().join("env");
        std::fs::write(&file, "CLAWDIVE_TEST_KEY_ORDER=from-file\nCLAWDIVE_TEST_ONLY_FILE=only\n").unwrap();
        let find = |name: &str| find_in(name, Some(&keychain), Some(&file));

        assert_eq!(find("CLAWDIVE_TEST_KEY_ORDER"), Some(("from-file".into(), Source::File)));
        keychain.set("CLAWDIVE_TEST_KEY_ORDER", "from-keychain").unwrap();
        assert_eq!(find("CLAWDIVE_TEST_KEY_ORDER"), Some(("from-keychain".into(), Source::Keychain)));
        std::env::set_var("CLAWDIVE_TEST_KEY_ORDER", " from-environment ");
        assert_eq!(find("CLAWDIVE_TEST_KEY_ORDER"), Some(("from-environment".into(), Source::Environment)));
        std::env::remove_var("CLAWDIVE_TEST_KEY_ORDER");

        assert_eq!(find("CLAWDIVE_TEST_ONLY_FILE"), Some(("only".into(), Source::File)));
        assert_eq!(find("CLAWDIVE_TEST_NOWHERE"), None);
        assert_eq!(find(""), None);
        // Without a Keychain and without a file there is only the environment.
        assert_eq!(find_in("CLAWDIVE_TEST_ONLY_FILE", None, None), None);
    }

    /// The real tool and a real keychain file, on a Mac.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_real_keychain_tool_stores_and_returns_a_key() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("clawdive-test.keychain-db");
        let security = |arguments: &[&str]| {
            Command::new("/usr/bin/security").args(arguments).arg(&file).output().unwrap()
        };
        let created = security(&["create-keychain", "-p", ""]);
        assert!(created.status.success(), "{}", String::from_utf8_lossy(&created.stderr));
        security(&["unlock-keychain", "-p", ""]);

        let keychain = Keychain::at("/usr/bin/security", Some(file.clone()));
        assert!(keychain.exists());
        assert_eq!(keychain.get("CLAWDIVE_TEST_KEY").unwrap(), None);
        keychain.set("CLAWDIVE_TEST_KEY", "sk-test-AbC_123.456/+=").unwrap();
        assert_eq!(keychain.get("CLAWDIVE_TEST_KEY").unwrap().as_deref(), Some("sk-test-AbC_123.456/+="));
        keychain.set("CLAWDIVE_TEST_KEY", "sk-replaced").unwrap();
        assert_eq!(keychain.get("CLAWDIVE_TEST_KEY").unwrap().as_deref(), Some("sk-replaced"));
        assert!(keychain.remove("CLAWDIVE_TEST_KEY").unwrap());
        assert!(!keychain.remove("CLAWDIVE_TEST_KEY").unwrap());
        assert_eq!(keychain.get("CLAWDIVE_TEST_KEY").unwrap(), None);

        security(&["delete-keychain"]);
    }
}
