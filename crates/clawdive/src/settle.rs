//! Telling when the screen has stopped changing after an action.
//!
//! A fixed pause is wrong both ways: too long for a key press that changes
//! nothing, too short for a page that is still loading. Instead the agent
//! looks at the screen repeatedly and goes on once two looks in a row show
//! the same thing. The last look doubles as the screenshot for the model,
//! so a settled screen costs no extra capture.
//!
//! "The same thing" has to allow for what never stops: a blinking text
//! cursor, the pointer, the clock. So looks are compared as coarse grids of
//! brightness, and a handful of changed cells still counts as still. A
//! small region that keeps changing, such as a spinner or an animated
//! banner, counts as still after a few looks, so that it cannot hold a task
//! up. A screen that keeps changing all over, such as a video, is given up
//! on when the longest wait is over.

use crate::desktop::RawCapture;
use anyhow::{Context, Result};
use image::DynamicImage;

/// The grid a look is reduced to.
const COLUMNS: u32 = 64;
const ROWS: u32 = 40;
/// How far a cell's brightness (0 to 255) has to move to count as changed.
const NOTICEABLE: u8 = 6;
/// The share of changed cells that still counts as a still screen: room
/// for the pointer, a text cursor and the clock.
const STILL: f32 = 0.004;
/// The share of changed cells that counts as a small animation.
const MINOR: f32 = 0.06;
/// How many looks in a row a small animation has to last to be let go.
const MINOR_LOOKS: u32 = 3;

/// A screen reduced to the average brightness of each cell of a grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Print {
    cells: Vec<u8>,
}

impl Print {
    /// The print of an image.
    pub fn of(image: &DynamicImage) -> Print {
        let luma = image.to_luma8();
        let (width, height) = (luma.width().max(1), luma.height().max(1));
        let mut sums = vec![0u64; (COLUMNS * ROWS) as usize];
        let mut counts = vec![0u64; (COLUMNS * ROWS) as usize];
        for (x, y, pixel) in luma.enumerate_pixels() {
            let cell = (y * ROWS / height) * COLUMNS + x * COLUMNS / width;
            sums[cell as usize] += u64::from(pixel.0[0]);
            counts[cell as usize] += 1;
        }
        let cells = sums.iter().zip(&counts).map(|(sum, count)| (sum / (*count).max(1)) as u8).collect();
        Print { cells }
    }

    /// The share of cells, 0 to 1, whose brightness differs noticeably.
    pub fn changed(&self, other: &Print) -> f32 {
        let differing =
            self.cells.iter().zip(&other.cells).filter(|(a, b)| a.abs_diff(**b) > NOTICEABLE).count();
        differing as f32 / self.cells.len().max(1) as f32
    }
}

/// One look at the screen: the capture, decoded at most once.
pub struct Look {
    /// The capture as the desktop delivered it.
    pub raw: RawCapture,
    decoded: Option<DynamicImage>,
    print: Option<Print>,
}

impl Look {
    /// Wraps a capture. Nothing is decoded until it is needed.
    pub fn new(raw: RawCapture) -> Look {
        Look { raw, decoded: None, print: None }
    }

    /// The decoded image.
    pub fn image(&mut self) -> Result<&DynamicImage> {
        if self.decoded.is_none() {
            self.decoded = Some(image::load_from_memory(&self.raw.bytes).context("decoding the screenshot")?);
        }
        Ok(self.decoded.as_ref().expect("just decoded"))
    }

    /// Takes the decoded image, if the look was decoded.
    pub fn into_parts(self) -> (RawCapture, Option<DynamicImage>) {
        (self.raw, self.decoded)
    }

    fn print(&mut self) -> Result<&Print> {
        if self.print.is_none() {
            self.print = Some(Print::of(self.image()?));
        }
        Ok(self.print.as_ref().expect("just made"))
    }

    /// How much of the screen changed between `earlier` and this look, as a
    /// share from 0 to 1. Captures that are the same bytes are the same
    /// screen, and cost no decoding. A look that cannot be decoded counts
    /// as fully changed, which errs towards waiting.
    pub fn changed_since(&mut self, earlier: &mut Look) -> f32 {
        if self.raw.bytes == earlier.raw.bytes {
            return 0.0;
        }
        match (earlier.print().cloned(), self.print()) {
            (Ok(before), Ok(now)) => before.changed(now),
            _ => 1.0,
        }
    }
}

/// Whether the screen has settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// It has stopped changing, or changes only in a small region that will
    /// not stop.
    Settled,
    /// It is still changing.
    Changing,
}

/// Follows a series of comparisons between consecutive looks.
#[derive(Debug, Default)]
pub struct Watch {
    minor: u32,
}

impl Watch {
    /// A watch that has seen nothing yet.
    pub fn new() -> Watch {
        Watch::default()
    }

    /// Takes the share of the screen that changed between the last two
    /// looks, and says whether the screen has settled.
    pub fn observe(&mut self, changed: f32) -> Verdict {
        if changed <= STILL {
            return Verdict::Settled;
        }
        if changed <= MINOR {
            self.minor += 1;
            if self.minor >= MINOR_LOOKS {
                return Verdict::Settled;
            }
        } else {
            self.minor = 0;
        }
        Verdict::Changing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::mock::png_with;
    use clawdive_core::geometry::Size;

    fn look(bytes: Vec<u8>) -> Look {
        Look::new(RawCapture { bytes, screen: Size { w: 640, h: 400 } })
    }

    /// A 640x400 screen with a bright block of the given size at a position.
    fn screen(block: Option<(u32, u32, u32, u32)>) -> Look {
        look(png_with(640, 400, block))
    }

    #[test]
    fn the_same_screen_is_still_whether_or_not_the_bytes_match() {
        let mut first = screen(None);
        let mut second = screen(None);
        assert_eq!(second.changed_since(&mut first), 0.0);
        // The same picture encoded differently is compared by what it shows.
        let image = image::load_from_memory(&png_with(640, 400, None)).unwrap();
        let mut jpeg = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
        let mut other = look(jpeg);
        assert!(other.changed_since(&mut first) <= STILL);
    }

    #[test]
    fn a_cursor_or_a_pointer_is_not_a_change_and_a_new_window_is() {
        let mut plain = screen(None);
        // A text cursor: two pixels wide, twenty high.
        let mut cursor = screen(Some((300, 200, 2, 20)));
        let share = cursor.changed_since(&mut plain);
        assert!(share <= STILL, "a cursor changed {share}");
        // The pointer: about twelve by nineteen.
        let mut pointer = screen(Some((100, 100, 12, 19)));
        assert!(pointer.changed_since(&mut plain) <= STILL);
        // A window opening over a third of the screen.
        let mut window = screen(Some((100, 60, 300, 260)));
        let share = window.changed_since(&mut plain);
        assert!(share > MINOR, "a window changed only {share}");
        // A small animated banner is between the two.
        let mut banner = screen(Some((400, 40, 120, 60)));
        let share = banner.changed_since(&mut plain);
        assert!(share > STILL && share <= MINOR, "a banner changed {share}");
    }

    #[test]
    fn a_capture_that_cannot_be_read_counts_as_changed() {
        let mut good = screen(None);
        let mut broken = look(b"not an image".to_vec());
        assert_eq!(broken.changed_since(&mut good), 1.0);
        assert!(broken.image().is_err());
    }

    #[test]
    fn a_still_screen_settles_at_once_and_a_changing_one_does_not() {
        assert_eq!(Watch::new().observe(0.0), Verdict::Settled);
        assert_eq!(Watch::new().observe(STILL), Verdict::Settled);
        let mut watch = Watch::new();
        for _ in 0..10 {
            assert_eq!(watch.observe(0.4), Verdict::Changing);
        }
        // Once it stops, that is seen at the next look.
        assert_eq!(watch.observe(0.001), Verdict::Settled);
    }

    #[test]
    fn a_small_animation_is_let_go_after_a_few_looks_and_a_large_change_starts_the_count_again() {
        let mut watch = Watch::new();
        assert_eq!(watch.observe(0.03), Verdict::Changing);
        assert_eq!(watch.observe(0.03), Verdict::Changing);
        assert_eq!(watch.observe(0.03), Verdict::Settled);

        let mut watch = Watch::new();
        assert_eq!(watch.observe(0.03), Verdict::Changing);
        assert_eq!(watch.observe(0.03), Verdict::Changing);
        assert_eq!(watch.observe(0.5), Verdict::Changing);
        assert_eq!(watch.observe(0.03), Verdict::Changing);
        assert_eq!(watch.observe(0.03), Verdict::Changing);
        assert_eq!(watch.observe(0.03), Verdict::Settled);
    }
}
