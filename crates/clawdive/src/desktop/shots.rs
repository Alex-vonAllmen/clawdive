//! Screenshots without the windows of private apps, for an engine that
//! runs in a terminal.
//!
//! `screencapture` shows whatever is on the screen. So an engine in a
//! terminal has to black out the whole rectangle of a private app's
//! window, also where another window lies over it: nothing vouches that
//! the window in front is not see-through. A password manager left open
//! behind the browser blacks out the browser.
//!
//! The Mac app does better: it takes its screenshots through
//! ScreenCaptureKit and leaves the private apps' windows out of them, so
//! what lies over such a window is shown as it is. Where this engine is
//! the one inside `ClawDive.app`, the app's own program sits beside it and
//! takes screenshots that way when it is started with `--capture`. This is
//! the engine's side of that.
//!
//! The program is started once and asked for each screenshot on its
//! standard input, a line each: `capture` and the private apps' names as a
//! JSON array. It answers on its standard output with `ok WIDTH HEIGHT
//! BYTES` and that many bytes of JPEG, or with `error` and a reason. Its
//! first line says whether it may record the screen: `ready`, or anything
//! else if not.
//!
//! Whatever goes wrong, the engine goes back to `screencapture` and to
//! blacking out whole windows. It does not ask twice: a program that
//! failed once is not started again by this desktop.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use clawdive_core::geometry::Size;

/// How long the program may take to say that it is ready.
const START: Duration = Duration::from_secs(5);
/// How long one screenshot may take.
const SHOT: Duration = Duration::from_secs(8);
/// The largest screenshot that is taken in. A full display as JPEG is a
/// few megabytes at most.
const LARGEST: usize = 64 * 1024 * 1024;

/// One line or one picture from the program.
enum Said {
    Line(String),
    Picture { screen: Size, bytes: Vec<u8> },
}

/// The program while it runs.
struct Running {
    child: Child,
    input: ChildStdin,
    said: Receiver<Said>,
}

impl Drop for Running {
    fn drop(&mut self) {
        // Its input closes with this, which is what ends it; the rest is
        // for a program that does not listen.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Screenshots taken by the app's program beside the engine.
pub struct AppShots {
    /// The program. `None` where there is none or it has failed.
    helper: Option<PathBuf>,
    running: Option<Running>,
    start: Duration,
    shot: Duration,
}

impl AppShots {
    /// None: every screenshot is `screencapture`'s.
    pub fn off() -> AppShots {
        AppShots::taken_by(None)
    }

    /// Taken by `helper`.
    pub fn taken_by(helper: Option<PathBuf>) -> AppShots {
        AppShots { helper, running: None, start: START, shot: SHOT }
    }

    /// Taken by the app's program, if this engine is the one inside the
    /// app.
    pub fn for_this_engine() -> AppShots {
        let helper = std::env::current_exe().ok().and_then(|exe| super::frame::helper_beside(&exe));
        AppShots::taken_by(helper)
    }

    /// With shorter waits, for tests.
    pub fn with_patience(mut self, start: Duration, shot: Duration) -> AppShots {
        self.start = start;
        self.shot = shot;
        self
    }

    /// Whether the program is still asked.
    pub fn available(&self) -> bool {
        self.helper.is_some()
    }

    /// A screenshot of the main display without the windows of the apps
    /// in `without`: the encoded picture and the display's size in the
    /// units input events use. `None` if the program is not there, may not
    /// record the screen, or failed; it is not asked again then.
    pub fn take(&mut self, without: &[String]) -> Option<(Vec<u8>, Size)> {
        let taken = self.ask(without);
        if taken.is_none() {
            self.running = None;
            self.helper = None;
        }
        taken
    }

    fn ask(&mut self, without: &[String]) -> Option<(Vec<u8>, Size)> {
        if self.running.is_none() {
            self.running = Some(self.start()?);
        }
        let shot = self.shot;
        let running = self.running.as_mut()?;
        let names = serde_json::to_string(without).ok()?;
        // The names are one JSON array on one line: a line break inside a
        // name is written as an escape, so it cannot start a second request.
        running.input.write_all(format!("capture {names}\n").as_bytes()).ok()?;
        running.input.flush().ok()?;
        match running.said.recv_timeout(shot) {
            Ok(Said::Picture { screen, bytes }) => Some((bytes, screen)),
            Ok(Said::Line(_)) | Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => None,
        }
    }

    fn start(&self) -> Option<Running> {
        let helper = self.helper.as_ref()?;
        let mut child = spawn(helper)?;
        let (input, output) = (child.stdin.take(), child.stdout.take());
        let (tell, said) = channel();
        let mut running = Running { child, input: input?, said };
        let output = output?;
        std::thread::Builder::new()
            .name("clawdive-shots".into())
            .spawn(move || listen(BufReader::new(output), &tell))
            .ok()?;
        // Its first line says whether it may record the screen. A program
        // that does not know `--capture` says nothing, and is ended when
        // `running` is dropped.
        match running.said.recv_timeout(self.start) {
            Ok(Said::Line(line)) if line == "ready" => Some(running),
            _ => {
                let _ = running.child.kill();
                None
            }
        }
    }
}

/// Whether a window in front may be said to hide a private one behind it.
///
/// Only when the last screenshot left out the windows of exactly the apps
/// that are private now: `left_out` is what it left out, `None` if it was
/// `screencapture`'s. Then no private window is in the picture, and a
/// see-through window in front shows nothing of one. An app that became
/// private since that screenshot is still in it, so nothing is vouched
/// for until the next one.
pub fn vouches(left_out: Option<&[String]>, private: &[String]) -> bool {
    left_out == Some(private)
}

/// Starts the program. A program that was written a moment ago can be
/// busy for an instant, while another process that was started meanwhile
/// still holds it open; that is waited out.
fn spawn(helper: &std::path::Path) -> Option<Child> {
    /// "Text file busy", on macOS and Linux alike.
    const BUSY: i32 = 26;
    for attempt in 0..20 {
        let started = Command::new(helper)
            .arg("--capture")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        match started {
            Ok(child) => return Some(child),
            Err(error) if error.raw_os_error() == Some(BUSY) && attempt < 19 => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return None,
        }
    }
    None
}

/// Reads what the program says until it stops or says something that is
/// not understood.
fn listen(mut output: impl BufRead, tell: &Sender<Said>) {
    loop {
        let mut line = String::new();
        match output.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let line = line.trim_end_matches(['\n', '\r']).to_string();
        let said = match picture_header(&line) {
            Some((screen, length)) => {
                let mut bytes = vec![0; length];
                if output.read_exact(&mut bytes).is_err() {
                    return;
                }
                Said::Picture { screen, bytes }
            }
            None => Said::Line(line),
        };
        if tell.send(said).is_err() {
            return;
        }
    }
}

/// The display's size and the picture's length from `ok WIDTH HEIGHT
/// BYTES`. `None` for any other line, and for sizes no display has.
fn picture_header(line: &str) -> Option<(Size, usize)> {
    let mut words = line.split(' ');
    if words.next()? != "ok" {
        return None;
    }
    let w: u32 = words.next()?.parse().ok()?;
    let h: u32 = words.next()?.parse().ok()?;
    let length: usize = words.next()?.parse().ok()?;
    if words.next().is_some() || w == 0 || h == 0 || length == 0 || length > LARGEST {
        return None;
    }
    Some((Size { w, h }, length))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    /// A stand-in for the app's program: a shell script with this body.
    fn program(folder: &Path, body: &str) -> PathBuf {
        let path = folder.join("ClawDive");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn shots(helper: PathBuf) -> AppShots {
        AppShots::taken_by(Some(helper)).with_patience(Duration::from_secs(5), Duration::from_millis(600))
    }

    #[test]
    fn a_screenshot_is_asked_for_by_name_and_taken_in_whole() {
        let folder = tempfile::tempdir().unwrap();
        let asked = folder.path().join("asked");
        // It answers every request with a picture of six bytes, two of
        // which are a line break, and keeps what it was asked.
        let helper = program(
            folder.path(),
            &format!(
                "[ \"$1\" = --capture ] || exit 3\necho ready\nwhile read -r line; do\n  \
                 printf '%s\\n' \"$line\" >> '{}'\n  printf 'ok 1512 982 6\\nJP\\n\\nEG'\ndone",
                asked.display()
            ),
        );
        let mut shots = shots(helper);
        let private = vec!["Passwords".to_string(), "Odd \"name\"\nwith a break".to_string()];
        let (bytes, screen) = shots.take(&private).unwrap();
        assert_eq!(bytes, b"JP\n\nEG");
        assert_eq!(screen, Size { w: 1512, h: 982 });
        // The same program answers the next one: it is started once.
        assert!(shots.take(&[]).is_some());
        assert!(shots.available());
        drop(shots);
        let asked = std::fs::read_to_string(asked).unwrap();
        let lines: Vec<&str> = asked.lines().collect();
        // One line a request, whatever a name holds.
        assert_eq!(lines.len(), 2, "{asked}");
        let names: Vec<String> = serde_json::from_str(lines[0].strip_prefix("capture ").unwrap()).unwrap();
        assert_eq!(names, private);
        assert_eq!(lines[1], "capture []");
    }

    #[test]
    fn a_program_that_may_not_record_the_screen_is_not_asked() {
        let folder = tempfile::tempdir().unwrap();
        let helper = program(folder.path(), "echo 'ready unpermitted'\nwhile read -r line; do :; done");
        let mut shots = shots(helper);
        assert!(shots.take(&[]).is_none());
        assert!(!shots.available());
    }

    #[test]
    fn a_program_that_fails_is_not_asked_again() {
        let folder = tempfile::tempdir().unwrap();
        let count = folder.path().join("count");
        let helper = program(
            folder.path(),
            &format!(
                "echo started >> '{}'\necho ready\nwhile read -r line; do echo 'error no display'; done",
                count.display()
            ),
        );
        let mut shots = shots(helper);
        assert!(shots.take(&[]).is_none());
        assert!(!shots.available());
        assert!(shots.take(&[]).is_none());
        assert_eq!(std::fs::read_to_string(count).unwrap().lines().count(), 1);
    }

    #[test]
    fn a_program_that_says_nothing_or_goes_away_does_not_hold_the_task_up() {
        let folder = tempfile::tempdir().unwrap();
        // Ready, then silent: the wait for a screenshot ends.
        let silent = program(folder.path(), "echo ready\nsleep 30");
        let began = std::time::Instant::now();
        let mut silent = shots(silent);
        assert!(silent.take(&[]).is_none());
        // It was waited for, and not for long.
        assert!(began.elapsed() >= Duration::from_millis(600), "{:?}", began.elapsed());
        assert!(began.elapsed() < Duration::from_secs(10));
        drop(silent);

        // Gone before it said anything, as an older app would not be: it
        // would start as the app, and say nothing either.
        let gone = program(folder.path(), "exit 0");
        assert!(shots(gone).take(&[]).is_none());

        // Half a picture, then gone.
        let half = program(folder.path(), "echo ready\nread -r line\nprintf 'ok 10 10 100\\nshort'");
        assert!(shots(half).take(&[]).is_none());

        // No program at all.
        let mut none = AppShots::taken_by(Some(folder.path().join("missing")));
        assert!(none.take(&[]).is_none());
        assert!(AppShots::off().take(&[]).is_none());
    }

    #[test]
    fn a_window_in_front_hides_a_private_one_only_if_that_one_is_not_in_the_picture() {
        let private = vec!["Passwords".to_string()];
        // `screencapture` took it: the private window is in the picture.
        assert!(!vouches(None, &private));
        // Taken without the private apps' windows.
        assert!(vouches(Some(&private), &private));
        // An app became private after the picture was taken, as when the
        // privacy check keeps one back: it is still in that picture.
        let more = vec!["Passwords".to_string(), "Mail".to_string()];
        assert!(!vouches(Some(&private), &more));
        assert!(!vouches(Some(&[]), &private));
    }

    #[test]
    fn only_a_well_formed_header_announces_a_picture() {
        assert_eq!(picture_header("ok 1512 982 4096"), Some((Size { w: 1512, h: 982 }, 4096)));
        for line in [
            "ok",
            "ok 1512 982",
            "ok 1512 982 0",
            "ok 0 982 10",
            "ok 1512 982 10 more",
            "ok -1 982 10",
            "ok 1512 982 99999999999",
            "error no display",
            "ready",
            "",
        ] {
            assert_eq!(picture_header(line), None, "{line}");
        }
    }
}
