//! Finding the moments of a screen recording that matter: the frames that
//! differ from each other.
//!
//! A recording of a person at work is mostly frames in which nothing
//! happens, and frames caught in the middle of something: a page half
//! loaded, a window sliding in. What a step-by-step description needs is
//! the screen each time it has changed and come to rest. [`key_moments`]
//! picks those out, by the same comparison of screens the agent uses to
//! tell when the screen has settled ([`crate::settle`]).
//!
//! What it goes by is how the screen looks, nothing else. A change the
//! person did not cause, a notification or a clock, is a moment like any
//! other if it is large enough; and two different things done one right
//! after the other, with no frame at rest between them, are one moment.

use crate::settle::Print;

/// How many frames in a row may each differ from the one before while the
/// screen is still taken to be on its way somewhere. After that a frame is
/// kept as it is: the screen may never come to rest, as with a video.
const RESTLESS: usize = 3;

/// A frame of a recording that shows the screen after it has changed.
#[derive(Debug, Clone, PartialEq)]
pub struct Moment {
    /// Which frame of the recording.
    pub frame: usize,
    /// The share of the screen, 0 to 1, that differs from the moment
    /// before. 0 for the first.
    pub changed: f32,
    /// Where it differs from the moment before, as fractions of the
    /// screen's width and height: left, top, right, bottom.
    pub part: Option<[f32; 4]>,
}

fn moment(prints: &[Print], frame: usize, before: Option<usize>) -> Moment {
    match before {
        Some(before) => Moment {
            frame,
            changed: prints[frame].changed(&prints[before]),
            part: prints[frame].changed_part(&prints[before]),
        },
        None => Moment { frame, changed: 0.0, part: None },
    }
}

/// The key moments among `prints`, the fine prints of a recording's frames
/// in order: the first frame, and each later one that shows a screen which
/// differs from the last moment and has come to rest. At most `most` are
/// returned; beyond that, the moments that changed the least are dropped,
/// never the first or the last.
pub fn key_moments(prints: &[Print], most: usize) -> Vec<Moment> {
    let Some(last_frame) = prints.len().checked_sub(1) else { return Vec::new() };
    let mut kept = vec![0usize];
    let mut restless = 0;
    for frame in 1..=last_frame {
        let before = kept[kept.len() - 1];
        if prints[frame].same_screen(&prints[before]) {
            restless = 0;
            continue;
        }
        // At rest when the next frame shows the same, or there is none.
        let at_rest = frame == last_frame || prints[frame + 1].same_screen(&prints[frame]);
        restless += 1;
        if at_rest || restless >= RESTLESS {
            kept.push(frame);
            restless = 0;
        }
    }
    // Too many: the smallest changes go first. What follows a dropped
    // moment is then compared with what came before it.
    let most = most.max(2);
    while kept.len() > most {
        let smallest = (1..kept.len() - 1)
            .min_by(|a, b| {
                let change = |at: &usize| prints[kept[*at]].changed(&prints[kept[*at - 1]]);
                change(a).total_cmp(&change(b))
            })
            .expect("more than two moments");
        kept.remove(smallest);
    }
    kept.iter()
        .enumerate()
        .map(|(at, frame)| moment(prints, *frame, at.checked_sub(1).map(|before| kept[before])))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, Rgb, RgbImage};

    /// A grey screen with white blocks: left, top, width, height in pixels
    /// of a 512x320 image.
    fn screen(blocks: &[(u32, u32, u32, u32)]) -> Print {
        let mut image = RgbImage::from_pixel(512, 320, Rgb([90, 90, 90]));
        for (left, top, width, height) in blocks {
            for y in *top..(top + height).min(320) {
                for x in *left..(left + width).min(512) {
                    image.put_pixel(x, y, Rgb([250, 250, 250]));
                }
            }
        }
        Print::fine(&DynamicImage::ImageRgb8(image))
    }

    fn frames(moments: &[Moment]) -> Vec<usize> {
        moments.iter().map(|moment| moment.frame).collect()
    }

    #[test]
    fn a_frame_is_a_moment_when_the_screen_has_changed_and_come_to_rest() {
        let (empty, window, typed) =
            (screen(&[]), screen(&[(100, 60, 200, 120)]), screen(&[(100, 60, 200, 120), (120, 200, 60, 10)]));
        // A window slides in over two frames, then some text appears.
        let sliding = screen(&[(60, 60, 200, 120)]);
        let prints = vec![
            empty.clone(),
            empty.clone(),
            sliding,
            window.clone(),
            window.clone(),
            window.clone(),
            typed.clone(),
            typed.clone(),
        ];
        let moments = key_moments(&prints, 30);
        assert_eq!(frames(&moments), vec![0, 3, 6]);
        assert_eq!(moments[0].changed, 0.0);
        assert!(moments[1].changed > 0.1, "{moments:?}");
        // Where the text appeared: around a quarter in, two thirds down.
        let [left, top, right, bottom] = moments[2].part.expect("a changed part");
        assert!(left > 0.2 && right < 0.4 && top > 0.6 && bottom < 0.7, "{:?}", moments[2].part);
    }

    #[test]
    fn a_screen_that_never_rests_still_gives_moments_and_the_end_is_always_one() {
        // Every frame differs from the one before: a video.
        let moving: Vec<Print> = (0..9).map(|step| screen(&[(step * 50, 100, 40, 40)])).collect();
        let moments = key_moments(&moving, 30);
        assert_eq!(frames(&moments), vec![0, 3, 6, 8]);

        assert!(key_moments(&[], 30).is_empty());
        assert_eq!(frames(&key_moments(&[screen(&[])], 30)), vec![0]);
        // Nothing happened at all.
        assert_eq!(frames(&key_moments(&[screen(&[]), screen(&[]), screen(&[])], 30)), vec![0]);
    }

    #[test]
    fn with_too_many_moments_the_smallest_changes_are_dropped() {
        // Five screens, each shown for two frames. The second changes
        // much, the third a little more, the fourth much again, the fifth
        // a little.
        let screens = [
            screen(&[]),
            screen(&[(0, 0, 250, 300)]),
            screen(&[(0, 0, 250, 300), (300, 10, 30, 10)]),
            screen(&[(0, 0, 250, 300), (300, 10, 30, 10), (260, 100, 240, 200)]),
            screen(&[(0, 0, 250, 300), (300, 10, 30, 10), (260, 100, 240, 200), (300, 40, 30, 10)]),
        ];
        let prints: Vec<Print> = screens.iter().flat_map(|screen| [screen.clone(), screen.clone()]).collect();
        assert_eq!(frames(&key_moments(&prints, 30)), vec![0, 2, 4, 6, 8]);
        // Four: the smallest change between two moments goes, the third
        // screen. The first and the last stay whatever they changed.
        assert_eq!(frames(&key_moments(&prints, 4)), vec![0, 2, 6, 8]);
        let three = key_moments(&prints, 3);
        assert_eq!(three.first().map(|moment| moment.frame), Some(0));
        assert_eq!(three.last().map(|moment| moment.frame), Some(8));
        assert_eq!(three.len(), 3);
        // What follows a dropped moment is compared with what is left.
        assert!(three[1].changed > 0.0 && three[2].changed > 0.0);
    }
}
