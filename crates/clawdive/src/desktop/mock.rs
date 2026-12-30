//! A desktop that records what it is asked to do. Used by the tests and by
//! `CLAWDIVE_MOCK_DESKTOP=1` runs on machines without a real desktop.

use super::{Desktop, Frame, RawCapture, TextLine, Window, WindowTree};
use anyhow::{anyhow, Context, Result};
use clawdive_core::action::Action;
use clawdive_core::control::Control;
use clawdive_core::geometry::{ScreenPoint, Size};
use clawdive_core::policy::Approved;
use std::collections::VecDeque;
use std::io::Cursor;

/// Something the mock was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A screenshot was taken.
    Capture,
    /// An action was performed. Points are already mapped to the screen.
    Perform {
        /// The action as approved.
        action: Action,
        /// Screen positions the action resolved to, in order.
        points: Vec<ScreenPoint>,
    },
    /// An application was brought to the front.
    Activate(String),
    /// The task said it was about to drive apps with a script.
    InUse,
    /// A part of a stored credential was typed. What was typed is not
    /// kept, only how long it was.
    Fill {
        /// The `fill` action as approved.
        action: Action,
        /// How many characters were typed.
        characters: usize,
    },
}

/// A recording desktop.
pub struct MockDesktop {
    /// Size reported as the screen.
    pub screen: Size,
    /// Pixel size of the generated screenshots.
    pub pixels: Size,
    /// Everything that happened, in order.
    pub events: Vec<Event>,
    /// Pointer positions to report, one per query. Empty means "unknown".
    pub pointer_script: VecDeque<(i64, i64)>,
    /// Application names for which `open_app` fails.
    pub missing_apps: Vec<String>,
    /// Identifier reported as the frontmost application.
    pub front: Option<String>,
    /// Frontmost applications to report first, one per query, before
    /// falling back to `front`. Lets a test move focus mid-run.
    pub front_script: VecDeque<Option<String>>,
    /// The front window as a tree of elements. `None` makes this a desktop
    /// that cannot read one.
    pub tree: Option<WindowTree>,
    /// Trees to give first, one per question, before falling back to
    /// `tree`. Lets a test change the window as actions are performed.
    pub tree_script: VecDeque<Option<WindowTree>>,
    /// The address of the web page in the front window. `None` makes this
    /// a desktop that cannot tell, or one with no browser in front.
    pub page: Option<String>,
    /// Addresses to report first, one per query, before falling back to
    /// `page`. Lets a test load another page mid-run.
    pub page_script: VecDeque<Option<String>>,
    /// The controls on the screen: left, top, width and height in screen
    /// points, and what the desktop says is there.
    pub controls: Vec<(Block, Control)>,
    /// What the keyboard would press, as this desktop reports it.
    pub key_targets: clawdive_core::control::KeyTargets,
    /// How often that was asked.
    pub key_lookups: u32,
    /// The positions the agent asked about, in order.
    pub inspected: Vec<ScreenPoint>,
    /// The windows on the screen, front to back. `None` makes this a
    /// desktop that cannot tell.
    pub windows: Option<Vec<Window>>,
    /// The installed apps this desktop can name the identifier of: the
    /// name `open_app` takes, and the identifier.
    pub installed: Vec<(String, String)>,
    /// The text this desktop reads in a capture. `None` makes it a desktop
    /// that cannot read.
    pub text: Option<Vec<TextLine>>,
    /// Makes reading the text fail, as a desktop that can read but did not
    /// manage to.
    pub text_fails: bool,
    /// The apps the agent asked to have left out of captures.
    pub kept_out: Vec<String>,
    /// Whether the keyboard's focus is in a password field. `None` makes
    /// this a desktop that cannot tell.
    pub password_field: Option<bool>,
    /// Answers to give first, one per question, before falling back to
    /// `password_field`. Lets a test move the focus mid-run.
    pub password_field_script: VecDeque<Option<bool>>,
    /// What to answer when asked whether the user used the mouse or
    /// keyboard, one entry per question; `false` once used up.
    pub user_input_script: VecDeque<bool>,
    /// The screen changes a little with every action, as a real one does.
    /// Set to `false` for a screen on which actions have no effect. Only
    /// applies while `after_action` and `resting` are left alone.
    pub responsive: bool,
    /// How many actions have been performed.
    performed: u32,
    /// What the screen shows in the captures that follow an action, one
    /// entry per capture; `None` is the plain screen. Captures beyond the
    /// list show `resting`. Lets a test keep the screen changing for a
    /// while after each action.
    pub after_action: Vec<Option<Block>>,
    /// What the screen shows once `after_action` is used up.
    pub resting: Option<Block>,
    /// A picture to show in place of the generated screen, as PNG or JPEG
    /// bytes. For trying a model on a screen that looks like a real one.
    pub picture: Option<Vec<u8>>,
    /// What the next captures show, whatever came before: one entry per
    /// capture, used before `after_action` and `resting`. Lets a test
    /// change the screen between the model's screenshot and its action.
    pub next_captures: VecDeque<Option<Block>>,
    /// Captures taken since the last action.
    since_action: usize,
    /// Set to make the desktop report that the user asked for a stop.
    pub stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The browser this desktop says opens web links, by bundle identifier.
    pub default_browser: Option<String>,
    /// What this desktop says is on the clipboard.
    pub clipboard: Option<Vec<u8>>,
    /// The generated screenshots, built once per size and content.
    cached: Vec<(Size, Option<Block>, Vec<u8>)>,
}

impl MockDesktop {
    /// A mock with a 1512x982-point Retina-style screen.
    /// A desktop whose screen is the picture in `file`, shown at `scale`
    /// pixels per point: 2 for a capture of a Retina display.
    pub fn showing(file: &std::path::Path, scale: u32) -> Result<MockDesktop> {
        let bytes = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
        MockDesktop::showing_picture(bytes, scale)
            .with_context(|| format!("{} is not a picture", file.display()))
    }

    /// A desktop whose screen is the picture in `bytes`, PNG or JPEG, shown
    /// at `scale` pixels per point.
    pub fn showing_picture(bytes: Vec<u8>, scale: u32) -> Result<MockDesktop> {
        let image = image::load_from_memory(&bytes).context("not a picture")?;
        let scale = scale.max(1);
        let mut desktop = MockDesktop::new();
        desktop.pixels = Size { w: image.width(), h: image.height() };
        desktop.screen = Size { w: image.width() / scale, h: image.height() / scale };
        desktop.picture = Some(bytes);
        Ok(desktop)
    }

    pub fn new() -> MockDesktop {
        MockDesktop {
            screen: Size { w: 1512, h: 982 },
            pixels: Size { w: 3024, h: 1964 },
            events: Vec::new(),
            pointer_script: VecDeque::new(),
            missing_apps: Vec::new(),
            front: None,
            front_script: VecDeque::new(),
            tree: None,
            tree_script: VecDeque::new(),
            page: None,
            page_script: VecDeque::new(),
            controls: Vec::new(),
            key_targets: clawdive_core::control::KeyTargets::default(),
            key_lookups: 0,
            inspected: Vec::new(),
            windows: Some(Vec::new()),
            installed: Vec::new(),
            text: None,
            text_fails: false,
            kept_out: Vec::new(),
            password_field: None,
            password_field_script: VecDeque::new(),
            user_input_script: VecDeque::new(),
            responsive: true,
            performed: 0,
            after_action: Vec::new(),
            resting: None,
            picture: None,
            next_captures: VecDeque::new(),
            // The first screenshot of a run is of a screen at rest.
            since_action: usize::MAX,
            stop: std::sync::Arc::default(),
            default_browser: None,
            clipboard: None,
            cached: Vec::new(),
        }
    }

    /// The actions performed so far.
    pub fn performed(&self) -> Vec<&Action> {
        self.events
            .iter()
            .filter_map(|event| match event {
                Event::Perform { action, .. } => Some(action),
                _ => None,
            })
            .collect()
    }

    /// How many screenshots were taken.
    pub fn captures(&self) -> usize {
        self.events.iter().filter(|event| matches!(event, Event::Capture)).count()
    }
}

impl Default for MockDesktop {
    fn default() -> Self {
        MockDesktop::new()
    }
}

/// A bright rectangle on the generated screen: left, top, width, height.
pub type Block = (u32, u32, u32, u32);

/// A plain PNG of the given size.
pub fn png(width: u32, height: u32) -> Vec<u8> {
    png_with(width, height, None)
}

/// A PNG of the given size with a bright block on it, standing for whatever
/// is on the screen at that moment: a window, a banner, a text cursor.
pub fn png_with(width: u32, height: u32, block: Option<Block>) -> Vec<u8> {
    let image = image::RgbImage::from_fn(width, height, |x, y| {
        if let Some((left, top, wide, high)) = block {
            if x >= left && x < left + wide && y >= top && y < top + high {
                return image::Rgb([255, 255, 255]);
            }
        }
        // A coarse gradient, so the JPEG is not a single flat colour.
        image::Rgb([(x / 16 % 256) as u8, (y / 16 % 256) as u8, 96])
    });
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(image)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("encoding a PNG into memory cannot fail");
    bytes
}

impl Desktop for MockDesktop {
    fn stop_requested(&mut self) -> bool {
        self.stop.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn in_use(&mut self) {
        self.events.push(Event::InUse);
    }

    fn default_browser(&mut self) -> Option<String> {
        self.default_browser.clone()
    }

    fn clipboard_text(&mut self) -> Option<Vec<u8>> {
        self.clipboard.clone()
    }

    fn stop_watch(&mut self) -> Option<crate::llm::interrupt::StopWatch> {
        let stop = self.stop.clone();
        Some(Box::new(move || stop.load(std::sync::atomic::Ordering::SeqCst)))
    }

    fn capture(&mut self) -> Result<RawCapture> {
        self.events.push(Event::Capture);
        if let Some(picture) = &self.picture {
            return Ok(RawCapture { bytes: picture.clone(), screen: self.screen });
        }
        let mut block = self.after_action.get(self.since_action).copied().unwrap_or(self.resting);
        // Unless a test scripts the screen, every action leaves a mark on
        // it: a small block that sits somewhere else after each one.
        if self.responsive && self.after_action.is_empty() && self.resting.is_none() && self.performed > 0 {
            block = Some((40 + (self.performed % 7) * 60, self.pixels.h.saturating_sub(120), 40, 40));
        }
        self.since_action = self.since_action.saturating_add(1);
        if let Some(scripted) = self.next_captures.pop_front() {
            block = scripted;
        }
        let known = self.cached.iter().find(|(size, shown, _)| *size == self.pixels && *shown == block);
        let bytes = match known {
            Some((_, _, bytes)) => bytes.clone(),
            None => {
                let bytes = png_with(self.pixels.w, self.pixels.h, block);
                self.cached.push((self.pixels, block, bytes.clone()));
                bytes
            }
        };
        Ok(RawCapture { bytes, screen: self.screen })
    }

    fn keep_out(&mut self, apps: &[String]) {
        self.kept_out = apps.to_vec();
    }

    fn password_field_focused(&mut self) -> Option<bool> {
        self.password_field_script.pop_front().unwrap_or(self.password_field)
    }

    fn user_input_seen(&mut self) -> bool {
        self.user_input_script.pop_front().unwrap_or(false)
    }

    fn windows(&mut self) -> Option<Vec<Window>> {
        self.windows.clone()
    }

    fn app_id(&mut self, app: &str) -> Option<String> {
        self.installed.iter().find(|(name, _)| name.eq_ignore_ascii_case(app)).map(|(_, id)| id.clone())
    }

    fn read_text(&mut self) -> Result<Option<Vec<TextLine>>> {
        if self.text_fails {
            return Err(anyhow!("the text could not be read"));
        }
        Ok(self.text.clone())
    }

    fn key_targets(&mut self) -> clawdive_core::control::KeyTargets {
        self.key_lookups += 1;
        self.key_targets.clone()
    }

    fn control_at(&mut self, at: ScreenPoint) -> Option<Control> {
        self.inspected.push(at);
        self.controls
            .iter()
            .find(|((left, top, wide, high), _)| {
                at.x >= *left && at.x < left + wide && at.y >= *top && at.y < top + high
            })
            .map(|(_, control)| control.clone())
    }

    fn perform(&mut self, approved: &Approved, frame: &Frame) -> Result<()> {
        self.since_action = 0;
        self.performed += 1;
        let action = approved.action().clone();
        let points = match &action {
            Action::Click { at, .. } | Action::Move { at } | Action::Scroll { at, .. } => {
                vec![frame.to_screen(*at)]
            }
            Action::Drag { from, to } => vec![frame.to_screen(*from), frame.to_screen(*to)],
            Action::OpenApp { app } => {
                if self.missing_apps.iter().any(|missing| missing == app) {
                    return Err(anyhow!("no application named {app:?}"));
                }
                Vec::new()
            }
            _ => Vec::new(),
        };
        self.events.push(Event::Perform { action, points });
        Ok(())
    }

    fn fill(&mut self, approved: &Approved, text: &crate::credentials::Secret) -> Result<()> {
        if !matches!(approved.action(), Action::Fill { .. }) {
            return Err(anyhow!("not a fill"));
        }
        self.since_action = 0;
        self.performed += 1;
        self.events.push(Event::Fill {
            action: approved.action().clone(),
            characters: text.expose().chars().count(),
        });
        Ok(())
    }

    fn pointer(&mut self) -> Option<(i64, i64)> {
        self.pointer_script.pop_front()
    }

    fn frontmost(&mut self) -> Option<String> {
        self.front_script.pop_front().unwrap_or_else(|| self.front.clone())
    }

    fn page_address(&mut self) -> Option<String> {
        self.page_script.pop_front().unwrap_or_else(|| self.page.clone())
    }

    fn window_tree(&mut self) -> Option<WindowTree> {
        self.tree_script.pop_front().unwrap_or_else(|| self.tree.clone())
    }

    fn activate(&mut self, id: &str) {
        self.events.push(Event::Activate(id.to_string()));
    }
}
