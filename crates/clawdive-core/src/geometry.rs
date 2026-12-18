//! Screenshot sizing and coordinate mapping.
//!
//! A model sees a downscaled screenshot and answers in that image's
//! coordinates (or on a 0-1000 grid). [`map_point`] converts such a point to
//! screen points and guarantees the result lies on the screen, whatever the
//! model wrote. That guarantee is checked for all inputs in `proofs.rs`.

use crate::action::ModelPoint;

/// A width and height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    /// Width.
    pub w: u32,
    /// Height.
    pub h: u32,
}

/// A position on the screen, in the units of the screen [`Size`] given to
/// [`map_point`] (points on macOS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenPoint {
    /// Horizontal position, `0 <= x < screen.w`.
    pub x: u32,
    /// Vertical position, `0 <= y < screen.h`.
    pub y: u32,
}

/// The coordinate system a model answers in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordSpace {
    /// Pixels of the screenshot the model was sent. Origin top left.
    ImagePixels,
    /// A 0-1000 grid on each axis, independent of image size.
    Normalized1000,
}

/// Maps a model coordinate on one axis to the screen.
///
/// `extent` is the size of the model's axis (image width, or 1000) and
/// `screen` the size of the screen's. The input is clamped to the axis, then
/// the centre of that cell is scaled. The result is always `< screen` when
/// `screen > 0`, and `0` otherwise.
fn map_axis(value: i64, extent: u32, screen: u32) -> u32 {
    if extent == 0 || screen == 0 {
        return 0;
    }
    let last = i64::from(extent) - 1;
    let clamped = value.clamp(0, last) as u128;
    // (2c + 1) / 2e is the centre of cell c on [0, 1). With c <= e - 1 the
    // numerator is at most 2e - 1, so the quotient is strictly below `screen`.
    // The product needs up to 65 bits, hence u128.
    let scaled = (2 * clamped + 1) * u128::from(screen) / (2 * u128::from(extent));
    // The arithmetic above already keeps `scaled` below `screen`. The clamp
    // makes that hold by construction, so the on-screen guarantee does not
    // rest on reasoning about the division.
    scaled.min(u128::from(screen) - 1) as u32
}

/// Maps a point the model wrote to a point on the screen.
///
/// Out-of-range input is clamped to the nearest edge, so the result is always
/// a valid screen position.
pub fn map_point(space: CoordSpace, point: ModelPoint, image: Size, screen: Size) -> ScreenPoint {
    let (extent_x, extent_y) = match space {
        CoordSpace::ImagePixels => (image.w, image.h),
        // 0 and 1000 are both valid on the grid, hence 1001 cells.
        CoordSpace::Normalized1000 => (1001, 1001),
    };
    ScreenPoint { x: map_axis(point.x, extent_x, screen.w), y: map_axis(point.y, extent_y, screen.h) }
}

/// Whether the pointer sits in the top-left corner of the screen, which the
/// agent treats as the user's emergency stop.
pub fn in_stop_corner(x: i64, y: i64, margin: u32) -> bool {
    let margin = i64::from(margin);
    x <= margin && y <= margin
}

/// Side of the square patch vision models tile an image into.
const PATCH: u32 = 28;

fn patches(length: u32) -> u64 {
    u64::from(length.div_ceil(PATCH))
}

fn fits(size: Size, max_edge: u32, max_patches: u32) -> bool {
    patches(size.w) * u64::from(PATCH) <= u64::from(max_edge)
        && patches(size.h) * u64::from(PATCH) <= u64::from(max_edge)
        && patches(size.w) * patches(size.h) <= u64::from(max_patches)
}

/// The size to downscale a screenshot to before sending it.
///
/// Returns the largest size with the same aspect ratio whose 28-pixel patch
/// grid fits both `max_edge` (longest side, in pixels) and `max_patches`
/// (patch count). An image that already fits is returned unchanged. Sending
/// an image at this size means the model's pixel coordinates need no further
/// correction for server-side resizing.
pub fn fit_image(size: Size, max_edge: u32, max_patches: u32) -> Size {
    if size.w == 0 || size.h == 0 {
        return size;
    }
    if fits(size, max_edge, max_patches) {
        return size;
    }
    if size.h > size.w {
        let flipped = fit_image(Size { w: size.h, h: size.w }, max_edge, max_patches);
        return Size { w: flipped.h, h: flipped.w };
    }
    let aspect = f64::from(size.w) / f64::from(size.h);
    let height_for = |w: u32| -> u32 {
        // Ties go to the even neighbour, matching the reference algorithm.
        let h = (f64::from(w) / aspect).round_ties_even();
        (h as u32).max(1)
    };
    // Invariant: `lo` fits (or is the 1-pixel floor), `hi` does not.
    let (mut lo, mut hi) = (1u32, size.w);
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        if fits(Size { w: mid, h: height_for(mid) }, max_edge, max_patches) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Size { w: lo, h: height_for(lo) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const IMAGE: Size = Size { w: 1456, h: 819 };
    const SCREEN: Size = Size { w: 1728, h: 1117 };

    fn map(space: CoordSpace, x: i64, y: i64) -> ScreenPoint {
        map_point(space, ModelPoint { x, y }, IMAGE, SCREEN)
    }

    #[test]
    fn image_pixels_scale_to_screen() {
        assert_eq!(map(CoordSpace::ImagePixels, 0, 0), ScreenPoint { x: 0, y: 0 });
        let centre = map(CoordSpace::ImagePixels, 728, 409);
        assert!((863..=865).contains(&centre.x), "{centre:?}");
        assert!((557..=559).contains(&centre.y), "{centre:?}");
        assert_eq!(map(CoordSpace::ImagePixels, 1455, 818), ScreenPoint { x: SCREEN.w - 1, y: SCREEN.h - 1 });
    }

    #[test]
    fn out_of_range_input_clamps_to_the_edges() {
        assert_eq!(map(CoordSpace::ImagePixels, -50, -50), ScreenPoint { x: 0, y: 0 });
        assert_eq!(
            map(CoordSpace::ImagePixels, i64::MAX, i64::MAX),
            ScreenPoint { x: SCREEN.w - 1, y: SCREEN.h - 1 }
        );
        assert_eq!(map(CoordSpace::ImagePixels, i64::MIN, 0), ScreenPoint { x: 0, y: 0 });
    }

    #[test]
    fn normalized_grid() {
        assert_eq!(map(CoordSpace::Normalized1000, 0, 0), ScreenPoint { x: 0, y: 0 });
        let centre = map(CoordSpace::Normalized1000, 500, 500);
        assert!((863..=865).contains(&centre.x), "{centre:?}");
        assert_eq!(
            map(CoordSpace::Normalized1000, 1000, 1000),
            ScreenPoint { x: SCREEN.w - 1, y: SCREEN.h - 1 }
        );
    }

    #[test]
    fn degenerate_sizes_map_to_origin() {
        let zero = Size { w: 0, h: 0 };
        let point = ModelPoint { x: 5, y: 5 };
        assert_eq!(map_point(CoordSpace::ImagePixels, point, zero, SCREEN), ScreenPoint { x: 0, y: 0 });
        assert_eq!(map_point(CoordSpace::ImagePixels, point, IMAGE, zero), ScreenPoint { x: 0, y: 0 });
    }

    #[test]
    fn largest_sizes_do_not_overflow() {
        // Found by the Kani harness `mapping_is_total`: the scaled product
        // needs 65 bits at these sizes.
        let huge = Size { w: u32::MAX, h: u32::MAX };
        let point = ModelPoint { x: i64::MAX, y: i64::MAX };
        assert_eq!(
            map_point(CoordSpace::ImagePixels, point, huge, huge),
            ScreenPoint { x: u32::MAX - 1, y: u32::MAX - 1 }
        );
    }

    #[test]
    fn stop_corner() {
        assert!(in_stop_corner(0, 0, 4));
        assert!(in_stop_corner(4, 4, 4));
        assert!(in_stop_corner(-3, 2, 4));
        assert!(!in_stop_corner(5, 0, 4));
        assert!(!in_stop_corner(0, 5, 4));
    }

    #[test]
    fn fit_image_matches_documented_examples() {
        // Standard tier: 1568 px long edge, 1568 patches.
        assert_eq!(fit_image(Size { w: 1920, h: 1080 }, 1568, 1568), Size { w: 1456, h: 819 });
        assert_eq!(fit_image(Size { w: 1075, h: 1520 }, 1568, 1568), Size { w: 924, h: 1307 });
        // Already within limits: unchanged.
        assert_eq!(fit_image(Size { w: 800, h: 600 }, 1568, 1568), Size { w: 800, h: 600 });
    }

    #[test]
    fn fit_image_handles_degenerate_input() {
        assert_eq!(fit_image(Size { w: 0, h: 10 }, 1568, 1568), Size { w: 0, h: 10 });
        let thin = fit_image(Size { w: 100_000, h: 1 }, 1568, 1568);
        assert!(thin.w <= 1568 && thin.h >= 1);
    }

    proptest! {
        #[test]
        fn mapped_points_are_on_screen(
            x in any::<i64>(), y in any::<i64>(),
            iw in 1u32..8000, ih in 1u32..8000,
            sw in 1u32..8000, sh in 1u32..8000,
            normalized in any::<bool>(),
        ) {
            let space = if normalized { CoordSpace::Normalized1000 } else { CoordSpace::ImagePixels };
            let p = map_point(space, ModelPoint { x, y }, Size { w: iw, h: ih }, Size { w: sw, h: sh });
            prop_assert!(p.x < sw && p.y < sh);
        }

        #[test]
        fn mapping_is_monotonic(a in 0i64..3000, b in 0i64..3000, iw in 1u32..3000, sw in 1u32..3000) {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            prop_assert!(map_axis(lo, iw, sw) <= map_axis(hi, iw, sw));
        }

        #[test]
        fn fitted_images_fit_and_never_grow(w in 1u32..12000, h in 1u32..12000) {
            let fitted = fit_image(Size { w, h }, 1568, 1568);
            prop_assert!(fitted.w <= w && fitted.h <= h.max(1));
            prop_assert!(fitted.w >= 1 && fitted.h >= 1);
            // Extreme aspect ratios bottom out at a 1-pixel side and may not
            // fit; everything screenshot-shaped must.
            if w <= 8 * h && h <= 8 * w {
                prop_assert!(fits(fitted, 1568, 1568), "{fitted:?}");
            }
        }
    }
}
