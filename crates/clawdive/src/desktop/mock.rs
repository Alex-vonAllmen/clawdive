//! A desktop that records what it is asked to do. Used by the tests and by
//! `CLAWDIVE_MOCK_DESKTOP=1` runs on machines without a real desktop.

use super::{Desktop, Frame, RawCapture};
use anyhow::{anyhow, Result};
use clawdive_core::action::Action;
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
    /// Set to make the desktop report that the user asked for a stop.
    pub stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The generated screenshot, built once per size.
    cached: Option<(Size, Vec<u8>)>,
}

impl MockDesktop {
    /// A mock with a 1512x982-point Retina-style screen.
    pub fn new() -> MockDesktop {
        MockDesktop {
            screen: Size { w: 1512, h: 982 },
            pixels: Size { w: 3024, h: 1964 },
            events: Vec::new(),
            pointer_script: VecDeque::new(),
            missing_apps: Vec::new(),
            front: None,
            front_script: VecDeque::new(),
            stop: std::sync::Arc::default(),
            cached: None,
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

/// A plain PNG of the given size.
pub fn png(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbImage::from_fn(width, height, |x, y| {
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

    fn capture(&mut self) -> Result<RawCapture> {
        self.events.push(Event::Capture);
        let bytes = match &self.cached {
            Some((size, bytes)) if *size == self.pixels => bytes.clone(),
            _ => {
                let bytes = png(self.pixels.w, self.pixels.h);
                self.cached = Some((self.pixels, bytes.clone()));
                bytes
            }
        };
        Ok(RawCapture { bytes, screen: self.screen })
    }

    fn perform(&mut self, approved: &Approved, frame: &Frame) -> Result<()> {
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

    fn pointer(&mut self) -> Option<(i64, i64)> {
        self.pointer_script.pop_front()
    }

    fn frontmost(&mut self) -> Option<String> {
        self.front_script.pop_front().unwrap_or_else(|| self.front.clone())
    }

    fn activate(&mut self, id: &str) {
        self.events.push(Event::Activate(id.to_string()));
    }
}
