//! One task at a time on one screen.
//!
//! ClawDive can be started in several ways at once: from a terminal, by the
//! Mac app, by a server that runs at login. Two tasks moving the same
//! pointer and typing into the same windows would wreck each other, so each
//! takes this lock for as long as it uses the screen, and a second one is
//! turned away with a message saying who holds it.
//!
//! The lock is a lock on a file, held by the operating system for the
//! process that took it. It is released when the task ends, and also when
//! the process dies, so a crash cannot leave the screen locked.

use anyhow::{bail, Context, Result};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// The screen, held for one task. Dropping it lets the next task in.
#[derive(Debug)]
pub struct DesktopLock {
    file: File,
}

/// Where the lock file is: next to the configuration file.
pub fn default_path() -> Option<PathBuf> {
    Some(crate::config::default_path()?.with_file_name("desktop.lock"))
}

impl DesktopLock {
    /// Takes the screen for `holder`, a few words for whoever is turned
    /// away meanwhile, such as "a task from the Mac app".
    pub fn acquire(path: &Path, holder: &str) -> Result<DesktopLock> {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)
                .with_context(|| format!("creating {}", directory.display()))?;
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .with_context(|| format!("opening {}", path.display()))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                let mut held_by = String::new();
                let _ = file.read_to_string(&mut held_by);
                let held_by = held_by.trim();
                bail!(
                    "another ClawDive task is using this Mac's screen{}. Wait for it to finish, or stop it",
                    if held_by.is_empty() { String::new() } else { format!(" ({held_by})") }
                );
            }
            Err(TryLockError::Error(error)) => {
                return Err(error).with_context(|| format!("locking {}", path.display()));
            }
        }
        // Who holds it, for the message above. Best effort: the lock is
        // what counts.
        let note = format!("{holder}, process {}", std::process::id());
        let _ = file.set_len(0);
        let _ = file.seek(SeekFrom::Start(0));
        let _ = file.write_all(note.as_bytes());
        let _ = file.flush();
        Ok(DesktopLock { file })
    }

    /// Takes the screen at the usual place. `None` where there is no
    /// place for a lock file, which leaves the task unguarded but running.
    pub fn acquire_default(holder: &str) -> Result<Option<DesktopLock>> {
        match default_path() {
            Some(path) => DesktopLock::acquire(&path, holder).map(Some),
            None => Ok(None),
        }
    }
}

impl Drop for DesktopLock {
    fn drop(&mut self) {
        let _ = self.file.set_len(0);
        let _ = self.file.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_task_is_turned_away_until_the_first_is_over() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested").join("desktop.lock");
        let first = DesktopLock::acquire(&path, "a task from the Mac app").unwrap();
        let error = DesktopLock::acquire(&path, "a task from an agent").unwrap_err().to_string();
        assert!(error.contains("another ClawDive task is using this Mac's screen"), "{error}");
        assert!(error.contains("a task from the Mac app, process"), "{error}");
        // Still held after a failed attempt.
        assert!(DesktopLock::acquire(&path, "third").is_err());
        drop(first);
        let second = DesktopLock::acquire(&path, "a task from an agent").unwrap();
        let error = DesktopLock::acquire(&path, "x").unwrap_err().to_string();
        assert!(error.contains("a task from an agent"), "{error}");
        assert!(!error.contains("Mac app"), "{error}");
        drop(second);
    }
}
