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

/// Whether a share of changed cells is more than a still screen shows by
/// itself: something on the screen has changed.
pub fn is_change(changed: f32) -> bool {
    changed > STILL
}

/// The share of changed cells from which the screen shows something else
/// than before: another page, a sheet, a window. A pressed button or a
/// highlighted row is less.
const ANOTHER_VIEW: f32 = 0.10;

/// Whether a share of changed cells means that the screen shows something
/// else than before, as opposed to a control that reacted.
pub fn is_another_view(changed: f32) -> bool {
    changed >= ANOTHER_VIEW
}

/// A screen reduced to the average brightness of each cell of a grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Print {
    cells: Vec<u8>,
}

/// The finer grid used to tell whether a step did anything at all.
const FINE_COLUMNS: u32 = 256;
const FINE_ROWS: u32 = 160;
/// How many cells of the finer grid may differ between two screenshots
/// that still count as the same screen: a blinking text cursor is about
/// three of them. A single typed letter, with the cursor it moves, is more.
const SAME_SCREEN_CELLS: usize = 6;

impl Print {
    /// The print of an image.
    pub fn of(image: &DynamicImage) -> Print {
        Print::on_grid(image, COLUMNS, ROWS)
    }

    /// A finer print, in which a typed letter or a ticked box shows. Used
    /// to tell whether a step changed anything on the screen.
    pub fn fine(image: &DynamicImage) -> Print {
        Print::on_grid(image, FINE_COLUMNS, FINE_ROWS)
    }

    fn on_grid(image: &DynamicImage, columns: u32, rows: u32) -> Print {
        // Each cell is the average of the pixels it covers, which is what
        // a thumbnail of that many pixels is.
        Print { cells: image.thumbnail_exact(columns, rows).into_luma8().into_raw() }
    }

    /// Whether two fine prints show the same screen, give or take a text
    /// cursor that blinked.
    pub fn same_screen(&self, other: &Print) -> bool {
        self.cells.len() == other.cells.len()
            && self.cells.iter().zip(&other.cells).filter(|(a, b)| a.abs_diff(**b) > NOTICEABLE).count()
                <= SAME_SCREEN_CELLS
    }

    /// Whether two fine prints differ around a point, given as fractions
    /// of the screen's width and height. The part looked at is about a
    /// tenth of the screen each way: what a click there lands on, and its
    /// surroundings. What happens elsewhere on the screen, a clock or a
    /// video, does not count.
    pub fn differs_near(&self, other: &Print, x: f32, y: f32) -> bool {
        const HALF_COLUMNS: i64 = 13;
        const HALF_ROWS: i64 = 8;
        /// A text cursor or a hover highlight changes a handful of cells.
        const CHANGED: usize = 10;
        let (columns, rows) = (i64::from(FINE_COLUMNS), i64::from(FINE_ROWS));
        if self.cells.len() != (columns * rows) as usize || self.cells.len() != other.cells.len() {
            return false;
        }
        let centre =
            |fraction: f32, cells: i64| ((fraction.clamp(0.0, 1.0) * cells as f32) as i64).min(cells - 1);
        let (column, row) = (centre(x, columns), centre(y, rows));
        let mut differing = 0;
        for r in (row - HALF_ROWS).max(0)..=(row + HALF_ROWS).min(rows - 1) {
            for c in (column - HALF_COLUMNS).max(0)..=(column + HALF_COLUMNS).min(columns - 1) {
                let cell = (r * columns + c) as usize;
                if self.cells[cell].abs_diff(other.cells[cell]) > NOTICEABLE {
                    differing += 1;
                }
            }
        }
        differing > CHANGED
    }

    /// The part of the screen in which two fine prints differ, as
    /// fractions of its width and height: left, top, right, bottom. `None`
    /// if they do not differ, or are not fine prints of the same kind.
    pub fn changed_part(&self, other: &Print) -> Option<[f32; 4]> {
        let (columns, rows) = (FINE_COLUMNS as usize, FINE_ROWS as usize);
        if self.cells.len() != columns * rows || self.cells.len() != other.cells.len() {
            return None;
        }
        let (mut left, mut top, mut right, mut bottom) = (columns, rows, 0, 0);
        for (cell, (a, b)) in self.cells.iter().zip(&other.cells).enumerate() {
            if a.abs_diff(*b) > NOTICEABLE {
                let (column, row) = (cell % columns, cell / columns);
                left = left.min(column);
                right = right.max(column + 1);
                top = top.min(row);
                bottom = bottom.max(row + 1);
            }
        }
        (right > left).then(|| {
            [
                left as f32 / columns as f32,
                top as f32 / rows as f32,
                right as f32 / columns as f32,
                bottom as f32 / rows as f32,
            ]
        })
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

    /// The look as a coarse grid of brightness.
    pub fn print(&mut self) -> Result<&Print> {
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

    #[test]
    fn a_step_that_changed_nothing_is_told_from_one_that_typed_a_letter() {
        // A screen the size of a laptop's, in points: the tolerance is
        // counted in cells of a grid laid over the whole screen.
        let image = |block| image::load_from_memory(&png_with(1512, 982, block)).unwrap();
        let print = |block| Print::fine(&image(block));
        let empty = print(None);
        assert!(empty.same_screen(&print(None)));
        // A text cursor, two points wide and sixteen high, that blinked.
        assert!(empty.same_screen(&print(Some((700, 500, 2, 16)))));
        // A letter was typed: a glyph, and the cursor moved on from where it was.
        let before = print(Some((700, 500, 2, 16)));
        let after = {
            let mut typed = image(Some((700, 504, 8, 10))).to_rgb8();
            for y in 500..516 {
                for x in 710..712 {
                    typed.put_pixel(x, y, image::Rgb([255, 255, 255]));
                }
            }
            Print::fine(&DynamicImage::ImageRgb8(typed))
        };
        assert!(!before.same_screen(&after));
        // A box that was ticked, and a window that opened.
        assert!(!empty.same_screen(&print(Some((100, 100, 16, 16)))));
        assert!(!empty.same_screen(&print(Some((100, 100, 300, 200)))));
        // Prints of different grids are never the same screen.
        assert!(!empty.same_screen(&Print::of(&image(None))));
    }
}
