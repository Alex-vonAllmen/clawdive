//! Looking for a newer release, and putting it in place.
//!
//! ClawDive reports nothing to anyone and, left alone, asks nobody whether
//! there is a newer version of it. Looking is something the user does, or
//! switches on: `clawdive update check`, the app's Check for Updates, or
//! `updates` under `[app]`. Then, and only then, one request goes to
//! GitHub for the project's latest release.
//!
//! Installing replaces the app with the one from the release:
//!
//! * The download is checked against the release's own list of checksums.
//!   That shows it arrived whole. It is not a signature: both come from
//!   the same place, and what vouches for them is the connection to GitHub.
//! * The new app has to say that it is the version the release names.
//! * **Who signed it is compared with who signed the app in use.** macOS
//!   ties the Screen Recording and Accessibility permissions to that. An
//!   update signed by someone else, or not signed with an identity at all,
//!   means granting both again, so it is not installed unless the user
//!   says so in so many words.
//! * The app in use is kept beside the new one as `ClawDive.previous.app`.
//!
//! The running app notices that the copy on disk has changed and restarts
//! with it once it is idle; nothing here stops or starts it.

use crate::llm::http::JsonClient;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where the project's latest release is described.
pub const LATEST_RELEASE: &str = "https://api.github.com/repos/Alex-vonAllmen/clawdive/releases/latest";
/// Where its files are downloaded from.
const DOWNLOADS: &str = "https://github.com/Alex-vonAllmen/clawdive/releases/download/";
/// The app in a release, and the list of checksums.
pub const APP_FILE: &str = "ClawDive-macos.zip";
const SUMS_FILE: &str = "SHA256SUMS";
/// The largest download accepted.
const MAX_BYTES: u64 = 400 * 1024 * 1024;
/// The name the app in use is kept under after an update.
pub const PREVIOUS: &str = "ClawDive.previous.app";

/// The address asked for the latest release. `CLAWDIVE_UPDATE_URL` names
/// another, for a copy of the project kept elsewhere and for tests.
pub fn source() -> String {
    std::env::var("CLAWDIVE_UPDATE_URL")
        .ok()
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| LATEST_RELEASE.to_string())
}

/// A release as GitHub describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// Its version, without the `v` of the tag: `0.3.0`.
    pub version: String,
    /// Its page, for a person.
    pub page: String,
    /// When it was published.
    pub published: String,
    /// What it says about itself, cut short.
    pub notes: String,
    /// Where the app is downloaded from, if the release has one.
    pub app: Option<String>,
    /// Where its checksums are.
    pub sums: Option<String>,
}

/// The three numbers of a version, wherever they stand in `text`:
/// `v0.2.0`, `0.2.0 (fc8bfad71)`, `clawdive 0.2.0`.
pub fn numbers(text: &str) -> Option<(u64, u64, u64)> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.')).find_map(|word| {
        let mut parts = word.trim_matches('.').split('.');
        let version = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        parts.next().is_none().then_some(version)
    })
}

/// Whether `latest` is a later version than `current`. A version that
/// cannot be read is never newer.
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (numbers(latest), numbers(current)) {
        (Some(latest), Some(current)) => latest > current,
        _ => false,
    }
}

/// Reads a release from GitHub's description of it. Files are taken only
/// from where `source` allows: the project's own downloads, or, for
/// another source, anywhere that source names.
pub fn release(described: &Value, source: &str) -> Result<Release> {
    let word = |key: &str| described.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let tag = word("tag_name");
    let version =
        numbers(&tag).with_context(|| format!("the latest release has no version in its tag ({tag:?})"))?;
    let trusted = |url: &str| if source == LATEST_RELEASE { url.starts_with(DOWNLOADS) } else { true };
    let file = |name: &str| {
        described.get("assets").and_then(Value::as_array).into_iter().flatten().find_map(|asset| {
            let url = asset.get("browser_download_url").and_then(Value::as_str)?;
            (asset.get("name").and_then(Value::as_str) == Some(name) && trusted(url)).then(|| url.to_string())
        })
    };
    let notes: String = word("body").chars().take(2000).collect();
    Ok(Release {
        version: format!("{}.{}.{}", version.0, version.1, version.2),
        page: word("html_url"),
        published: word("published_at"),
        notes,
        app: file(APP_FILE),
        sums: file(SUMS_FILE),
    })
}

/// What a look for a newer version found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The version in use, as `clawdive --version` gives it.
    pub current: String,
    /// The latest release.
    pub release: Release,
    /// Whether the release is later than the version in use.
    pub newer: bool,
}

impl Found {
    /// Why the release cannot be installed by ClawDive itself, if it
    /// cannot.
    pub fn not_installable(&self) -> Option<&'static str> {
        if self.release.app.is_none() {
            Some("the release has no app in it")
        } else if self.release.sums.is_none() {
            Some("the release has no checksums to check the download against")
        } else if !cfg!(target_os = "macos") {
            Some("the app is for macOS")
        } else {
            None
        }
    }

    /// The finding as JSON, for the app.
    pub fn described(&self) -> Value {
        json!({
            "current": self.current,
            "latest": self.release.version,
            "newer": self.newer,
            "page": self.release.page,
            "published": self.release.published,
            "notes": self.release.notes,
            "installable": self.newer && self.not_installable().is_none(),
            "not_installable": self.not_installable(),
        })
    }
}

/// A client for the few requests an update takes.
pub fn client() -> Result<JsonClient> {
    JsonClient::new(Duration::from_secs(600)).map_err(|error| anyhow!("{error}"))
}

/// Asks for the latest release and compares it with `current`.
pub fn check(client: &JsonClient, current: &str) -> Result<Found> {
    let source = source();
    let headers = [("accept".to_string(), "application/vnd.github+json".to_string())];
    let text = client
        .get_text(&source, &headers)
        .map_err(|error| anyhow!("the latest release could not be looked up: {error}"))?;
    let described: Value =
        serde_json::from_str(&text).context("the description of the latest release is not JSON")?;
    let release = release(&described, &source)?;
    let newer = is_newer(&release.version, current);
    Ok(Found { current: current.to_string(), release, newer })
}

fn sha256_of(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).with_context(|| format!("reading {}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The checksum a list in `shasum` form gives for `name`.
pub fn checksum_for(list: &str, name: &str) -> Option<String> {
    list.lines().find_map(|line| {
        let (sum, file) = line.split_once(char::is_whitespace)?;
        let file = file.trim().trim_start_matches('*');
        (file == name && sum.len() == 64 && sum.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| sum.to_ascii_lowercase())
    })
}

/// Downloads the release's app into `dir` and checks it against the
/// release's checksums. Returns the file.
pub fn fetch(client: &JsonClient, release: &Release, dir: &Path) -> Result<PathBuf> {
    let (app, sums) = match (&release.app, &release.sums) {
        (Some(app), Some(sums)) => (app, sums),
        (None, _) => bail!("release {} has no app in it", release.version),
        (_, None) => bail!("release {} has no checksums to check the download against", release.version),
    };
    let list = client
        .get_text(sums, &[])
        .map_err(|error| anyhow!("the checksums could not be downloaded: {error}"))?;
    let expected = checksum_for(&list, APP_FILE)
        .with_context(|| format!("the release's checksums do not list {APP_FILE}"))?;
    let path = dir.join(APP_FILE);
    let mut reader = client
        .open_stream(app, &[], Duration::from_secs(600))
        .map_err(|error| anyhow!("the app could not be downloaded: {error}"))?;
    let mut file = std::fs::File::create(&path).with_context(|| format!("creating {}", path.display()))?;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = reader.read(&mut buffer).context("the download broke off")?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > MAX_BYTES {
            bail!("the download is larger than {} MB and was given up", MAX_BYTES / (1024 * 1024));
        }
        file.write_all(&buffer[..read]).with_context(|| format!("writing {}", path.display()))?;
    }
    file.sync_all().with_context(|| format!("saving {}", path.display()))?;
    drop(file);
    let found = sha256_of(&path)?;
    if found != expected {
        let _ = std::fs::remove_file(&path);
        bail!(
            "the download does not match the release's checksum (expected {expected}, got {found}); nothing \
             was installed"
        );
    }
    Ok(path)
}

/// Unpacks the downloaded app into `dir` and returns the app in it.
pub fn unpack(archive: &Path, dir: &Path) -> Result<PathBuf> {
    // `ditto` made the archive and keeps what a bundle needs kept.
    let mut command = if cfg!(target_os = "macos") {
        let mut command = std::process::Command::new("/usr/bin/ditto");
        command.args(["-x", "-k"]).arg(archive).arg(dir);
        command
    } else {
        let mut command = std::process::Command::new("unzip");
        command.arg("-q").arg(archive).arg("-d").arg(dir);
        command
    };
    let output = command.output().context("the download could not be unpacked")?;
    if !output.status.success() {
        bail!("the download could not be unpacked: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    let app = dir.join("ClawDive.app");
    if !app.join("Contents/MacOS").is_dir() {
        bail!("the download does not hold ClawDive.app");
    }
    Ok(app)
}

/// The identity an app is signed with, as macOS names it: `ClawDive Dev`,
/// `Developer ID Application: …`. `None` for an app that is not signed
/// with an identity (an ad-hoc signature), or where that cannot be told.
pub fn signed_by(app: &Path) -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let output = std::process::Command::new("/usr/bin/codesign").args(["-dvv"]).arg(app).output().ok()?;
    authority(&String::from_utf8_lossy(&output.stderr))
}

/// The first authority in what `codesign -dvv` prints.
pub fn authority(printed: &str) -> Option<String> {
    printed
        .lines()
        .find_map(|line| line.trim().strip_prefix("Authority="))
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

/// Whether macOS will keep the permissions granted to the app signed by
/// `old` for one signed by `new`: only if both carry the same identity.
/// An app without one is a new app to macOS at every build.
pub fn keeps_permissions(old: Option<&str>, new: Option<&str>) -> bool {
    matches!((old, new), (Some(old), Some(new)) if old == new)
}

/// The version the engine inside `app` says it is.
fn version_inside(app: &Path) -> Option<String> {
    let engine = app.join("Contents/MacOS/clawdive-engine");
    let output = std::process::Command::new(engine).arg("--version").output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Puts `new` where `installed` is, and keeps `installed` beside it as
/// [`PREVIOUS`]. Both have to be on the same volume. If the new app
/// cannot be moved into place, the old one is put back.
pub fn swap(new: &Path, installed: &Path) -> Result<PathBuf> {
    let parent = installed.parent().context("the app in use has no folder around it")?;
    let previous = parent.join(PREVIOUS);
    if previous.exists() {
        std::fs::remove_dir_all(&previous).with_context(|| format!("removing {}", previous.display()))?;
    }
    std::fs::rename(installed, &previous)
        .with_context(|| format!("moving {} out of the way", installed.display()))?;
    if let Err(error) = std::fs::rename(new, installed) {
        // Back to how it was: an app that is gone is worse than an old one.
        let _ = std::fs::rename(&previous, installed);
        return Err(error).with_context(|| format!("moving the new app to {}", installed.display()));
    }
    Ok(previous)
}

/// What an installation did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// The version now in place.
    pub version: String,
    /// Where the app that was in use is kept.
    pub previous: PathBuf,
    /// Whether macOS keeps the permissions granted to the old app.
    pub keeps_permissions: bool,
}

/// Why an update was not installed.
#[derive(Debug)]
pub enum NotInstalled {
    /// The update is signed differently from the app in use, and the user
    /// has not said that this is all right. Carries who signed each.
    SignedDifferently {
        /// The identity of the app in use.
        old: Option<String>,
        /// The identity of the update.
        new: Option<String>,
    },
    /// Anything else.
    Failed(anyhow::Error),
}

impl std::fmt::Display for NotInstalled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let named = |who: &Option<String>| match who {
            Some(who) => format!("signed by {who:?}"),
            None => "not signed with an identity".to_string(),
        };
        match self {
            NotInstalled::SignedDifferently { old, new } => write!(
                f,
                "the update is {} and the app in use is {}. macOS ties the Screen Recording and Accessibility \
                 permissions to who signed an app, so after this update both have to be granted again. It was \
                 not installed; install it yourself to accept that",
                named(new),
                named(old)
            ),
            NotInstalled::Failed(error) => write!(f, "{error:#}"),
        }
    }
}

impl From<anyhow::Error> for NotInstalled {
    fn from(error: anyhow::Error) -> Self {
        NotInstalled::Failed(error)
    }
}

/// Downloads the release in `found`, checks it, and puts it where
/// `installed` is. `accept_new_signature` lets an update through that is
/// signed differently from the app in use.
pub fn install(
    client: &JsonClient,
    found: &Found,
    installed: &Path,
    accept_new_signature: bool,
) -> std::result::Result<Installed, NotInstalled> {
    if !found.newer {
        return Err(anyhow!(
            "{} is in use and the latest release is {}: there is nothing newer to install",
            found.current,
            found.release.version
        )
        .into());
    }
    if let Some(why) = found.not_installable() {
        return Err(anyhow!("release {} cannot be installed from here: {why}", found.release.version).into());
    }
    if installed.extension().and_then(|extension| extension.to_str()) != Some("app")
        || !installed.join("Contents/MacOS").is_dir()
    {
        return Err(anyhow!("{} is not an app", installed.display()).into());
    }
    let parent = installed.parent().context("the app in use has no folder around it")?;
    // Beside the app, so that moving the new one into place is one step
    // on one volume.
    let work = tempfile::Builder::new()
        .prefix(".clawdive-update-")
        .tempdir_in(parent)
        .with_context(|| format!("{} cannot be written to", parent.display()))?;
    let archive = fetch(client, &found.release, work.path())?;
    let new = unpack(&archive, work.path())?;
    // The app has to be the version the release says it is.
    let inside = version_inside(&new).context("the downloaded app does not start")?;
    if numbers(&inside) != numbers(&found.release.version) {
        return Err(anyhow!(
            "the downloaded app says it is {inside}, and the release says {}; nothing was installed",
            found.release.version
        )
        .into());
    }
    let (old_signer, new_signer) = (signed_by(installed), signed_by(&new));
    let keeps = keeps_permissions(old_signer.as_deref(), new_signer.as_deref());
    if !keeps && !accept_new_signature {
        return Err(NotInstalled::SignedDifferently { old: old_signer, new: new_signer });
    }
    let previous = swap(&new, installed)?;
    Ok(Installed { version: found.release.version.clone(), previous, keeps_permissions: keeps })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_wherever_they_stand_and_compared_as_numbers() {
        assert_eq!(numbers("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(numbers("0.2.0 (fc8bfad71)"), Some((0, 2, 0)));
        assert_eq!(numbers("clawdive 1.10.3"), Some((1, 10, 3)));
        assert_eq!(numbers("nightly"), None);
        assert_eq!(numbers("1.2"), None);
        assert!(is_newer("0.10.0", "0.9.9") && is_newer("v1.0.0", "0.2.0 (abc)"));
        assert!(!is_newer("0.2.0", "0.2.0 (fc8bfad71)") && !is_newer("0.1.0", "0.2.0"));
        // What cannot be read is never an update.
        assert!(!is_newer("latest", "0.2.0") && !is_newer("0.3.0", "unknown"));
    }

    #[test]
    fn a_release_is_read_and_its_files_taken_only_from_the_projects_downloads() {
        let described = json!({
            "tag_name": "v0.3.0",
            "html_url": "https://github.com/Alex-vonAllmen/clawdive/releases/tag/v0.3.0",
            "published_at": "2027-01-10T09:00:00Z",
            "body": "x".repeat(5000),
            "assets": [
                {"name": "ClawDive-macos.zip",
                 "browser_download_url": "https://github.com/Alex-vonAllmen/clawdive/releases/download/v0.3.0/ClawDive-macos.zip"},
                {"name": "SHA256SUMS", "browser_download_url": "https://elsewhere.example/SHA256SUMS"},
            ],
        });
        let read = release(&described, LATEST_RELEASE).unwrap();
        assert_eq!(read.version, "0.3.0");
        assert!(read.app.as_deref().unwrap().ends_with("/v0.3.0/ClawDive-macos.zip"));
        assert_eq!(read.sums, None, "a file from somewhere else is not taken");
        assert_eq!(read.notes.chars().count(), 2000);
        // Another source names its own files.
        assert!(release(&described, "http://127.0.0.1:1/latest").unwrap().sums.is_some());
        assert!(release(&json!({"tag_name": "nightly"}), LATEST_RELEASE).is_err());

        let found = Found { current: "0.2.0 (abc)".into(), release: read, newer: true };
        assert_eq!(
            found.not_installable(),
            Some("the release has no checksums to check the download against")
        );
        let told = found.described();
        assert_eq!((told["latest"].as_str(), told["newer"].as_bool()), (Some("0.3.0"), Some(true)));
        assert_eq!(told["installable"], false);
    }

    #[test]
    fn a_checksum_is_found_by_the_files_name() {
        let sum = "a".repeat(64);
        let list =
            format!("{}  clawdive-macos-universal.tar.gz\n{sum}  ClawDive-macos.zip\n", "b".repeat(64));
        assert_eq!(checksum_for(&list, "ClawDive-macos.zip"), Some(sum.clone()));
        assert_eq!(checksum_for(&format!("{sum} *ClawDive-macos.zip"), "ClawDive-macos.zip"), Some(sum));
        assert_eq!(checksum_for(&list, "Other.zip"), None);
        assert_eq!(checksum_for("short  ClawDive-macos.zip", "ClawDive-macos.zip"), None);
    }

    #[test]
    fn permissions_are_kept_only_between_two_apps_signed_with_the_same_identity() {
        let printed = "Executable=/x\nIdentifier=dev.clawdive.app\nAuthority=ClawDive Dev\nSigned Time=…\n";
        assert_eq!(authority(printed), Some("ClawDive Dev".to_string()));
        assert_eq!(authority("Signature=adhoc\nTeamIdentifier=not set\n"), None);
        assert!(keeps_permissions(Some("ClawDive Dev"), Some("ClawDive Dev")));
        assert!(!keeps_permissions(Some("ClawDive Dev"), Some("Developer ID Application: X")));
        // An app without an identity is a new app at every build.
        assert!(!keeps_permissions(Some("ClawDive Dev"), None));
        assert!(!keeps_permissions(None, None));
        let told =
            NotInstalled::SignedDifferently { old: Some("ClawDive Dev".into()), new: None }.to_string();
        assert!(told.contains("the update is not signed with an identity"), "{told}");
        assert!(told.contains("the app in use is signed by \"ClawDive Dev\""), "{told}");
    }

    #[test]
    fn the_new_app_takes_the_old_ones_place_and_the_old_one_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        let app = |name: &str, mark: &str| {
            let path = folder.path().join(name);
            std::fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
            std::fs::write(path.join("Contents/MacOS/mark"), mark).unwrap();
            path
        };
        let read = |path: &Path| std::fs::read_to_string(path.join("Contents/MacOS/mark")).unwrap();
        let installed = app("ClawDive.app", "old");
        // One from an update before this one is in the way.
        app(PREVIOUS, "older");
        std::fs::create_dir_all(folder.path().join("work")).unwrap();
        let new = app("work/ClawDive.app", "new");
        let previous = swap(&new, &installed).unwrap();
        assert_eq!((read(&installed).as_str(), read(&previous).as_str()), ("new", "old"));
        assert!(!new.exists());
        // A new app that is not there: the old one is put back.
        assert!(swap(&folder.path().join("missing.app"), &installed).is_err());
        assert_eq!(read(&installed), "new");
    }
}
