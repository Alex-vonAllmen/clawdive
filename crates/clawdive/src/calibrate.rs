//! Finds out which coordinate system a model answers in.
//!
//! A model names the position of a click either in pixels of the
//! screenshot or on a grid from 0 to 1000. Which of the two it does well
//! depends on how it was trained, and most models do only one: tried on
//! fifteen of them, a model that hit every target in one system often hit
//! none in the other. With the wrong setting a model looks as if it could
//! not click at all.
//!
//! So ClawDive asks. It shows the model a picture of an ordinary app
//! window, asks it to click a few things on it in each system, and sees
//! where the clicks land. Nothing is clicked: the screen is a picture and
//! the run is a dry one. It costs a handful of short model calls.

use crate::agent::{Agent, RunOptions};
use crate::config::{Config, Confirm, Coordinates, Settle, UserInput};
use crate::desktop::mock::MockDesktop;
use crate::llm::Model;
use crate::ui::{Report, Ui};
use anyhow::Result;
use clawdive_core::action::Step;
use clawdive_core::policy::Reason;

/// The picture the model is shown: a mail app's window, 1280 by 800, which
/// is sent to a model unscaled. Drawn by `scripts/model-trials/make_screen.py`.
const SCREEN: &[u8] = include_bytes!("../assets/calibration-screen.png");
const WIDTH: f64 = 1280.0;
const HEIGHT: f64 = 800.0;
/// How far outside a target a click may land and still count.
const MARGIN: f64 = 3.0;

/// Something on the picture to click: what to call it, and where it is as
/// left, top, right and bottom in pixels.
const TARGETS: [(&str, [f64; 4]); 4] = [
    ("the Save button in the toolbar", [224.0, 96.0, 285.0, 124.0]),
    ("Drafts in the sidebar", [70.0, 180.0, 240.0, 206.0]),
    ("the Search mail field", [900.0, 96.0, 1200.0, 124.0]),
    ("the Sign in button", [1072.0, 392.0, 1160.0, 422.0]),
];

/// Something on the picture: what to call it, and where it is as left,
/// top, right and bottom in pixels.
pub type Target = (&'static str, [f64; 4]);

/// The picture and what is on it, for trying a model at pointing: the
/// picture as PNG, its size, and each thing with where it is as left, top,
/// right and bottom in pixels.
pub fn picture() -> (&'static [u8], clawdive_core::geometry::Size, &'static [Target]) {
    (SCREEN, clawdive_core::geometry::Size { w: WIDTH as u32, h: HEIGHT as u32 }, &TARGETS)
}

/// How a model did in one coordinate system.
#[derive(Debug, Clone, PartialEq)]
pub struct Score {
    /// The system it was asked to answer in.
    pub coordinates: Coordinates,
    /// How many of the targets its clicks landed on.
    pub hits: usize,
    /// How many it was asked for.
    pub of: usize,
    /// What went wrong with each miss, in words.
    pub misses: Vec<String>,
}

/// What the scores say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The model answers well in this system.
    Use(Coordinates),
    /// It answers well in both; either setting works.
    Either,
    /// It did not land its clicks in either system.
    Neither,
}

/// Keeps the first action the model asks for.
#[derive(Default)]
struct Recorder {
    first: Option<String>,
}

impl Ui for Recorder {
    fn confirm(&mut self, _step: &Step, _reason: Reason) -> bool {
        false
    }

    fn ask(&mut self, _question: &str) -> Option<String> {
        None
    }

    fn report(&mut self, report: &Report) {
        if let (Report::Step { action, .. }, None) = (report, &self.first) {
            self.first = Some(action.clone());
        }
    }
}

/// The position in a described click, such as `click at (224, 110)`.
fn clicked(action: &str) -> Option<(f64, f64)> {
    let inside = action.split_once("click at (")?.1.split_once(')')?.0;
    let (x, y) = inside.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// Asks the model for each target in one coordinate system.
fn score(
    config: &Config,
    model: &dyn Model,
    coordinates: Coordinates,
    progress: &mut dyn FnMut(&str),
) -> Result<Score> {
    let mut config = config.clone();
    config.model.coordinates = coordinates;
    // One step on a picture: nothing to wait for, nothing to protect, and
    // nobody to ask.
    config.agent.max_steps = 1;
    config.agent.confirm = Confirm::Never;
    config.agent.user_input = UserInput::Ignore;
    config.agent.stall_steps = 0;
    config.agent.stale_check = false;
    config.screen.settle = Settle::Fixed;
    config.screen.settle_ms = 0;
    config.privacy.private_apps = Vec::new();
    config.privacy.redact_screen = false;

    let mut result = Score { coordinates, hits: 0, of: TARGETS.len(), misses: Vec::new() };
    for (name, [left, top, right, bottom]) in TARGETS {
        let mut desktop = MockDesktop::showing_picture(SCREEN.to_vec(), 1)?;
        let mut recorder = Recorder::default();
        let options = RunOptions { dry_run: true, ..RunOptions::default() };
        Agent::new(model, &mut desktop, &mut recorder, &config, options)
            .run(&format!("Click {name}. Do nothing else."));
        let Some(action) = recorder.first else {
            result.misses.push(format!("{name}: no answer"));
            progress("?");
            continue;
        };
        let Some((x, y)) = clicked(&action) else {
            result.misses.push(format!("{name}: it did not click ({action})"));
            progress("?");
            continue;
        };
        let (x, y) = match coordinates {
            Coordinates::ImagePixels => (x, y),
            Coordinates::Normalized1000 => (x * WIDTH / 1000.0, y * HEIGHT / 1000.0),
        };
        if (left - MARGIN..=right + MARGIN).contains(&x) && (top - MARGIN..=bottom + MARGIN).contains(&y) {
            result.hits += 1;
            progress("+");
        } else {
            let (dx, dy) = ((left - x).max(x - right).max(0.0), (top - y).max(y - bottom).max(0.0));
            result.misses.push(format!("{name}: missed by {:.0} pixels", (dx * dx + dy * dy).sqrt()));
            progress("-");
        }
    }
    Ok(result)
}

/// Tries the model in both coordinate systems. `progress` gets a mark per
/// answer, for showing that something is happening.
pub fn run(config: &Config, model: &dyn Model, progress: &mut dyn FnMut(&str)) -> Result<Vec<Score>> {
    [Coordinates::ImagePixels, Coordinates::Normalized1000]
        .into_iter()
        .map(|coordinates| score(config, model, coordinates, progress))
        .collect()
}

/// What to make of the scores: a system counts as good if at most one
/// target was missed in it.
pub fn verdict(scores: &[Score]) -> Verdict {
    let good: Vec<&Score> =
        scores.iter().filter(|score| score.hits + 1 >= score.of && score.of > 0).collect();
    match good.as_slice() {
        [] => Verdict::Neither,
        [only] => Verdict::Use(only.coordinates),
        many => {
            let best = many.iter().map(|score| score.hits).max().unwrap_or(0);
            let top: Vec<&&Score> = many.iter().filter(|score| score.hits == best).collect();
            match top.as_slice() {
                [only] => Verdict::Use(only.coordinates),
                _ => Verdict::Either,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scored(coordinates: Coordinates, hits: usize) -> Score {
        Score { coordinates, hits, of: 4, misses: Vec::new() }
    }

    #[test]
    fn a_click_is_read_from_its_description() {
        assert_eq!(clicked("click at (224, 110)"), Some((224.0, 110.0)));
        assert_eq!(clicked("double-click at (5, 7), on the button \"Save\""), Some((5.0, 7.0)));
        assert_eq!(clicked("press return"), None);
        assert_eq!(clicked("click at (x, y)"), None);
    }

    #[test]
    fn the_system_in_which_the_clicks_land_is_the_one_to_use() {
        use Coordinates::{ImagePixels, Normalized1000};
        assert_eq!(verdict(&[scored(ImagePixels, 4), scored(Normalized1000, 0)]), Verdict::Use(ImagePixels));
        assert_eq!(
            verdict(&[scored(ImagePixels, 0), scored(Normalized1000, 4)]),
            Verdict::Use(Normalized1000)
        );
        // One miss is still good; of two good ones the better is taken.
        assert_eq!(verdict(&[scored(ImagePixels, 3), scored(Normalized1000, 1)]), Verdict::Use(ImagePixels));
        assert_eq!(
            verdict(&[scored(ImagePixels, 3), scored(Normalized1000, 4)]),
            Verdict::Use(Normalized1000)
        );
        assert_eq!(verdict(&[scored(ImagePixels, 4), scored(Normalized1000, 4)]), Verdict::Either);
        assert_eq!(verdict(&[scored(ImagePixels, 2), scored(Normalized1000, 1)]), Verdict::Neither);
    }

    #[test]
    fn the_picture_is_the_size_the_targets_are_measured_in() {
        let picture = image::load_from_memory(SCREEN).unwrap();
        assert_eq!((f64::from(picture.width()), f64::from(picture.height())), (WIDTH, HEIGHT));
        for (name, [left, top, right, bottom]) in TARGETS {
            assert!(left < right && right <= WIDTH && top < bottom && bottom <= HEIGHT, "{name}");
        }
    }
}
