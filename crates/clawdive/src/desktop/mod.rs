//! The desktop: taking screenshots and performing approved actions.

pub mod frame;
pub mod keymap;
pub mod lock;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod mock;
pub mod shots;

use crate::config::{ScreenConfig, Typing};
use crate::llm::Image;
use anyhow::{anyhow, Context, Result};
use base64::Engine;
use clawdive_core::action::ModelPoint;
use clawdive_core::control::Control;
use clawdive_core::geometry::{fit_image, map_point, CoordSpace, ScreenPoint, Size};
use clawdive_core::policy::Approved;
use std::io::Cursor;
use std::time::Duration;

/// A raw capture straight from the platform.
pub struct RawCapture {
    /// Encoded image bytes (PNG or JPEG).
    pub bytes: Vec<u8>,
    /// Size of the captured display in the units input events use (points on
    /// macOS). This differs from the image's pixel size on Retina displays.
    pub screen: Size,
}

/// A rectangle on the screen, in the units input events use. A window can
/// reach past the screen's edge, so the corner may be negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    /// The left edge.
    pub x: i64,
    /// The top edge.
    pub y: i64,
    /// The width.
    pub w: u32,
    /// The height.
    pub h: u32,
}

impl Area {
    /// The right edge, exclusive.
    pub fn right(&self) -> i64 {
        self.x + i64::from(self.w)
    }

    /// The bottom edge, exclusive.
    pub fn bottom(&self) -> i64 {
        self.y + i64::from(self.h)
    }

    /// Whether `point` is inside.
    pub fn contains(&self, point: ScreenPoint) -> bool {
        let (x, y) = (i64::from(point.x), i64::from(point.y));
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// The part of this area that lies inside `other`, if any does.
    pub fn within(&self, other: Area) -> Option<Area> {
        let (left, top) = (self.x.max(other.x), self.y.max(other.y));
        let (right, bottom) = (self.right().min(other.right()), self.bottom().min(other.bottom()));
        (right > left && bottom > top).then(|| Area {
            x: left,
            y: top,
            w: (right - left) as u32,
            h: (bottom - top) as u32,
        })
    }
}

/// A window on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// The name of the app it belongs to.
    pub app: String,
    /// That app's bundle identifier (`com.apple.Safari`). Empty where the
    /// desktop cannot tell it; an entry of the user's lists that is an
    /// identifier then matches no window.
    pub id: String,
    /// Where it is.
    pub area: Area,
    /// The desktop vouches that this window hides what is behind it. Only
    /// a desktop that leaves private apps out of its captures by other
    /// means should say so: a window can be see-through.
    pub covers: bool,
    /// An ordinary app window, as opposed to a menu, the Dock or an overlay.
    pub ordinary: bool,
}

/// One element of a window, as the accessibility interface describes it:
/// a button, a field, a line of text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Element {
    /// How deep it sits in the window: 0 for the window's own children.
    pub depth: u32,
    /// What kind of thing it is, in the system's word: `AXButton`.
    pub role: String,
    /// Its title or description.
    pub label: String,
    /// What it holds: the text in a field, whether a box is ticked. Never
    /// given for a field that hides what is typed.
    pub value: String,
    /// Where it is on the screen. `None` if the system does not say.
    pub area: Option<Area>,
    /// Whether it can be used at the moment.
    pub enabled: bool,
    /// Whether it has the keyboard's focus.
    pub focused: bool,
    /// Whether it hides what is typed into it.
    pub secure: bool,
}

/// The window in front, as a tree of elements written out in order: each
/// element is followed by what it contains.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WindowTree {
    /// The app the window belongs to.
    pub app: String,
    /// That app's bundle identifier, or empty where it is not known.
    pub id: String,
    /// The window's title.
    pub window: String,
    /// The elements.
    pub elements: Vec<Element>,
    /// The window has more elements than were read.
    pub cut: bool,
}

impl WindowTree {
    /// Reads a tree as a host writes it: `app`, `bundle`, `window`, `cut`,
    /// and `elements`, each with `depth`, `role`, `label`, `value`, a place as
    /// `x`, `y`, `w`, `h`, and `enabled`, `focused` and `secure`. `None`
    /// if there are no elements to read.
    pub fn from_wire(value: &serde_json::Value) -> Option<WindowTree> {
        use serde_json::Value;
        let text = |value: &Value, key: &str| {
            value.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_string()
        };
        let flag = |value: &Value, key: &str, otherwise: bool| {
            value.get(key).and_then(Value::as_bool).unwrap_or(otherwise)
        };
        let place = |value: &Value| -> Option<Area> {
            let number = |key: &str| value.get(key).and_then(Value::as_f64).filter(|n| n.is_finite());
            let (x, y, w, h) = (number("x")?, number("y")?, number("w")?, number("h")?);
            (w >= 0.0 && h >= 0.0).then(|| Area {
                x: x.floor() as i64,
                y: y.floor() as i64,
                w: w.ceil() as u32,
                h: h.ceil() as u32,
            })
        };
        let elements = value
            .get("elements")
            .and_then(Value::as_array)?
            .iter()
            .map(|element| {
                let secure = flag(element, "secure", false);
                Element {
                    depth: element.get("depth").and_then(Value::as_u64).unwrap_or(0).min(64) as u32,
                    role: text(element, "role"),
                    label: text(element, "label"),
                    // What a field that hides its text holds is not taken,
                    // whatever was sent.
                    value: if secure { String::new() } else { text(element, "value") },
                    area: place(element),
                    enabled: flag(element, "enabled", true),
                    focused: flag(element, "focused", false),
                    secure,
                }
            })
            .collect();
        Some(WindowTree {
            app: text(value, "app"),
            id: Some(text(value, "bundle")).filter(|id| is_bundle_id(id)).unwrap_or_default(),
            window: text(value, "window"),
            elements,
            cut: flag(value, "cut", false),
        })
    }
}

/// A line of text that the desktop read in a capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextLine {
    /// The text.
    pub text: String,
    /// Where it is on the screen.
    pub area: Area,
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

    /// Types a part of a stored credential into the field that has the
    /// keyboard's focus. `approved` is the `fill` action the gate let
    /// through; `text` is what to type, which the action itself never
    /// holds.
    ///
    /// It is typed key by key, never put on the clipboard, and never
    /// written to a log.
    fn fill(&mut self, _approved: &Approved, _text: &crate::credentials::Secret) -> Result<()> {
        Err(anyhow!("this desktop cannot fill in a stored credential"))
    }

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

    /// Whether the keyboard's focus is in a password field. `None` if the
    /// desktop cannot tell.
    fn password_field_focused(&mut self) -> Option<bool> {
        None
    }

    /// What the keyboard would press: the element that has the focus, and
    /// the default button of its window, which Return presses wherever
    /// the focus is. Used to ask before Return or Space lands on a button
    /// whose label says that it sends, pays, deletes or publishes. Empty
    /// if the desktop cannot tell.
    fn key_targets(&mut self) -> clawdive_core::control::KeyTargets {
        clawdive_core::control::KeyTargets::default()
    }

    /// Whether the user has used the mouse or keyboard themselves since
    /// this was last asked, as far as this desktop notices by itself. A
    /// desktop that reports the pointer's position need not: the agent
    /// sees a moved pointer on its own.
    fn user_input_seen(&mut self) -> bool {
        false
    }

    /// Names the apps whose windows must not be in a capture. A desktop
    /// that can leave them out of the image itself does; the engine blanks
    /// them either way, from [`Desktop::windows`].
    fn keep_out(&mut self, _apps: &[String]) {}

    /// The windows on the screen, front to back. `None` if the desktop
    /// cannot tell, in which case no screenshot is sent while the user has
    /// private apps listed.
    fn windows(&mut self) -> Option<Vec<Window>> {
        None
    }

    /// The bundle identifier of the app that an `open_app` with this name
    /// would open. `None` if the desktop cannot tell, or knows no such
    /// app. The user's lists are then applied to the name alone; whatever
    /// opens is checked again, by its window, before anything is done in
    /// it.
    fn app_id(&mut self, _app: &str) -> Option<String> {
        None
    }

    /// The text in the most recent capture, read on this machine.
    /// `Ok(None)` if this desktop cannot read text at all. An error means
    /// it can but did not manage this time, and the capture is then not
    /// sent: it has not been checked.
    fn read_text(&mut self) -> Result<Option<Vec<TextLine>>> {
        Ok(None)
    }

    /// An identifier for the frontmost application, if it can be read.
    fn frontmost(&mut self) -> Option<String> {
        None
    }

    /// The front window as a tree of its elements, read through the
    /// accessibility interface. With it a task can be worked on from text,
    /// with no screenshot sent. `None` if the desktop cannot read one, or
    /// the app in front gives none.
    fn window_tree(&mut self) -> Option<WindowTree> {
        None
    }

    /// The address of the web page in the front window, if the app in
    /// front is a browser and the desktop can read it there. Used to keep
    /// the agent off sites the user has blocked, whichever way it got
    /// there. `None` where the desktop cannot tell: the page is then not
    /// checked.
    fn page_address(&mut self) -> Option<String> {
        None
    }

    /// Brings the application with that identifier to the front.
    fn activate(&mut self, _id: &str) {}

    /// Whether the user has asked, through this desktop, for the run to
    /// stop. Checked before each model call and before each action.
    fn stop_requested(&mut self) -> bool {
        false
    }

    /// The text on the clipboard, as it is. `None` where there is none or
    /// the desktop cannot read it.
    fn clipboard_text(&mut self) -> Option<Vec<u8>> {
        None
    }

    /// The browser macOS opens web links in, by bundle identifier in lower
    /// case. `None` where the desktop cannot tell.
    fn default_browser(&mut self) -> Option<String> {
        None
    }

    /// The task is about to drive apps by a way that does not pass through
    /// this desktop: a script it runs itself. A desktop that shows that the
    /// screen is taken, shows it from here on. Looking at the screen and
    /// acting on it through the desktop need no such word.
    fn in_use(&mut self) {}

    /// Whether the last screenshot was taken without the windows of the
    /// apps given to [`Desktop::keep_out`], so that what lies over such a
    /// window is shown as it is. Where it was not, such a window is
    /// blacked out whole. For telling the user which it is; nothing is
    /// decided by it.
    fn private_left_out(&mut self) -> bool {
        false
    }

    /// The same question as [`Desktop::stop_requested`], in a form that can
    /// be put while this desktop is not at hand: by a request that waits
    /// for the model, several calls below the task. `None` where a stop
    /// cannot come in while the task waits, as in a terminal, where the
    /// way to stop is to end the program.
    fn stop_watch(&mut self) -> Option<crate::llm::interrupt::StopWatch> {
        None
    }
}

/// Downscales a capture to the configured limits and encodes it as JPEG.
pub fn prepare(capture: &RawCapture, config: &ScreenConfig) -> Result<Shot> {
    let decoded = image::load_from_memory(&capture.bytes).context("decoding the screenshot")?;
    encode(decoded, capture.screen, config, &[])
}

/// [`prepare`] for a picture that is decoded already, which shows a
/// screen of `screen` units.
pub fn prepare_decoded(decoded: image::DynamicImage, screen: Size, config: &ScreenConfig) -> Result<Shot> {
    encode(decoded, screen, config, &[])
}

/// [`prepare`] for a capture that settle detection may already have looked
/// at, so that it is not decoded a second time. `blank` lists the parts of
/// the screen that must not leave the machine; they are painted over.
pub fn prepare_look(look: crate::settle::Look, config: &ScreenConfig, blank: &[Area]) -> Result<Shot> {
    let (raw, decoded) = look.into_parts();
    let decoded = match decoded {
        Some(decoded) => decoded,
        None => image::load_from_memory(&raw.bytes).context("decoding the screenshot")?,
    };
    encode(decoded, raw.screen, config, blank)
}

fn encode(decoded: image::DynamicImage, screen: Size, config: &ScreenConfig, blank: &[Area]) -> Result<Shot> {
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
    let mut rgb = resized.to_rgb8();
    crate::screenguard::blank(&mut rgb, screen, blank);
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

/// The browsers that are asked for the address of their page, by bundle
/// identifier in lower case. The Mac app keeps the same list.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const BROWSER_IDS: &[&str] = &[
    "com.apple.safari",
    "com.apple.safaritechnologypreview",
    "com.google.chrome",
    "com.google.chrome.beta",
    "com.google.chrome.canary",
    "org.chromium.chromium",
    "org.mozilla.firefox",
    "org.mozilla.firefoxdeveloperedition",
    "org.mozilla.nightly",
    "company.thebrowser.browser",
    "company.thebrowser.dia",
    "com.microsoft.edgemac",
    "com.brave.browser",
    "com.operasoftware.opera",
    "com.vivaldi.vivaldi",
    "com.kagi.kagimacos",
    "com.duckduckgo.macos.browser",
    "com.openai.atlas",
];

/// The browser that opens web links, read from what
/// `defaults read com.apple.LaunchServices/com.apple.launchservices.secure
/// LSHandlers` prints: the app set for `https`, or for `http` where only
/// that is set. A Mac on which the choice was never changed has neither,
/// and opens links in Safari.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn default_browser_in(handlers: &str) -> String {
    let mut found: [Option<String>; 2] = [None, None];
    // One block per handler, between braces; a block may hold a block of
    // its own for preferred versions, which names no app.
    let mut scheme: Option<String> = None;
    let mut app: Option<String> = None;
    let mut depth = 0usize;
    for line in handlers.lines() {
        let line = line.trim();
        if line.ends_with('{') {
            depth += 1;
            if depth == 1 {
                (scheme, app) = (None, None);
            }
            continue;
        }
        if line.starts_with('}') {
            if depth == 1 {
                let place = match scheme.as_deref() {
                    Some("https") => Some(0),
                    Some("http") => Some(1),
                    _ => None,
                };
                if let (Some(place), Some(app)) = (place, app.take()) {
                    found[place] = Some(app);
                }
            }
            depth = depth.saturating_sub(1);
            continue;
        }
        if depth != 1 {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim().trim_end_matches(';').trim().trim_matches('"').to_lowercase();
        match key.trim() {
            "LSHandlerURLScheme" => scheme = Some(value),
            "LSHandlerRoleAll" if value != "-" && !value.is_empty() => app = Some(value),
            _ => {}
        }
    }
    let [https, http] = found;
    https.or(http).unwrap_or_else(|| "com.apple.safari".to_string())
}

/// The name macOS gives the browser with this bundle identifier, for the
/// ones known here.
pub fn browser_name(id: &str) -> Option<&'static str> {
    Some(match id.to_lowercase().as_str() {
        "com.apple.safari" => "Safari",
        "com.apple.safaritechnologypreview" => "Safari Technology Preview",
        "com.google.chrome" => "Google Chrome",
        "com.google.chrome.beta" => "Google Chrome Beta",
        "com.google.chrome.canary" => "Google Chrome Canary",
        "org.chromium.chromium" => "Chromium",
        "org.mozilla.firefox" => "Firefox",
        "org.mozilla.firefoxdeveloperedition" => "Firefox Developer Edition",
        "org.mozilla.nightly" => "Firefox Nightly",
        "company.thebrowser.browser" => "Arc",
        "company.thebrowser.dia" => "Dia",
        "com.microsoft.edgemac" => "Microsoft Edge",
        "com.brave.browser" => "Brave Browser",
        "com.operasoftware.opera" => "Opera",
        "com.vivaldi.vivaldi" => "Vivaldi",
        "com.kagi.kagimacos" => "Orion",
        "com.duckduckgo.macos.browser" => "DuckDuckGo",
        "com.openai.atlas" => "ChatGPT Atlas",
        _ => return None,
    })
}

/// Whether the app with this bundle identifier is a browser that is asked
/// where its page is.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn is_browser_id(id: &str) -> bool {
    BROWSER_IDS.contains(&id.to_lowercase().as_str())
}

/// Whether the app with this bundle identifier is a browser built on
/// Chromium, which describes a page's controls only once it is asked to.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn is_chromium_browser(id: &str) -> bool {
    let id = id.to_lowercase();
    ["com.google.chrome", "org.chromium.chromium", "com.microsoft.edgemac", "com.brave.browser"]
        .iter()
        .any(|known| id == *known || id.starts_with(&format!("{known}.")))
        || ["com.operasoftware.opera", "com.vivaldi.vivaldi", "company.thebrowser.browser"]
            .contains(&id.as_str())
}

/// What a browser gave as its page's address, if it is a web address:
/// trimmed, and cut to a length no real address reaches.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn usable_address(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let lower = raw.to_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://")).then(|| raw.chars().take(4096).collect())
}

/// What the model is told when an app was opened and did not come to the
/// front. `front` is the identifier of the app that is there instead.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn not_in_front(app: &str, front: Option<&str>, waited: Duration) -> String {
    let there = match front {
        Some(front) => format!("{front} is"),
        None => "another app may be".to_string(),
    };
    format!(
        "{app} was opened but had not come to the front after {} s; {there} in front, and keys sent now \
         would go there. Look at the screen before going on. If {app} is still starting, wait; if its \
         window is behind another, bring it forward with a click on it or on its icon in the Dock.",
        waited.as_secs()
    )
}

/// The layer of windows from which on they are the system's own: the Dock
/// at 20, the menu bar at 24, and what is drawn over everything. Panels
/// and dialogs that float above apps' windows are below it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const SYSTEM_LAYER: i64 = 20;

/// Whether an accessibility role is that of a window or of something that
/// stands as one: a dialog, a sheet.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn is_window_role(role: &str) -> bool {
    matches!(role, "AXWindow" | "AXSheet" | "AXDialog" | "AXSystemDialog" | "AXDrawer")
}

/// Extracts the process number from `lsappinfo` output: `"pid"=4711`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn parse_pid(output: &str) -> Option<i32> {
    let line = output.lines().find(|line| line.contains('='))?;
    let (_, value) = line.split_once('=')?;
    value.trim().trim_matches('"').parse::<i32>().ok().filter(|pid| *pid > 0)
}

/// The process number in everything `lsappinfo` has on an app, which
/// holds it as `pid = 4711` among other things on a line.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn pid_in_info(output: &str) -> Option<i32> {
    for line in output.lines() {
        let mut words = line.split_whitespace().peekable();
        while let Some(word) = words.next() {
            let number = if word == "pid" && words.peek() == Some(&"=") {
                words.next();
                words.next()
            } else {
                word.strip_prefix("pid=")
            };
            if let Some(pid) = number.and_then(|n| n.trim_matches('"').parse::<i32>().ok()).filter(|p| *p > 0)
            {
                return Some(pid);
            }
        }
    }
    None
}

/// An accessibility error of macOS in words, with its number.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn ax_error(code: i32) -> String {
    let name = match code {
        0 => "ok",
        -25200 => "failure",
        -25201 => "illegal argument",
        -25202 => "the element is gone",
        -25204 => "the app did not answer in time",
        -25205 => "the app does not have this attribute",
        -25208 => "not implemented by the app",
        -25211 => "accessibility is not permitted for this program",
        -25212 => "no value",
        _ => "another error",
    };
    format!("{name} ({code})")
}

/// Says what ClawDive can read of the app in front and of what is under
/// the pointer, after `wait`: for finding out why a button's label or a
/// page's address is not found. It reads, and asks the app in front to
/// describe its windows as a task would; nothing is clicked or typed.
#[cfg(target_os = "macos")]
pub fn look(wait: Duration, say: &mut dyn FnMut(String)) {
    macos::look(wait, say);
}

/// Says what ClawDive can read of the app in front. Only on macOS.
#[cfg(not(target_os = "macos"))]
pub fn look(_wait: Duration, say: &mut dyn FnMut(String)) {
    say("This looks at the app in front through macOS's accessibility interface, and runs only on a Mac."
        .into());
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

/// The desktop for a task: [`native`], holding the screen until it is
/// dropped, so that a second task started meanwhile is turned away.
/// `holder` says in a few words who this task is from.
#[cfg(target_os = "macos")]
pub fn native_for_task(typing: Typing, holder: &str, frame: bool) -> Result<Box<dyn Desktop>> {
    let lock = lock::DesktopLock::acquire_default(holder)?;
    let frame = frame::ScreenFrame::for_this_engine(frame);
    Ok(Box::new(macos::MacDesktop::new(typing)?.holding(lock).framed(frame)))
}

/// The desktop for a task on this platform.
#[cfg(not(target_os = "macos"))]
pub fn native_for_task(typing: Typing, _holder: &str, _frame: bool) -> Result<Box<dyn Desktop>> {
    native(typing)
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
    fn the_browser_that_opens_links_is_read_from_the_settings() {
        // As `defaults read` prints it, with the handlers of other schemes
        // around it and a block inside the block.
        let chrome = r#"(
        {
        LSHandlerPreferredVersions =         {
            LSHandlerRoleAll = "-";
        };
        LSHandlerRoleAll = "com.docker.docker";
        LSHandlerURLScheme = "docker-desktop";
    },
        {
        LSHandlerPreferredVersions =         {
            LSHandlerRoleAll = "-";
        };
        LSHandlerRoleAll = "com.google.chrome";
        LSHandlerURLScheme = https;
    },
        {
        LSHandlerPreferredVersions =         {
            LSHandlerRoleAll = "-";
        };
        LSHandlerRoleAll = "org.mozilla.firefox";
        LSHandlerURLScheme = http;
    },
        {
        LSHandlerContentType = "public.html";
        LSHandlerRoleAll = "com.apple.safari";
    }
)"#;
        assert_eq!(default_browser_in(chrome), "com.google.chrome");
        // Only http set: that one.
        let firefox = chrome.replace("LSHandlerURLScheme = https;", "LSHandlerURLScheme = ftp;");
        assert_eq!(default_browser_in(&firefox), "org.mozilla.firefox");
        // Never changed, as on the Mac this was written for: Safari.
        let untouched = "(\n    {\n    LSHandlerRoleAll = \"com.anthropic.claudefordesktop\";\n    LSHandlerURLScheme = claude;\n    }\n)";
        assert_eq!(default_browser_in(untouched), "com.apple.safari");
        assert_eq!(default_browser_in(""), "com.apple.safari");
        assert_eq!(browser_name("com.google.Chrome"), Some("Google Chrome"));
        assert_eq!(browser_name("com.example.other"), None);
    }

    #[test]
    fn an_app_that_stayed_behind_is_named_with_what_is_in_front() {
        let said = not_in_front("Google Chrome", Some("com.apple.Terminal"), Duration::from_secs(14));
        assert!(said.starts_with("Google Chrome was opened but had not come to the front after 14 s"));
        assert!(said.contains("com.apple.Terminal is in front, and keys sent now would go there"));
        let unknown = not_in_front("Notes", None, Duration::from_secs(14));
        assert!(unknown.contains("another app may be in front"));
    }

    #[test]
    fn browsers_are_known_by_their_identifiers() {
        assert!(is_browser_id("com.google.Chrome") && is_browser_id("com.apple.Safari"));
        assert!(!is_browser_id("com.apple.Terminal") && !is_browser_id(""));
        // The ones that describe a page only when asked.
        assert!(is_chromium_browser("com.google.Chrome") && is_chromium_browser("com.google.Chrome.canary"));
        assert!(is_chromium_browser("com.brave.Browser") && is_chromium_browser("com.microsoft.edgemac"));
        assert!(!is_chromium_browser("com.apple.Safari") && !is_chromium_browser("org.mozilla.firefox"));
        assert!(!is_chromium_browser("com.google.chromeremotedesktop"));
    }

    #[test]
    fn only_a_web_address_counts_as_a_page() {
        assert_eq!(
            usable_address("  https://mail.google.com/mail/u/0/#inbox\n").as_deref(),
            Some("https://mail.google.com/mail/u/0/#inbox")
        );
        assert_eq!(usable_address("HTTP://example.com").as_deref(), Some("HTTP://example.com"));
        for not in ["", "file:///Users/sam/notes.html", "chrome://settings", "about:blank", "mail.google.com"]
        {
            assert_eq!(usable_address(not), None, "{not}");
        }
        assert_eq!(usable_address(&format!("https://example.com/{}", "a".repeat(9000))).unwrap().len(), 4096);
    }

    #[test]
    fn a_process_number_is_read_from_the_systems_list() {
        assert_eq!(parse_pid("\"pid\"=4711\n"), Some(4711));
        assert_eq!(parse_pid("pid = 12"), Some(12));
        for not in ["", "\"pid\"=[ NULL ]", "\"pid\"=0", "\"pid\"=-3", "nothing here"] {
            assert_eq!(parse_pid(not), None, "{not}");
        }
        let whole = "\"Google Chrome\" ASN:0x0-0x5f05f: \n    bundleID=\"com.google.Chrome\"\n    \
                     pid = 4711 type=\"Foreground\" flavor=3 Version=\"131\"\n    parentASN=\"x\"";
        assert_eq!(pid_in_info(whole), Some(4711));
        // What a real Mac answered when asked for the process alone.
        let alone = "[ NULL ]  [ NULL ]  \n    bundleID=[ NULL ] \n    bundle path=[ NULL ] \n    \
                     executable path=[ NULL ] \n    pid = 64468 !cgsConnection !signalled type=[ NULL ]";
        assert_eq!(parse_pid(alone), None);
        assert_eq!(pid_in_info(alone), Some(64468));
        assert_eq!(pid_in_info("  pid=12 type=\"UIElement\""), Some(12));
        assert_eq!(pid_in_info("bundleID=\"com.rapid = 5\"\nnothing"), None);
        assert_eq!(pid_in_info(""), None);
        assert_eq!(ax_error(-25204), "the app did not answer in time (-25204)");
        assert_eq!(ax_error(-1), "another error (-1)");
    }

    #[test]
    fn a_window_is_its_own_window() {
        for role in ["AXWindow", "AXSheet", "AXDialog"] {
            assert!(is_window_role(role), "{role}");
        }
        for role in ["AXButton", "AXTextArea", "AXGroup", ""] {
            assert!(!is_window_role(role), "{role}");
        }
    }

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
