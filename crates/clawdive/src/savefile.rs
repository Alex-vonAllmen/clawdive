//! Saving what was copied as a file.
//!
//! A task on the screen had no way to write a file. Asked to keep the text
//! of five pages as five files, the model pasted into TextEdit and set out
//! to save from there, a paste, a save dialog, a name, a folder and a
//! format for each, or typed a script into a terminal. With `save`, the
//! text on the clipboard is written to a file in one step.
//!
//! The text goes from the clipboard to the file on this Mac. It is not
//! sent to a model, and the model is told only how much was written.
//!
//! Where a file may go is narrow on purpose: into the user's Downloads,
//! Documents or Desktop folder or a folder inside one, never to a hidden
//! name, never through `..` or a link that leads out, and never as a kind
//! of file that macOS runs or installs when it is opened. The gate decides
//! the rest: the first file into a folder is asked about, a file that is
//! already there every time (see `clawdive_core::policy::file_risk`).

use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

/// The most that is written to one file.
pub const MAX_BYTES: usize = 5 * 1024 * 1024;

/// The folders of the user's home that files may be saved into.
pub const FOLDERS: [&str; 3] = ["Downloads", "Documents", "Desktop"];

/// Kinds of file that do something when they are opened: they are run,
/// installed, or lead somewhere. Text from a clipboard has no business
/// being one.
const OPENED_TO_ACT: &[&str] = &[
    "command",
    "tool",
    "sh",
    "bash",
    "zsh",
    "csh",
    "fish",
    "terminal",
    "app",
    "pkg",
    "mpkg",
    "dmg",
    "jar",
    "scpt",
    "scptd",
    "applescript",
    "workflow",
    "action",
    "shortcut",
    "webloc",
    "inetloc",
    "fileloc",
    "url",
    "plist",
    "mobileconfig",
    "configprofile",
    "prefpane",
    "saver",
    "service",
    "kext",
    "dylib",
];

/// A file that is where a new one is to go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Existing {
    /// Its size.
    pub bytes: u64,
    /// When it was last changed, where the file system says.
    pub modified: Option<SystemTime>,
}

/// Where a file is to be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The file.
    pub path: PathBuf,
    /// The folder it is in, which is what the user's yes is about.
    pub folder: PathBuf,
    /// The path as the user would write it, with `~` for their home.
    pub shown: String,
    /// The file that is there already, if one is.
    pub existing: Option<Existing>,
}

fn shown(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Works out where `written`, a path as the model wrote it, leads, and
/// whether a file may be saved there. The error is in words for the model.
pub fn target(written: &str, home: &Path) -> Result<Target, String> {
    let written = written.trim();
    let allowed = format!(
        "Files are saved into the user's {} folder, or a folder inside one of them. Give the whole path, \
         such as ~/Downloads/notes.txt.",
        FOLDERS.join(", ")
    );
    if written.ends_with('/') {
        return Err(format!("Not saved: {written:?} names a folder, not a file. {allowed}"));
    }
    let path = if let Some(rest) = written.strip_prefix("~/") {
        home.join(rest)
    } else if Path::new(written).is_absolute() {
        PathBuf::from(written)
    } else {
        return Err(format!("Not saved: {written:?} is not a whole path. {allowed}"));
    };
    let Some(root) = FOLDERS.iter().map(|folder| home.join(folder)).find(|root| path.starts_with(root))
    else {
        return Err(format!("Not saved: {written:?} is outside the folders files may go to. {allowed}"));
    };
    // What comes after the folder is the model's to choose, and is held
    // to the rules. The way to the folder is the user's own.
    for part in path.strip_prefix(&root).unwrap_or(&path).components() {
        match part {
            Component::ParentDir => {
                return Err(format!("Not saved: the path may not go up with \"..\". {allowed}"));
            }
            Component::Normal(name) if name.to_string_lossy().starts_with('.') => {
                return Err(format!(
                    "Not saved: {:?} is a hidden name, and hidden files and folders are not written to.",
                    name.to_string_lossy()
                ));
            }
            _ => {}
        }
    }
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(format!("Not saved: {written:?} names no file. {allowed}"));
    };
    if path == root {
        return Err(format!("Not saved: {written:?} names a folder, not a file. {allowed}"));
    }
    let extension = Path::new(name).extension().map(|ext| ext.to_string_lossy().to_lowercase());
    if let Some(extension) = extension.filter(|ext| OPENED_TO_ACT.contains(&ext.as_str())) {
        return Err(format!(
            "Not saved: a file that ends in .{extension} is run, installed or followed when it is opened, \
             and text from the clipboard is not written as one. Use a name for a document, such as .txt, \
             .md, .yaml, .json or .csv."
        ));
    }
    // A link on the way must not lead out of the folder: the part of the
    // path that exists is followed, and has to end up inside it.
    let root_real =
        root.canonicalize().map_err(|_| format!("Not saved: there is no {} folder.", shown(&root, home)))?;
    let mut there = folder;
    while !there.exists() {
        there = match there.parent() {
            Some(parent) => parent,
            None => return Err(format!("Not saved: {written:?} leads nowhere.")),
        };
    }
    let there_real = there.canonicalize().map_err(|error| format!("Not saved: {error}."))?;
    if !there_real.starts_with(&root_real) {
        return Err(format!(
            "Not saved: {} leads out of {} through a link.",
            shown(there, home),
            shown(&root, home)
        ));
    }
    let existing = match std::fs::symlink_metadata(&path) {
        Ok(found) if found.is_file() => {
            Some(Existing { bytes: found.len(), modified: found.modified().ok() })
        }
        Ok(_) => {
            return Err(format!(
                "Not saved: {} is a folder or a link, not a file that can be replaced.",
                shown(&path, home)
            ));
        }
        Err(_) => None,
    };
    Ok(Target { shown: shown(&path, home), folder: folder.to_path_buf(), existing, path })
}

impl Target {
    /// What the user is told beside the action where a file is replaced.
    pub fn caution(&self) -> Option<String> {
        let existing = self.existing.as_ref()?;
        let when = existing
            .modified
            .map(|at| {
                let at: chrono::DateTime<chrono::Local> = at.into();
                format!(", last changed {}", at.format("%-d %B at %H:%M"))
            })
            .unwrap_or_default();
        Some(format!("Note: this replaces the file that is there now, of {} bytes{when}.", existing.bytes))
    }
}

/// Writes `text` to the target, making the folders on the way.
pub fn write(target: &Target, text: &[u8]) -> Result<(), String> {
    if text.len() > MAX_BYTES {
        return Err(format!(
            "the clipboard holds {} bytes, and at most {MAX_BYTES} are written to one file",
            text.len()
        ));
    }
    std::fs::create_dir_all(&target.folder)
        .map_err(|error| format!("the folder {} could not be made: {error}", target.folder.display()))?;
    std::fs::write(&target.path, text).map_err(|error| format!("the file could not be written: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        for folder in FOLDERS {
            std::fs::create_dir_all(home.path().join(folder)).unwrap();
        }
        home
    }

    #[test]
    fn a_file_goes_into_the_users_own_folders_and_nowhere_else() {
        let home = home();
        let to = |written: &str| target(written, home.path());

        let alert = to("~/Downloads/alerts/DatabasePoolError.yaml").unwrap();
        assert_eq!(alert.path, home.path().join("Downloads/alerts/DatabasePoolError.yaml"));
        assert_eq!(alert.folder, home.path().join("Downloads/alerts"));
        assert_eq!(alert.shown, "~/Downloads/alerts/DatabasePoolError.yaml");
        assert_eq!(alert.existing, None);
        assert_eq!(alert.caution(), None);
        // The whole path works as well, and the other two folders.
        let whole = home.path().join("Documents/notes.txt");
        assert_eq!(to(whole.to_str().unwrap()).unwrap().shown, "~/Documents/notes.txt");
        assert!(to("~/Desktop/list.csv").is_ok());

        for (written, why) in [
            ("notes.txt", "is not a whole path"),
            ("~/notes.txt", "outside the folders"),
            ("~/Library/LaunchAgents/x.txt", "outside the folders"),
            ("/etc/hosts", "outside the folders"),
            ("~/Downloads/../.ssh/authorized_keys", "may not go up"),
            ("~/Downloads/.hidden/x.txt", "hidden name"),
            ("~/Documents/.zshrc", "hidden name"),
            ("~/Downloads/", "names a folder"),
            ("~/Downloads", "names a folder"),
            ("~/Downloads/run.command", "run, installed or followed"),
            ("~/Downloads/Profile.MOBILECONFIG", "run, installed or followed"),
            ("~/Desktop/link.webloc", "run, installed or followed"),
        ] {
            let refused = to(written).unwrap_err();
            assert!(refused.starts_with("Not saved:") && refused.contains(why), "{written}: {refused}");
        }
    }

    #[test]
    fn a_file_that_is_there_is_said_to_be_replaced() {
        let home = home();
        let path = home.path().join("Downloads/alerts/a.yaml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "alert: A\n").unwrap();
        let there = target("~/Downloads/alerts/a.yaml", home.path()).unwrap();
        assert_eq!(there.existing.as_ref().unwrap().bytes, 9);
        let caution = there.caution().unwrap();
        assert!(
            caution.starts_with("Note: this replaces the file that is there now, of 9 bytes"),
            "{caution}"
        );
        // A folder of that name is not replaced.
        let refused = target("~/Downloads/alerts", home.path()).unwrap_err();
        assert!(refused.contains("a folder or a link"), "{refused}");
    }

    #[test]
    fn writing_makes_the_folders_and_keeps_to_a_size() {
        let home = home();
        let new = target("~/Downloads/a/b/c.txt", home.path()).unwrap();
        write(&new, b"hello\n").unwrap();
        assert_eq!(std::fs::read(&new.path).unwrap(), b"hello\n");
        let too_much = vec![b'x'; MAX_BYTES + 1];
        assert!(write(&new, &too_much).unwrap_err().contains("at most"));
        assert_eq!(std::fs::read(&new.path).unwrap(), b"hello\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_does_not_lead_a_file_out_of_the_folder() {
        let home = home();
        let outside = home.path().join("elsewhere");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, home.path().join("Downloads/out")).unwrap();
        let refused = target("~/Downloads/out/x.txt", home.path()).unwrap_err();
        assert!(refused.contains("through a link"), "{refused}");
        // A link to a file is not written through either.
        std::fs::write(outside.join("real.txt"), "x").unwrap();
        std::os::unix::fs::symlink(outside.join("real.txt"), home.path().join("Downloads/alias.txt"))
            .unwrap();
        let refused = target("~/Downloads/alias.txt", home.path()).unwrap_err();
        assert!(refused.contains("a folder or a link"), "{refused}");
    }
}
