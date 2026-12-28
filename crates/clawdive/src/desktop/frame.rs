//! The frame around the screen, for an engine that runs in a terminal.
//!
//! In the Mac app, the app draws a glowing frame around the screen for as
//! long as a task has it. An engine started in a terminal (`clawdive run`,
//! `clawdive mcp`) has no window to draw with. Where it is the engine
//! inside `ClawDive.app`, the app's own program sits beside it, and that
//! program draws the frame and nothing else when it is started with
//! `--frame`. It is told what to show on its standard input, and goes when
//! that closes, so a frame cannot outlive the engine that asked for it.
//!
//! Only the program beside this engine is used: it is from the same build
//! and knows `--frame`. An older ClawDive elsewhere on the Mac would not,
//! and would start as a second app.
//!
//! An engine installed by itself, with `cargo install`, has no such
//! neighbour and draws no frame.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// The name of the app's program inside its bundle.
const APP_PROGRAM: &str = "ClawDive";
/// The folder of a bundle that holds its programs.
const PROGRAMS_FOLDER: &str = "MacOS";

/// The program that draws the frame for the engine at `engine`: the app's
/// own, if the engine is the one inside the app. `engine` is followed
/// through links first, since the command on the PATH is usually one.
pub fn helper_beside(engine: &Path) -> Option<PathBuf> {
    let engine = engine.canonicalize().ok()?;
    let folder = engine.parent()?;
    if folder.file_name()? != PROGRAMS_FOLDER {
        return None;
    }
    let helper = folder.join(APP_PROGRAM);
    (helper != engine && helper.is_file()).then_some(helper)
}

/// The frame around the screen while a task has it.
pub struct ScreenFrame {
    /// The program that draws it. `None` where there is none, the user
    /// does not want a frame, or it could not be started.
    helper: Option<PathBuf>,
    drawing: Option<Child>,
}

impl ScreenFrame {
    /// No frame.
    pub fn off() -> ScreenFrame {
        ScreenFrame { helper: None, drawing: None }
    }

    /// The frame drawn by `helper`.
    pub fn drawn_by(helper: Option<PathBuf>) -> ScreenFrame {
        ScreenFrame { helper, drawing: None }
    }

    /// The frame for this engine, if the user wants one and the app's
    /// program is beside it.
    pub fn for_this_engine(wanted: bool) -> ScreenFrame {
        let helper =
            wanted.then(std::env::current_exe).and_then(Result::ok).and_then(|exe| helper_beside(&exe));
        ScreenFrame::drawn_by(helper)
    }

    /// Whether a frame will be drawn once the screen is touched.
    pub fn available(&self) -> bool {
        self.helper.is_some()
    }

    /// The task looks at the screen or acts on it: the frame comes up, and
    /// stays until this is dropped.
    pub fn working(&mut self) {
        if self.drawing.is_some() {
            return;
        }
        let Some(helper) = self.helper.clone() else { return };
        let started = Command::new(&helper)
            .arg("--frame")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match started {
            Ok(mut child) => {
                let told = child
                    .stdin
                    .as_mut()
                    .is_some_and(|input| input.write_all(b"working\n").and_then(|()| input.flush()).is_ok());
                if told {
                    self.drawing = Some(child);
                } else {
                    let _ = child.kill();
                    let _ = child.wait();
                    self.helper = None;
                }
            }
            // A frame that cannot be drawn is not tried again at every
            // step, and is no reason to fail the task.
            Err(_) => self.helper = None,
        }
    }
}

impl Drop for ScreenFrame {
    fn drop(&mut self) {
        if let Some(mut child) = self.drawing.take() {
            // Closing its input is what ends it; the rest is for a
            // program that does not listen.
            drop(child.stdin.take());
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(root: &Path) -> PathBuf {
        let programs = root.join("ClawDive.app").join("Contents").join(PROGRAMS_FOLDER);
        std::fs::create_dir_all(&programs).unwrap();
        programs
    }

    #[test]
    fn the_app_s_program_beside_the_engine_draws_the_frame() {
        let root = tempfile::tempdir().unwrap();
        let programs = bundle(root.path());
        let engine = programs.join("clawdive-engine");
        std::fs::write(&engine, "").unwrap();
        // The bundle without the app's program: a build that went half way.
        assert_eq!(helper_beside(&engine), None);
        std::fs::write(programs.join(APP_PROGRAM), "").unwrap();
        let helper = helper_beside(&engine).unwrap();
        assert_eq!(helper.file_name().unwrap(), APP_PROGRAM);
        // The app's program is not its own helper.
        assert_eq!(helper_beside(&helper), None);
    }

    #[test]
    fn an_engine_installed_by_itself_has_no_frame() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let engine = bin.join("clawdive");
        std::fs::write(&engine, "").unwrap();
        // A program of that name beside it is not the app's: only a
        // bundle's own folder counts.
        std::fs::write(bin.join(APP_PROGRAM), "").unwrap();
        assert_eq!(helper_beside(&engine), None);
        assert_eq!(helper_beside(&bin.join("missing")), None);
        assert!(!ScreenFrame::off().available());
    }

    #[cfg(unix)]
    #[test]
    fn the_command_on_the_path_is_followed_to_the_engine_in_the_app() {
        let root = tempfile::tempdir().unwrap();
        let programs = bundle(root.path());
        std::fs::write(programs.join("clawdive-engine"), "").unwrap();
        std::fs::write(programs.join(APP_PROGRAM), "").unwrap();
        let link = root.path().join("clawdive");
        std::os::unix::fs::symlink(programs.join("clawdive-engine"), &link).unwrap();
        assert!(helper_beside(&link).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn the_frame_is_started_once_told_to_work_and_ends_with_its_owner() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let heard = root.path().join("heard");
        let helper = root.path().join("helper");
        // Stands in for the app: writes down how it was started and what
        // it was told, and that its input closed.
        std::fs::write(
            &helper,
            format!(
                "#!/bin/sh\necho \"started $1\" >> '{0}'\nwhile read line; do echo \"$line\" >> '{0}'; done\n\
                 echo closed >> '{0}'\n",
                heard.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut frame = ScreenFrame::drawn_by(Some(helper));
        assert!(frame.available());
        // Nothing is started before the screen is touched.
        assert!(!heard.exists());
        frame.working();
        frame.working();
        let told = |wanted: &str| {
            for _ in 0..200 {
                if std::fs::read_to_string(&heard).is_ok_and(|text| text == wanted) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            false
        };
        assert!(told("started --frame\nworking\n"), "{:?}", std::fs::read_to_string(&heard));
        let child = frame.drawing.as_ref().unwrap().id();
        drop(frame);
        // Its owner waited for it: it is gone, not left behind.
        assert!(!Path::new(&format!("/proc/{child}")).exists() || cfg!(not(target_os = "linux")));
    }

    #[test]
    fn a_frame_that_cannot_be_started_is_given_up_quietly() {
        let mut frame = ScreenFrame::drawn_by(Some(PathBuf::from("/nonexistent/ClawDive")));
        frame.working();
        assert!(!frame.available());
        frame.working();
    }
}
