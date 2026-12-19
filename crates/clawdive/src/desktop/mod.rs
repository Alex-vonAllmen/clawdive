//! The desktop: taking screenshots and performing approved actions.

pub mod keymap;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod mock;

use crate::config::{ScreenConfig, Typing};
use crate::llm::Image;
use anyhow::{anyhow, Context, Result};
use base64::Engine;
use clawdive_core::action::ModelPoint;
use clawdive_core::control::Control;
use clawdive_core::geometry::{fit_image, map_point, CoordSpace, ScreenPoint, Size};
use clawdive_core::policy::Approved;
use std::io::Cursor;

/// A raw capture straight from the platform.
pub struct RawCapture {
    /// Encoded image bytes (PNG or JPEG).
    pub bytes: Vec<u8>,
    /// Size of the captured display in the units input events use (points on
    /// macOS). This differs from the image's pixel size on Retina displays.
    pub screen: Size,
}

/// What the model saw, and how to map its answers back to the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// The coordinate system the model answers in.
    pub space: CoordSpace,
    /// Pixel size of the screenshot the model was sent.
    pub image: Size,
    /// Size of the screen in input-event units.
    pub screen: Size,
}

impl Frame {
    /// Maps a point the model wrote to a screen position. Always on screen.
    pub fn to_screen(&self, point: ModelPoint) -> ScreenPoint {
        map_point(self.space, point, self.image, self.screen)
    }
}

/// A screenshot prepared for the model.
pub struct Shot {
    /// The image to send.
    pub image: Image,
    /// The JPEG bytes, for trace files.
    pub jpeg: Vec<u8>,
    /// Size of the screen in input-event units.
    pub screen: Size,
}

/// A desktop the agent can see and act on.
pub trait Desktop {
    /// Captures the main display.
    fn capture(&mut self) -> Result<RawCapture>;

    /// Performs an approved action. `frame` describes the screenshot the
    /// model was looking at when it chose the action.
    ///
    /// Taking [`Approved`] rather than an action is what ties every input
    /// event to the safety gate: the token cannot be built outside
    /// `clawdive_core::policy::authorize`.
    fn perform(&mut self, approved: &Approved, frame: &Frame) -> Result<()>;

    /// The pointer's position in input-event units, if it can be read.
    fn pointer(&mut self) -> Option<(i64, i64)> {
        None
    }

    /// The button, link or other control at a screen position, if the
    /// desktop can tell. Used to ask before a click on a control whose
    /// label says that it sends, pays, deletes or publishes.
    fn control_at(&mut self, _at: ScreenPoint) -> Option<Control> {
        None
    }

    /// An identifier for the frontmost application, if it can be read.
    fn frontmost(&mut self) -> Option<String> {
        None
    }

    /// Brings the application with that identifier to the front.
    fn activate(&mut self, _id: &str) {}

    /// Whether the user has asked, through this desktop, for the run to
    /// stop. Checked before each model call and before each action.
    fn stop_requested(&mut self) -> bool {
        false
    }
}

/// Downscales a capture to the configured limits and encodes it as JPEG.
pub fn prepare(capture: &RawCapture, config: &ScreenConfig) -> Result<Shot> {
    let decoded = image::load_from_memory(&capture.bytes).context("decoding the screenshot")?;
    encode(decoded, capture.screen, config)
}

/// [`prepare`] for a capture that settle detection has already looked at,
/// so that it is not decoded a second time.
pub fn prepare_look(look: crate::settle::Look, config: &ScreenConfig) -> Result<Shot> {
    let (raw, decoded) = look.into_parts();
    let decoded = match decoded {
        Some(decoded) => decoded,
        None => image::load_from_memory(&raw.bytes).context("decoding the screenshot")?,
    };
    encode(decoded, raw.screen, config)
}

fn encode(decoded: image::DynamicImage, screen: Size, config: &ScreenConfig) -> Result<Shot> {
    let original = Size { w: decoded.width(), h: decoded.height() };
    if original.w == 0 || original.h == 0 {
        return Err(anyhow!("the screenshot is empty"));
    }
    let target = fit_image(original, config.max_edge, config.max_patches);
    let resized = if target == original {
        decoded
    } else {
        decoded.resize_exact(target.w, target.h, image::imageops::FilterType::Triangle)
    };
    let rgb = resized.to_rgb8();
    let mut jpeg = Vec::new();
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut jpeg), config.jpeg_quality);
    encoder
        .encode(rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
        .context("encoding the screenshot as JPEG")?;
    let base64 = base64::engine::general_purpose::STANDARD.encode(&jpeg);
    Ok(Shot { image: Image { media_type: "image/jpeg".into(), base64, size: target }, jpeg, screen })
}

/// Whether `id` looks like a bundle identifier (`com.apple.Safari`). Used
/// before an identifier is handed to another program.
pub(crate) fn is_bundle_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 255
        && !id.starts_with('-')
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Extracts the identifier from `lsappinfo` output.
///
/// The first line is `"CFBundleIdentifier"="com.apple.Safari"`. Some macOS
/// versions print further lines after it, which must not end up in the
/// identifier.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn parse_bundle_id(output: &str) -> Option<String> {
    let line = output.lines().find(|line| line.contains('='))?;
    let (_, value) = line.split_once('=')?;
    let id = value.trim().trim_matches('"');
    is_bundle_id(id).then(|| id.to_string())
}

/// The desktop for this platform. `typing` chooses how text is entered.
#[cfg(target_os = "macos")]
pub fn native(typing: Typing) -> Result<Box<dyn Desktop>> {
    Ok(Box::new(macos::MacDesktop::new(typing)?))
}

/// The desktop for this platform.
#[cfg(not(target_os = "macos"))]
pub fn native(_typing: Typing) -> Result<Box<dyn Desktop>> {
    Err(anyhow!(
        "clawdive controls macOS only. On this platform it can run against the built-in mock \
         desktop for testing: set CLAWDIVE_MOCK_DESKTOP=1"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_ids() {
        assert_eq!(
            parse_bundle_id("\"CFBundleIdentifier\"=\"com.apple.Safari\"\n"),
            Some("com.apple.Safari".into())
        );
        assert_eq!(parse_bundle_id("\"CFBundleIdentifier\"=[ NULL ]"), None);
        assert_eq!(parse_bundle_id(""), None);
        assert_eq!(parse_bundle_id("no identifier here"), None);
    }

    #[test]
    fn bundle_id_ignores_trailing_lines() {
        // Seen on a real Mac: the identifier line is followed by more output.
        let output = "\"CFBundleIdentifier\"=\"com.apple.TextEdit\"\n    bundle path=[ NULL ] \n    \
                      executable path=[ NULL ] \n !cgsConnection !signalled type=[ NULL ]  flavor=[ NULL ]  \
                      Version=[ NULL ]  Arch=!!none.\n";
        assert_eq!(parse_bundle_id(output), Some("com.apple.TextEdit".into()));
    }

    #[test]
    fn bundle_id_shape() {
        assert!(is_bundle_id("com.apple.Terminal"));
        assert!(is_bundle_id("com.googlecode.iterm2"));
        assert!(is_bundle_id("org.example.my-app_2"));
        assert!(!is_bundle_id(""));
        assert!(!is_bundle_id("-b"));
        assert!(!is_bundle_id("com.apple.Terminal\""));
        assert!(!is_bundle_id("com.apple.Terminal\n  bundle path"));
        assert!(!is_bundle_id("has space"));
    }

    #[test]
    fn prepare_downscales_and_reports_sizes() {
        let capture = RawCapture { bytes: mock::png(3024, 1964), screen: Size { w: 1512, h: 982 } };
        let shot = prepare(&capture, &ScreenConfig::default()).unwrap();
        // Same result as the documented sizing rule.
        assert_eq!(shot.image.size, fit_image(Size { w: 3024, h: 1964 }, 1568, 1568));
        assert!(shot.image.size.w <= 1568);
        assert_eq!(shot.screen, Size { w: 1512, h: 982 });
        assert_eq!(shot.image.media_type, "image/jpeg");

        let jpeg = base64::engine::general_purpose::STANDARD.decode(&shot.image.base64).unwrap();
        assert_eq!(jpeg, shot.jpeg);
        let decoded = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (shot.image.size.w, shot.image.size.h));
    }

    #[test]
    fn prepare_keeps_small_images_at_their_size() {
        let capture = RawCapture { bytes: mock::png(640, 400), screen: Size { w: 640, h: 400 } };
        let shot = prepare(&capture, &ScreenConfig::default()).unwrap();
        assert_eq!(shot.image.size, Size { w: 640, h: 400 });
    }

    #[test]
    fn prepare_rejects_garbage() {
        let capture = RawCapture { bytes: b"not an image".to_vec(), screen: Size { w: 1, h: 1 } };
        assert!(prepare(&capture, &ScreenConfig::default()).is_err());
    }

    #[test]
    fn frame_maps_retina_coordinates_to_points() {
        let frame = Frame {
            space: CoordSpace::ImagePixels,
            image: Size { w: 1512, h: 982 },
            screen: Size { w: 1512, h: 982 },
        };
        assert_eq!(frame.to_screen(ModelPoint { x: 100, y: 200 }), ScreenPoint { x: 100, y: 200 });
        let half = Frame { image: Size { w: 756, h: 491 }, ..frame };
        assert_eq!(half.to_screen(ModelPoint { x: 100, y: 200 }), ScreenPoint { x: 201, y: 401 });
    }
}
