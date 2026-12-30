//! Keeping private windows and secrets out of screenshots.
//!
//! Every step sends a screenshot to the model, and with a hosted model that
//! means off this machine. Two things are blanked in it first:
//!
//! * the windows of apps the user keeps private, a password manager above
//!   all, wherever they show on the screen;
//! * text that looks like a secret, where the desktop can read the text in
//!   a screenshot (the Mac app can, on the device).
//!
//! The model is told that parts are blanked, and the agent does not act on
//! a private app: no click into its windows, no typing while it is in
//! front, no opening it.
//!
//! The limits are the redactor's (see [`crate::privacy`]): text is matched
//! by shape, so a password in a sentence or a private conversation in an
//! app that is not on the list passes. And reading text from an image
//! misreads now and then, so a secret on the screen can be missed.

use crate::config::PrivacyConfig;
use crate::desktop::{Area, TextLine, Window};
use crate::privacy::Redactor;
use anyhow::Result;
use clawdive_core::geometry::{ScreenPoint, Size};
use std::collections::BTreeMap;

/// What to keep out of screenshots.
pub struct ScreenGuard {
    /// The private apps as the user wrote them.
    private_apps: Vec<String>,
    /// Finds secrets in text read from the screen. `None` when that is off.
    redactor: Option<Redactor>,
    /// Finds the passwords the agent filled in during this task, which are
    /// looked for whether or not the rest is.
    filled: Redactor,
}

/// How much of the screen private apps' windows take right now.
#[derive(Debug, Clone, PartialEq)]
pub struct Blanked {
    /// The private apps with a window on the screen.
    pub apps: Vec<String>,
    /// The share of the screen their windows take, from 0 to 1.
    pub share: f64,
    /// Whether that is so much that a model has little left to see.
    pub mostly: bool,
}

/// What was kept out of one screenshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Guarded {
    /// Everything that is blanked in the image, in screen units.
    pub blank: Vec<Area>,
    /// The visible parts of private apps' windows: the part of `blank` the
    /// agent does not act on.
    pub private: Vec<(String, Area)>,
    /// The private app whose window is in front of all ordinary windows.
    pub front: Option<String>,
    /// What kind of secret was found in text on the screen, and how often.
    pub secrets: BTreeMap<String, usize>,
    /// The site of the web page in the front window, if the user's lists
    /// keep the agent off it. Its window is part of `blank`.
    pub page: Option<String>,
    /// How many lines of text outside any app's window the privacy check
    /// kept back: a notification, a name on the desktop. Part of `blank`.
    pub withheld: usize,
    /// A private window is blanked also where another app's window lies
    /// over it, because the desktop does not vouch that the one on top
    /// hides it.
    pub under_others: bool,
    /// The windows of private apps take up most of the screen: see
    /// [`Guarded::measure`].
    pub mostly_private: bool,
}

/// The share of the screen in private windows from which on the model is
/// taken to work nearly blind, and the user is told.
const MOSTLY_BLANK: f64 = 0.6;

/// The parts of `area` that `cover` leaves visible: up to four rectangles.
fn uncovered(area: Area, cover: Area) -> Vec<Area> {
    let (left, top, right, bottom) = (area.x, area.y, area.right(), area.bottom());
    let (c_left, c_top, c_right, c_bottom) =
        (cover.x.max(left), cover.y.max(top), cover.right().min(right), cover.bottom().min(bottom));
    if c_left >= c_right || c_top >= c_bottom {
        return vec![area];
    }
    let piece = |x1: i64, y1: i64, x2: i64, y2: i64| {
        (x2 > x1 && y2 > y1).then(|| Area { x: x1, y: y1, w: (x2 - x1) as u32, h: (y2 - y1) as u32 })
    };
    [
        piece(left, top, right, c_top),
        piece(left, c_bottom, right, bottom),
        piece(left, c_top, c_left, c_bottom),
        piece(c_right, c_top, right, c_bottom),
    ]
    .into_iter()
    .flatten()
    .collect()
}

impl ScreenGuard {
    /// A guard for the user's settings.
    pub fn new(config: &PrivacyConfig) -> Result<ScreenGuard> {
        let redactor = if config.redact_screen {
            Some(Redactor::new(&PrivacyConfig { redact: true, ..config.clone() })?)
        } else {
            None
        };
        let filled = Redactor::new(&PrivacyConfig { redact: false, patterns: Vec::new(), ..config.clone() })?;
        Ok(ScreenGuard { private_apps: config.private_apps.clone(), redactor, filled })
    }

    /// Has a password the agent filled in blanked from now on wherever it
    /// is read on the screen.
    pub fn also_blank(&mut self, password: &crate::credentials::Secret) {
        self.filled.also_blank(password);
    }

    /// Treats `app` as private from now on: the privacy check found
    /// something private in it, and it was not let through.
    pub fn also_private(&mut self, app: &str) {
        if !self.is_private(app, "") {
            self.private_apps.push(app.to_string());
        }
    }

    /// The apps whose windows must not be in a screenshot.
    pub fn private_apps(&self) -> &[String] {
        &self.private_apps
    }

    /// Whether the app macOS calls `app`, with the bundle identifier `id`,
    /// is one the user keeps private. An entry of the list is a name or an
    /// identifier; both are compared without regard to case, and a
    /// trailing `.app` is ignored. `id` is empty where it is not known.
    pub fn is_private(&self, app: &str, id: &str) -> bool {
        self.private_apps.iter().any(|private| clawdive_core::apps::names(private, app, id))
    }

    /// Whether the window list is needed for a screenshot.
    pub fn wants_windows(&self) -> bool {
        !self.private_apps.is_empty()
    }

    /// How much of the screen is blanked for the windows of private apps,
    /// as a task would find it now.
    pub fn blanked(&self, windows: &[Window], screen: Size) -> Blanked {
        let mut guarded = Guarded::default();
        self.windows(windows, screen, &mut guarded);
        guarded.measure(screen);
        let mut apps: Vec<String> = Vec::new();
        for (app, _) in &guarded.private {
            if !apps.contains(app) {
                apps.push(app.clone());
            }
        }
        Blanked { apps, share: guarded.private_share(screen), mostly: guarded.mostly_private }
    }

    /// Whether text on the screen is checked for secrets.
    pub fn wants_text(&self) -> bool {
        self.redactor.is_some() || self.filled.has_filled()
    }

    /// Marks the visible parts of private apps' windows. `windows` are in
    /// front-to-back order.
    ///
    /// A window in front hides what is behind it only if the desktop
    /// vouches that it does (`covers`). Otherwise the private window is
    /// blanked in full: a see-through window in front must not uncover it.
    pub fn windows(&self, windows: &[Window], screen: Size, into: &mut Guarded) {
        let whole = Area { x: 0, y: 0, w: screen.w, h: screen.h };
        into.front = windows
            .iter()
            .find(|window| window.ordinary)
            .filter(|w| self.is_private(&w.app, &w.id))
            .map(|w| w.app.clone());
        for (index, window) in windows.iter().enumerate() {
            if !self.is_private(&window.app, &window.id) {
                continue;
            }
            let Some(on_screen) = window.area.within(whole) else { continue };
            let mut visible = vec![on_screen];
            for front in &windows[..index] {
                if self.is_private(&front.app, &front.id) {
                    continue;
                }
                if front.covers {
                    visible = visible.into_iter().flat_map(|piece| uncovered(piece, front.area)).collect();
                } else if front.ordinary && front.area.within(on_screen).is_some() {
                    into.under_others = true;
                }
            }
            for piece in visible {
                into.blank.push(piece);
                into.private.push((window.app.clone(), piece));
            }
        }
    }

    /// Marks the lines of text on the screen that hold what looks like a
    /// secret. A line is blanked whole.
    pub fn text(&self, lines: &[TextLine], into: &mut Guarded) {
        for line in lines {
            let mut found = match &self.redactor {
                Some(redactor) => redactor.redact(&line.text).found,
                None => BTreeMap::new(),
            };
            // A password the agent filled in, shown in clear after all.
            if self.filled.shows_filled(&line.text) {
                *found.entry("stored credential".to_string()).or_default() += 1;
            }
            if found.is_empty() {
                continue;
            }
            into.blank.push(line.area);
            for (label, count) in found {
                *into.secrets.entry(label).or_default() += count;
            }
        }
    }
}

impl Guarded {
    /// The private apps with something visible, each once, in the order
    /// their windows are stacked.
    fn apps(&self) -> Vec<&str> {
        let mut apps: Vec<&str> = Vec::new();
        for (app, _) in &self.private {
            if !apps.contains(&app.as_str()) {
                apps.push(app);
            }
        }
        apps
    }

    /// How much of the screen the windows of private apps take up, from 0
    /// to 1. Counted on a grid of points, so that windows that overlap are
    /// not counted twice.
    pub fn private_share(&self, screen: Size) -> f64 {
        const GRID: u32 = 24;
        if self.private.is_empty() || screen.w == 0 || screen.h == 0 {
            return 0.0;
        }
        let mut inside = 0u32;
        for row in 0..GRID {
            for column in 0..GRID {
                let point = ScreenPoint {
                    x: ((2 * u64::from(column) + 1) * u64::from(screen.w) / u64::from(2 * GRID)) as u32,
                    y: ((2 * u64::from(row) + 1) * u64::from(screen.h) / u64::from(2 * GRID)) as u32,
                };
                if self.private_at(point).is_some() {
                    inside += 1;
                }
            }
        }
        f64::from(inside) / f64::from(GRID * GRID)
    }

    /// Works out whether private windows take up most of `screen`, for what
    /// the model is told with the screenshot. Called once the windows are
    /// marked.
    pub fn measure(&mut self, screen: Size) {
        self.mostly_private = self.private_share(screen) >= MOSTLY_BLANK;
    }

    /// What the user is told when private windows leave the model little
    /// to see, with what to do about it. `None` while most of the screen
    /// is left.
    pub fn blind_warning(&self, screen: Size) -> Option<String> {
        if self.private_share(screen) < MOSTLY_BLANK {
            return None;
        }
        let apps = self.apps().join(", ");
        let mut text = format!(
            "the windows of {apps} take up most of the screen, and all of that is blanked: little is left for the model to see. Hide or quit {apps} for this task."
        );
        if self.under_others {
            text.push_str(
                " A window lying over them does not help here: an engine run from a terminal blanks a private app's window whole, because it cannot tell whether the window on top is see-through. The Mac app leaves private apps out of its screenshots and sees past them.",
            );
        }
        Some(text)
    }

    /// The private app that owns the screen at `point`, if one does.
    pub fn private_at(&self, point: ScreenPoint) -> Option<&str> {
        self.private.iter().find(|(_, area)| area.contains(point)).map(|(app, _)| app.as_str())
    }

    /// What was kept back, for the user: "the windows of 1Password; 1
    /// GitHub token". `None` if nothing was.
    pub fn summary(&self) -> Option<String> {
        let mut parts = Vec::new();
        let apps = self.apps();
        if !apps.is_empty() {
            parts.push(format!("the windows of {}", apps.join(", ")));
        }
        if let Some(site) = &self.page {
            parts.push(format!("the page of {site}"));
        }
        for (label, count) in &self.secrets {
            parts.push(if *count == 1 { format!("1 {label}") } else { format!("{count} × {label}") });
        }
        match self.withheld {
            0 => {}
            1 => parts.push("1 line the privacy check kept back".to_string()),
            lines => parts.push(format!("{lines} lines the privacy check kept back")),
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }

    /// What the model is told with a screenshot that has blanked parts.
    pub fn note_for_model(&self) -> Option<String> {
        let apps = self.apps();
        let mut parts = Vec::new();
        if !apps.is_empty() {
            parts.push(format!(
                "the windows of {}, which the user keeps private (you cannot click into them, type into \
                 them or open them; work in another app)",
                apps.join(", ")
            ));
        }
        if let Some(site) = &self.page {
            parts.push(format!(
                "the browser window in front, which shows a page of {site}, a site you may not use (leave \
                 it with the keyboard: cmd+[ goes back, cmd+w closes the tab, and cmd+l followed by an \
                 address and Return loads another page)"
            ));
        }
        if !self.secrets.is_empty() {
            parts.push("text that looks like a password, key or other secret".to_string());
        }
        if self.withheld > 0 {
            parts.push("text that a privacy check on the user's Mac kept back".to_string());
        }
        (!parts.is_empty()).then(|| {
            let mut note = format!(
                "Black rectangles in this screenshot are not on the real screen. They cover {}. Do not \
                 try to uncover or guess what is under them.",
                parts.join(", and ")
            );
            // A model that sees almost nothing looks for a way to see,
            // and the ways there are rearrange the user's Mac.
            if self.mostly_private {
                note.push_str(&format!(
                    " The private windows take up most of the screen, so you can see little of it. Do not \
                     get around that by moving or resizing windows, switching desktops, opening Mission \
                     Control or opening further windows: that rearranges the user's Mac. If you cannot do \
                     the task without seeing, use \"ask\" to have the user hide or quit {}, and carry on \
                     when they say they have.",
                    apps.join(", ")
                ));
            }
            note
        })
    }
}

/// Paints `areas`, given in screen units, black on an image of that screen.
/// Each rectangle is grown to whole pixels, so nothing shows at its edge.
pub fn blank(image: &mut image::RgbImage, screen: Size, areas: &[Area]) {
    let (width, height) = (i64::from(image.width()), i64::from(image.height()));
    if screen.w == 0 || screen.h == 0 {
        return;
    }
    let (across, down) = (i64::from(screen.w), i64::from(screen.h));
    for area in areas {
        let left = (area.x * width).div_euclid(across).clamp(0, width);
        let top = (area.y * height).div_euclid(down).clamp(0, height);
        let right = (area.right() * width + across - 1).div_euclid(across).clamp(0, width);
        let bottom = (area.bottom() * height + down - 1).div_euclid(down).clamp(0, height);
        for y in top..bottom {
            for x in left..right {
                image.put_pixel(x as u32, y as u32, image::Rgb([0, 0, 0]));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Size = Size { w: 1000, h: 800 };

    fn guard(apps: &[&str]) -> ScreenGuard {
        let config = PrivacyConfig {
            private_apps: apps.iter().map(|app| (*app).to_string()).collect(),
            ..PrivacyConfig::default()
        };
        ScreenGuard::new(&config).unwrap()
    }

    fn window(app: &str, x: i64, y: i64, w: u32, h: u32, covers: bool) -> Window {
        Window { app: app.into(), id: String::new(), area: Area { x, y, w, h }, covers, ordinary: true }
    }

    fn area(x: i64, y: i64, w: u32, h: u32) -> Area {
        Area { x, y, w, h }
    }

    #[test]
    fn how_much_is_blanked_now_can_be_asked_before_a_task() {
        // A self-test ran blind three times because a private app's window
        // covered the screen; this is what it asks before it starts.
        let guard = guard(&["Passwords"]);
        let covered = guard.blanked(
            &[window("Passwords", 0, 0, 1000, 760, true), window("Safari", 100, 100, 300, 300, true)],
            SCREEN,
        );
        assert_eq!(covered.apps, vec!["Passwords".to_string()]);
        assert!(covered.mostly && covered.share > 0.9, "{covered:?}");

        // A small private window is named, and leaves enough to see.
        let corner = guard.blanked(&[window("Passwords", 0, 0, 200, 200, true)], SCREEN);
        assert_eq!(corner.apps, vec!["Passwords".to_string()]);
        assert!(!corner.mostly && corner.share < 0.1, "{corner:?}");

        // None on the screen, or none kept private: nothing is blanked.
        let none = guard.blanked(&[window("Safari", 0, 0, 1000, 800, true)], SCREEN);
        assert_eq!(none, Blanked { apps: vec![], share: 0.0, mostly: false });
    }

    fn total(areas: &[Area]) -> u64 {
        areas.iter().map(|area| u64::from(area.w) * u64::from(area.h)).sum()
    }

    #[test]
    fn a_private_window_is_blanked_wherever_it_shows() {
        let guard = guard(&["1Password"]);
        let mut guarded = Guarded::default();
        let windows = [window("Safari", 0, 0, 600, 800, true), window("1password", 500, 100, 400, 300, true)];
        guard.windows(&windows, SCREEN, &mut guarded);
        // Safari is in front and covers the left 100 points of it.
        assert_eq!(guarded.blank, vec![area(600, 100, 300, 300)]);
        assert_eq!(guarded.private_at(ScreenPoint { x: 700, y: 200 }), Some("1password"));
        assert_eq!(guarded.private_at(ScreenPoint { x: 550, y: 200 }), None);
        assert_eq!(guarded.front, None);
        assert_eq!(guarded.summary().as_deref(), Some("the windows of 1password"));
        assert!(guarded.note_for_model().unwrap().contains("which the user keeps private"));
    }

    #[test]
    fn a_window_in_front_uncovers_nothing_unless_the_desktop_vouches_for_it() {
        let guard = guard(&["Signal"]);
        let mut guarded = Guarded::default();
        // A see-through overlay across the whole screen, in front.
        let windows = [window("Overlay", 0, 0, 1000, 800, false), window("Signal", 100, 100, 300, 200, true)];
        guard.windows(&windows, SCREEN, &mut guarded);
        assert_eq!(guarded.blank, vec![area(100, 100, 300, 200)]);
    }

    #[test]
    fn private_windows_over_most_of_the_screen_are_called_out() {
        let guard = guard(&["Passwords"]);
        // As an engine in a terminal sees it: TextEdit lies over the
        // password manager's large window, and nothing vouches that it
        // hides it.
        let mut guarded = Guarded::default();
        let windows =
            [window("TextEdit", 200, 100, 500, 400, false), window("Passwords", 0, 30, 1000, 770, true)];
        guard.windows(&windows, SCREEN, &mut guarded);
        assert!(guarded.under_others);
        assert!(guarded.private_share(SCREEN) > 0.9);
        let warning = guarded.blind_warning(SCREEN).unwrap();
        assert!(warning.contains("the windows of Passwords take up most of the screen"), "{warning}");
        assert!(warning.contains("A window lying over them does not help here"), "{warning}");
        // Written as one sentence after another, with single spaces.
        assert!(!warning.contains("  "), "{warning:?}");
        // The model is told not to rearrange the Mac to see past them, and
        // what to do instead. Without the measure it is not.
        assert!(!guarded.note_for_model().unwrap().contains("Mission Control"));
        guarded.measure(SCREEN);
        let note = guarded.note_for_model().unwrap();
        assert!(
            note.contains("Do not get around that by moving or resizing windows, switching desktops"),
            "{note}"
        );
        assert!(note.contains("use \"ask\" to have the user hide or quit Passwords"), "{note}");
        assert!(!note.contains("  "), "{note:?}");

        // As the app sees it: the window on top is vouched for, and what
        // is left of the private one is a frame around it.
        let mut guarded = Guarded::default();
        let windows =
            [window("TextEdit", 0, 30, 1000, 700, true), window("Passwords", 0, 30, 1000, 770, true)];
        guard.windows(&windows, SCREEN, &mut guarded);
        assert!(!guarded.under_others);
        assert!(guarded.private_share(SCREEN) < 0.2);
        assert_eq!(guarded.blind_warning(SCREEN), None);
        guarded.measure(SCREEN);
        assert!(!guarded.note_for_model().unwrap().contains("Mission Control"));

        // In front of everything and large: said, without the part about
        // windows on top, since there are none.
        let mut guarded = Guarded::default();
        guard.windows(&[window("Passwords", 0, 30, 1000, 770, true)], SCREEN, &mut guarded);
        let warning = guarded.blind_warning(SCREEN).unwrap();
        assert!(!warning.contains("lying over them"), "{warning}");

        // A small private window is no reason to say anything, and two
        // that overlap are not counted twice.
        let mut guarded = Guarded::default();
        let windows = [window("Passwords", 0, 0, 500, 400, true), window("Passwords", 0, 0, 500, 400, true)];
        guard.windows(&windows, SCREEN, &mut guarded);
        assert!((guarded.private_share(SCREEN) - 0.25).abs() < 0.03, "{}", guarded.private_share(SCREEN));
        assert_eq!(guarded.blind_warning(SCREEN), None);
        assert_eq!(Guarded::default().private_share(SCREEN), 0.0);
    }

    #[test]
    fn a_window_in_the_middle_leaves_the_rest_blanked() {
        let guard = guard(&["Signal"]);
        let mut guarded = Guarded::default();
        let windows = [window("Notes", 200, 200, 100, 100, true), window("Signal", 100, 100, 300, 300, true)];
        guard.windows(&windows, SCREEN, &mut guarded);
        // Everything of Signal's 300x300 except the 100x100 under Notes.
        assert_eq!(total(&guarded.blank), 300 * 300 - 100 * 100);
        for (x, y, private) in [(150, 150, true), (250, 250, false), (350, 250, true), (250, 350, true)] {
            assert_eq!(guarded.private_at(ScreenPoint { x, y }).is_some(), private, "({x}, {y})");
        }
        // The pieces do not overlap.
        for (index, a) in guarded.blank.iter().enumerate() {
            for b in &guarded.blank[index + 1..] {
                assert!(a.within(*b).is_none(), "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn windows_off_the_screen_and_other_apps_are_left_alone() {
        let guard = guard(&["Signal", "Passwords.app"]);
        let mut guarded = Guarded::default();
        let windows = [
            window("Passwords", -200, 700, 400, 400, true),
            window("Signal", 2000, 0, 300, 300, true),
            window("Signal Helper", 0, 0, 100, 100, true),
        ];
        guard.windows(&windows, SCREEN, &mut guarded);
        // The part of Passwords that is on the screen, and nothing else.
        assert_eq!(guarded.blank, vec![area(0, 700, 200, 100)]);
        // It is the ordinary window in front.
        assert_eq!(guarded.front.as_deref(), Some("Passwords"));
        assert!(
            guard.is_private("signal", "")
                && guard.is_private("Signal.app", "")
                && !guard.is_private("Signal Helper", "")
        );
    }

    #[test]
    fn a_private_window_in_front_hides_another_private_one_and_both_stay_blanked() {
        let guard = guard(&["Signal", "1Password"]);
        let mut guarded = Guarded::default();
        let windows = [window("Signal", 0, 0, 200, 200, true), window("1Password", 100, 100, 200, 200, true)];
        guard.windows(&windows, SCREEN, &mut guarded);
        assert_eq!(guarded.blank, vec![area(0, 0, 200, 200), area(100, 100, 200, 200)]);
        assert_eq!(guarded.summary().as_deref(), Some("the windows of Signal, 1Password"));
    }

    #[test]
    fn lines_that_hold_a_secret_are_blanked_whole() {
        let guard = guard(&[]);
        assert!(!guard.wants_windows() && guard.wants_text());
        let mut guarded = Guarded::default();
        let lines = [
            TextLine { text: "Welcome back, Sam".into(), area: area(10, 10, 300, 20) },
            TextLine {
                text: "export GITHUB_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123456789".into(),
                area: area(10, 40, 600, 20),
            },
            TextLine { text: "password: tulip-horse-battery".into(), area: area(10, 70, 400, 20) },
        ];
        guard.text(&lines, &mut guarded);
        assert_eq!(guarded.blank, vec![area(10, 40, 600, 20), area(10, 70, 400, 20)]);
        assert!(guarded.private.is_empty());
        let summary = guarded.summary().unwrap();
        assert!(summary.contains("GitHub token"), "{summary}");
        assert!(guarded.note_for_model().unwrap().contains("looks like a password"));

        // Turned off, nothing is read.
        let off =
            ScreenGuard::new(&PrivacyConfig { redact_screen: false, ..PrivacyConfig::default() }).unwrap();
        assert!(!off.wants_text());
        let mut guarded = Guarded::default();
        off.text(&lines, &mut guarded);
        assert_eq!(guarded, Guarded::default());
        assert_eq!(guarded.summary(), None);
        assert_eq!(guarded.note_for_model(), None);
    }

    #[test]
    fn blanking_covers_whole_pixels_at_any_scale() {
        // The image is 2.5 times smaller than the screen.
        let mut image = image::RgbImage::from_pixel(400, 320, image::Rgb([200, 200, 200]));
        blank(&mut image, SCREEN, &[area(101, 101, 98, 98), area(-50, 790, 100, 100)]);
        let black = |x: u32, y: u32| image.get_pixel(x, y).0 == [0, 0, 0];
        // Screen 101..199 is image 40.4..79.6: pixels 40 to 79 are covered.
        assert!(black(40, 40) && black(79, 79));
        assert!(!black(39, 40) && !black(80, 79) && !black(40, 39) && !black(79, 80));
        // The area that reaches off the screen is cut at the edge.
        assert!(black(0, 319) && black(19, 316) && !black(20, 319) && !black(0, 315));
        let covered = image.pixels().filter(|pixel| pixel.0 == [0, 0, 0]).count();
        assert_eq!(covered, 40 * 40 + 20 * 4);
    }
}
