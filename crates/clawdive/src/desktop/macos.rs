//! The macOS desktop: screenshots through `screencapture`, input through
//! Quartz events.
//!
//! Two permissions are needed, both granted to the app that launched clawdive
//! (Terminal, iTerm, ...) under System Settings > Privacy & Security:
//! Screen Recording for screenshots and Accessibility for input events.
//! Without Accessibility, posted events are silently dropped.

use super::keymap;
use super::{Area, Desktop, Frame, RawCapture, Window};
use crate::config::Typing;
use anyhow::{anyhow, bail, Context, Result};
use clawdive_core::action::{Action, Button};
use clawdive_core::control::Control;
use clawdive_core::geometry::{ScreenPoint, Size};
use clawdive_core::keys::{Key, KeyCombo, Modifiers};
use clawdive_core::policy::Approved;
use core_foundation::array::CFArray;
use core_foundation::base::{CFRelease, CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::bundle::{CFBundle, CFBundleGetIdentifier};
use core_foundation::data::{CFData, CFDataRef};
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_foundation::url::CFURL;
use core_graphics::access::ScreenCaptureAccess;
use core_graphics::display::CGDisplay;
use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, EventField, ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::{CGPoint, CGRect};
use core_graphics::window::{
    copy_window_info, kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer,
    kCGWindowListExcludeDesktopElements, kCGWindowListOptionOnScreenOnly, kCGWindowOwnerName,
    kCGWindowOwnerPID,
};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::io::Write;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> u8;
    static kAXTrustedCheckOptionPrompt: CFStringRef;
    /// Returns an `AXUIElementRef` the caller owns.
    fn AXUIElementCreateSystemWide() -> CFTypeRef;
    /// Returns an `AXUIElementRef` the caller owns.
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementSetMessagingTimeout(element: CFTypeRef, seconds: f32) -> i32;
    /// On success `element` receives an `AXUIElementRef` the caller owns.
    fn AXUIElementCopyElementAtPosition(
        application: CFTypeRef,
        x: f32,
        y: f32,
        element: *mut CFTypeRef,
    ) -> i32;
    /// On success `value` receives an object the caller owns.
    fn AXUIElementCopyAttributeValue(
        element: CFTypeRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementSetAttributeValue(element: CFTypeRef, attribute: CFStringRef, value: CFTypeRef) -> i32;
    fn AXUIElementGetPid(element: CFTypeRef, pid: *mut i32) -> i32;
}

/// `kAXErrorSuccess`.
const AX_SUCCESS: i32 = 0;
/// `kAXErrorFailure` and `kAXErrorNoValue`.
const AX_FAILURE: i32 = -25200;
const AX_NO_VALUE: i32 = -25212;
/// How long an app gets to answer a question about its controls. The
/// system's default is six seconds, far too long to hold up a click for.
const AX_TIMEOUT_SECONDS: f32 = 0.5;
/// How many levels above the element under the pointer are searched for
/// the button or link it belongs to: the text of a button on a web page is
/// often an element of its own, a few levels inside the button.
const AX_LEVELS: usize = 5;
/// How far below a browser's window its page is looked for, and among how
/// many elements at most. Each one is a question to the browser.
const AX_PAGE_DEPTH: usize = 12;
const AX_PAGE_ELEMENTS: usize = 300;
/// How long an app gets to describe its windows after it was first asked
/// to, and how often a click's target is looked up again meanwhile.
const AX_WAKE_PAUSE: Duration = Duration::from_millis(250);
const AX_WAKE_TRIES: usize = 3;

/// One attribute of an accessibility element, or the error macOS gave.
fn ax_copy(element: &CFType, name: &'static str) -> std::result::Result<CFType, i32> {
    let attribute = CFString::from_static_string(name);
    let mut value: CFTypeRef = std::ptr::null();
    // SAFETY: `element` is a live accessibility element, `attribute` a live
    // string, and `value` a valid place for the result.
    let status = unsafe {
        AXUIElementCopyAttributeValue(element.as_CFTypeRef(), attribute.as_concrete_TypeRef(), &mut value)
    };
    if status != AX_SUCCESS {
        return Err(status);
    }
    if value.is_null() {
        return Err(AX_NO_VALUE);
    }
    // SAFETY: on success the function hands over an object the caller owns.
    Ok(unsafe { CFType::wrap_under_create_rule(value) })
}

/// One attribute of an accessibility element, if the app answers.
fn ax_attribute(element: &CFType, name: &'static str) -> Option<CFType> {
    ax_copy(element, name).ok()
}

/// The element that stands for the whole screen.
fn ax_system() -> Option<CFType> {
    // SAFETY: no arguments; the result is checked before use and owned.
    let system = unsafe { AXUIElementCreateSystemWide() };
    if system.is_null() {
        return None;
    }
    // SAFETY: a non-null result of a Create function, owned by the caller.
    let system = unsafe { CFType::wrap_under_create_rule(system) };
    // SAFETY: `system` is a live accessibility element.
    unsafe { AXUIElementSetMessagingTimeout(system.as_CFTypeRef(), AX_TIMEOUT_SECONDS) };
    Some(system)
}

/// The process of the app in front, as the system's own list of running
/// apps has it.
fn front_pid() -> Option<i32> {
    let (asn, only, whole) = front_as_listed();
    if asn.is_empty() {
        return front_window_pid();
    }
    // The list is asked for the number alone, then for everything it has
    // on the app, and if neither holds a number the window in front is
    // asked whose it is.
    super::parse_pid(&only)
        .or_else(|| super::pid_in_info(&only))
        .or_else(|| super::pid_in_info(&whole))
        .or_else(front_window_pid)
}

/// What the system's list of running apps says of the app in front: its
/// name there, the answer to a question for its process alone, and
/// everything the list has on it.
fn front_as_listed() -> (String, String, String) {
    let run = |arguments: &[&str]| {
        Command::new("/usr/bin/lsappinfo")
            .args(arguments)
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
            .unwrap_or_default()
    };
    let asn = run(&["front"]);
    if asn.is_empty() {
        return (asn, String::new(), String::new());
    }
    let only = run(&["info", "-only", "pid", &asn]);
    // Asked for the process alone, the list answers with a form that has
    // it among empty fields. Everything it has is asked for only where
    // that holds no number.
    let found = super::parse_pid(&only).or_else(|| super::pid_in_info(&only)).is_some();
    let whole = if found { String::new() } else { run(&["info", &asn]) };
    (asn, only, whole)
}

/// The windows on the screen from the front, for the look: who owns each,
/// that owner's process, the window's layer and its size.
fn windows_in_front(most: usize) -> Vec<(String, i32, i64, u32, u32)> {
    let Some(list) = copy_window_info(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    ) else {
        return Vec::new();
    };
    let mut windows = Vec::new();
    for item in list.iter() {
        let entry = *item;
        if entry.is_null() || windows.len() >= most {
            continue;
        }
        // SAFETY: the list holds one dictionary per window, and each stays
        // alive for as long as `list` does.
        let entry: CFDictionary = unsafe { CFDictionary::wrap_under_get_rule(entry as CFDictionaryRef) };
        let value = |key: CFStringRef| -> Option<CFType> {
            let found = entry.find(key as *const c_void)?;
            // SAFETY: a value held by a live dictionary is a live object.
            Some(unsafe { CFType::wrap_under_get_rule(*found) })
        };
        let number = |key: CFStringRef| value(key)?.downcast::<CFNumber>()?.to_i64();
        // SAFETY: the keys are constants of the CoreGraphics framework.
        let (owner, bounds, layer, pid) = unsafe {
            (
                value(kCGWindowOwnerName),
                value(kCGWindowBounds),
                number(kCGWindowLayer),
                number(kCGWindowOwnerPID),
            )
        };
        let owner = owner.and_then(|owner| owner.downcast::<CFString>()).map(|owner| owner.to_string());
        let size = bounds
            .and_then(|bounds| bounds.downcast::<CFDictionary>())
            .and_then(|bounds| CGRect::from_dict_representation(&bounds))
            .map(|rect| (rect.size.width.max(0.0) as u32, rect.size.height.max(0.0) as u32));
        if let (Some(owner), Some((w, h))) = (owner, size) {
            let pid = pid.and_then(|pid| i32::try_from(pid).ok()).unwrap_or(0);
            windows.push((owner, pid, layer.unwrap_or(-1), w, h));
        }
    }
    windows
}

/// The process that owns the frontmost ordinary window on the screen.
fn front_window_pid() -> Option<i32> {
    let list = copy_window_info(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    )?;
    for item in list.iter() {
        let entry = *item;
        if entry.is_null() {
            continue;
        }
        // SAFETY: the list holds one dictionary per window, and each stays
        // alive for as long as `list` does.
        let entry: CFDictionary = unsafe { CFDictionary::wrap_under_get_rule(entry as CFDictionaryRef) };
        let number = |key: CFStringRef| -> Option<i64> {
            let found = entry.find(key as *const c_void)?;
            // SAFETY: a value held by a live dictionary is a live object.
            unsafe { CFType::wrap_under_get_rule(*found) }.downcast::<CFNumber>()?.to_i64()
        };
        // SAFETY: the keys are constants of the CoreGraphics framework.
        let (layer, pid) = unsafe { (number(kCGWindowLayer), number(kCGWindowOwnerPID)) };
        // The list is in order from the front; layer 0 holds the windows
        // of apps, above it are the menu bar, the Dock and overlays.
        if layer == Some(0) {
            return pid.and_then(|pid| i32::try_from(pid).ok()).filter(|pid| *pid > 0);
        }
    }
    None
}

/// The accessibility element of the app that runs as `pid`.
fn ax_app_of(pid: i32) -> Option<CFType> {
    // SAFETY: any number may be passed; the result is checked and owned.
    let app = unsafe { AXUIElementCreateApplication(pid) };
    if app.is_null() {
        return None;
    }
    // SAFETY: a non-null result of a Create function, owned by the caller.
    let app = unsafe { CFType::wrap_under_create_rule(app) };
    // SAFETY: `app` is a live accessibility element.
    unsafe { AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), AX_TIMEOUT_SECONDS) };
    Some(app)
}

/// The app in front, as an accessibility element: the one that has the
/// keyboard's focus, or else the one the system lists as in front.
fn ax_front_app() -> Option<CFType> {
    if let Some(app) = ax_system().and_then(|system| ax_attribute(&system, "AXFocusedApplication")) {
        // SAFETY: `app` is a live accessibility element.
        unsafe { AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), AX_TIMEOUT_SECONDS) };
        return Some(app);
    }
    ax_app_of(front_pid()?)
}

/// The process an accessibility element belongs to.
fn ax_pid(element: &CFType) -> Option<i32> {
    let mut pid: i32 = 0;
    // SAFETY: `element` is a live accessibility element and `pid` a valid
    // place for the result.
    let status = unsafe { AXUIElementGetPid(element.as_CFTypeRef(), &mut pid) };
    (status == AX_SUCCESS && pid > 0).then_some(pid)
}

/// Sets a yes-or-no attribute of an app to yes. What macOS answered.
fn ax_set_yes(app: &CFType, name: &'static str) -> i32 {
    let attribute = CFString::from_static_string(name);
    let yes = CFBoolean::true_value();
    // SAFETY: all three are live objects for the length of the call.
    unsafe {
        AXUIElementSetAttributeValue(app.as_CFTypeRef(), attribute.as_concrete_TypeRef(), yes.as_CFTypeRef())
    }
}

/// Sets a yes-or-no attribute of an app to yes. Whether the app took it.
fn ax_switch_on(app: &CFType, name: &'static str) -> bool {
    ax_set_yes(app, name) == AX_SUCCESS
}

/// Has the app in front describe what is in its windows, where it does not
/// by itself. Chrome and the apps built on it say nothing of a page's
/// buttons and links until something asks them to: a click on "Send" then
/// lands on nothing that has a name. Asked once per process; `true` when
/// this call did the asking, after which the app needs a moment.
fn ax_wake(woken: &mut HashSet<i32>) -> bool {
    let Some(app) = ax_front_app() else { return false };
    let Some(pid) = ax_pid(&app) else { return false };
    if !woken.insert(pid) {
        return false;
    }
    // The attribute made for this, which Chrome and Electron apps know.
    if ax_switch_on(&app, "AXManualAccessibility") {
        return true;
    }
    // What a screen reader sets. It changes how such an app moves its
    // windows, so it is kept to the browsers that need it.
    let id = bundle_id_of_process(pid).unwrap_or_default();
    super::is_chromium_browser(&id) && ax_switch_on(&app, "AXEnhancedUserInterface")
}

/// The address of the page in the front window, if the app in front is a
/// browser and says where it is.
fn ax_page_address() -> Option<String> {
    let app = ax_front_app()?;
    let id = bundle_id_of_process(ax_pid(&app)?)?;
    if !super::is_browser_id(&id) {
        return None;
    }
    let window = ax_attribute(&app, "AXFocusedWindow").or_else(|| ax_attribute(&app, "AXMainWindow"))?;
    // Safari and the Chromium browsers name the page's address as the
    // window's document.
    if let Some(address) = ax_text(&window, "AXDocument").and_then(|text| super::usable_address(&text)) {
        return Some(address);
    }
    // Otherwise the page itself is asked: the first web area in the
    // window, searched level by level so that the page is found before a
    // frame inside it.
    let mut level = vec![window];
    let mut seen = 0usize;
    for _ in 0..AX_PAGE_DEPTH {
        let mut next = Vec::new();
        for element in &level {
            seen += 1;
            if seen > AX_PAGE_ELEMENTS {
                return None;
            }
            if ax_text(element, "AXRole").as_deref() == Some("AXWebArea") {
                let address = ax_attribute(element, "AXURL").and_then(|value| {
                    if let Some(url) = value.downcast::<CFURL>() {
                        return Some(url.get_string().to_string());
                    }
                    value.downcast::<CFString>().map(|text| text.to_string())
                });
                return address.and_then(|text| super::usable_address(&text));
            }
            if let Some(children) =
                ax_attribute(element, "AXChildren").and_then(|value| value.downcast::<CFArray>())
            {
                for child in children.iter() {
                    let child: *const c_void = *child;
                    if !child.is_null() {
                        // SAFETY: an element of a live array, which owns
                        // it: taken under the get rule, which retains it
                        // for as long as it is used here.
                        next.push(unsafe { CFType::wrap_under_get_rule(child.cast()) });
                    }
                }
            }
        }
        if next.is_empty() {
            return None;
        }
        level = next;
    }
    None
}

/// A text attribute of an accessibility element, if it has one.
fn ax_text(element: &CFType, name: &'static str) -> Option<String> {
    let text = ax_attribute(element, name)?.downcast::<CFString>()?.to_string();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Whether the keyboard's focus is in a password field, as the
/// accessibility interface describes the focused element. `None` when
/// nothing answers.
fn ax_password_field_focused() -> Option<bool> {
    let focused = ax_focused()?;
    let role = ax_text(&focused, "AXRole")?;
    let subrole = ax_text(&focused, "AXSubrole").unwrap_or_default();
    Some(role == "AXSecureTextField" || subrole == "AXSecureTextField")
}

/// The element that has the keyboard's focus, anywhere on the screen.
fn ax_focused() -> Option<CFType> {
    // The whole screen is asked first. On a real Mac that question has
    // been seen to run out of time and to come back without a value while
    // the app in front answered at once, so the app is asked next.
    ax_system()
        .and_then(|system| ax_attribute(&system, "AXFocusedUIElement"))
        .or_else(|| ax_attribute(&front_pid().and_then(ax_app_of)?, "AXFocusedUIElement"))
}

/// What the keyboard would press: the focused element, and the default
/// button of the window it is in. Read only.
fn ax_key_targets() -> clawdive_core::control::KeyTargets {
    let focused = ax_focused();
    // The default button Return would press is looked for in three
    // places, nearest first. On a real Mac the first alone missed a plain
    // dialog of macOS: there the focus was the dialog's window itself,
    // which names no window of its own, and the dialog belonged to a
    // program that was neither in front nor held the focus by the
    // system's account.
    let default_button = focused
        .as_ref()
        .and_then(ax_window_of)
        .and_then(|window| ax_attribute(&window, "AXDefaultButton"))
        .or_else(|| {
            let app = ax_front_app()?;
            let window =
                ax_attribute(&app, "AXFocusedWindow").or_else(|| ax_attribute(&app, "AXMainWindow"))?;
            ax_attribute(&window, "AXDefaultButton")
        })
        .or_else(ax_dialog_in_front)
        .map(|button| ax_control(&button));
    clawdive_core::control::KeyTargets {
        focused: focused.map(|focused| ax_control(&focused)),
        default_button,
    }
}

/// The window an element is in: the element itself where it is one.
fn ax_window_of(element: &CFType) -> Option<CFType> {
    let role = ax_text(element, "AXRole").unwrap_or_default();
    if super::is_window_role(&role) {
        return Some(element.clone());
    }
    ax_attribute(element, "AXWindow")
}

/// The default button of a dialog that some program shows in front of the
/// apps' own windows: a panel that floats above them, which Return goes to
/// once it has been clicked, whoever owns it.
fn ax_dialog_in_front() -> Option<CFType> {
    for (_, pid, layer, _, _) in windows_in_front(12) {
        // From the front: past the menu bar, the Dock and what the system
        // draws over everything, down to the first ordinary window.
        if layer >= super::SYSTEM_LAYER {
            continue;
        }
        if layer <= 0 {
            return None;
        }
        let Some(app) = ax_app_of(pid) else { continue };
        let window = ax_attribute(&app, "AXFocusedWindow").or_else(|| ax_attribute(&app, "AXMainWindow"));
        if let Some(button) = window.and_then(|window| ax_attribute(&window, "AXDefaultButton")) {
            return Some(button);
        }
    }
    None
}

/// The bundle identifier of the app in the folder `app`, as its Info.plist
/// names it. `None` if the folder is no app, or the app names none.
fn bundle_id_at(app: &std::path::Path) -> Option<String> {
    let bundle = CFBundle::new(CFURL::from_path(app, true)?)?;
    // SAFETY: `bundle` is a live bundle. The result is null or a string
    // that the bundle owns.
    let id = unsafe { CFBundleGetIdentifier(bundle.as_concrete_TypeRef()) };
    if id.is_null() {
        return None;
    }
    // SAFETY: not null, and owned by the bundle, which is alive: taken
    // under the get rule, which retains it for as long as it is used here.
    let id = unsafe { CFString::wrap_under_get_rule(id) }.to_string();
    super::is_bundle_id(&id).then_some(id)
}

/// The bundle identifier of the app a process belongs to: that of the
/// innermost `.app` folder its program sits in. `None` for a program that
/// is in no app, an app that names no identifier, and a process this user
/// may not ask about.
fn bundle_id_of_process(pid: i32) -> Option<String> {
    use std::os::unix::ffi::OsStringExt;
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is as long as the size passed with it, and the
    // call writes no more than that.
    let written =
        unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast::<c_void>(), buffer.len() as u32) };
    let length = usize::try_from(written).ok().filter(|length| (1..=buffer.len()).contains(length))?;
    buffer.truncate(length);
    let program = std::path::PathBuf::from(std::ffi::OsString::from_vec(buffer));
    let app = program
        .ancestors()
        .find(|folder| folder.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("app")))?;
    bundle_id_at(app)
}

/// The windows on the screen, front to back, as the window server lists
/// them. `None` if it gives no list. `ids` keeps the bundle identifier
/// found for each process, empty where there is none, so that each is
/// looked up once.
///
/// Without `vouch`, no window is said to cover what is behind it:
/// `screencapture` shows whatever is on the screen, and nothing here can
/// tell that a window in front of a private one is not see-through. With
/// it, an ordinary window that is not see-through as a whole is said to,
/// as the Mac app says of it: the caller knows that the private windows
/// are not in the picture, so nothing of them can show through.
fn window_list(ids: &mut HashMap<i32, String>, vouch: bool) -> Option<Vec<Window>> {
    let list = copy_window_info(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID,
    )?;
    let mut windows = Vec::new();
    for item in list.iter() {
        let entry = *item;
        if entry.is_null() {
            continue;
        }
        // SAFETY: the list holds one dictionary per window, and each stays
        // alive for as long as `list` does.
        let entry: CFDictionary = unsafe { CFDictionary::wrap_under_get_rule(entry as CFDictionaryRef) };
        let value = |key: CFStringRef| -> Option<CFType> {
            let found = entry.find(key as *const c_void)?;
            // SAFETY: a value held by a live dictionary is a live object.
            Some(unsafe { CFType::wrap_under_get_rule(*found) })
        };
        // SAFETY: the keys are constants of the CoreGraphics framework.
        let (owner, bounds, layer, alpha, pid) = unsafe {
            (
                value(kCGWindowOwnerName),
                value(kCGWindowBounds),
                value(kCGWindowLayer),
                value(kCGWindowAlpha),
                value(kCGWindowOwnerPID),
            )
        };
        let alpha = alpha.and_then(|alpha| alpha.downcast::<CFNumber>()).and_then(|alpha| alpha.to_f64());
        // A window that is fully transparent shows nothing.
        if alpha == Some(0.0) {
            continue;
        }
        let Some(app) = owner.and_then(|owner| owner.downcast::<CFString>()).map(|owner| owner.to_string())
        else {
            continue;
        };
        let Some(rect) = bounds
            .and_then(|bounds| bounds.downcast::<CFDictionary>())
            .and_then(|bounds| CGRect::from_dict_representation(&bounds))
        else {
            continue;
        };
        let layer = layer.and_then(|layer| layer.downcast::<CFNumber>()).and_then(|layer| layer.to_i64());
        // Grown to whole points, so that nothing shows at an edge.
        let (left, top) = (rect.origin.x.floor(), rect.origin.y.floor());
        let (right, bottom) =
            ((rect.origin.x + rect.size.width).ceil(), (rect.origin.y + rect.size.height).ceil());
        if !(left.is_finite() && top.is_finite() && right > left && bottom > top) {
            continue;
        }
        let id = pid
            .and_then(|pid| pid.downcast::<CFNumber>())
            .and_then(|pid| pid.to_i32())
            .map(|pid| {
                ids.entry(pid).or_insert_with(|| bundle_id_of_process(pid).unwrap_or_default()).clone()
            })
            .unwrap_or_default();
        windows.push(Window {
            app,
            id,
            area: Area { x: left as i64, y: top as i64, w: (right - left) as u32, h: (bottom - top) as u32 },
            covers: vouch && layer == Some(0) && alpha.is_some_and(|alpha| alpha >= 1.0),
            ordinary: layer == Some(0),
        });
    }
    Some(windows)
}

/// What an accessibility element says about itself.
fn ax_control(element: &CFType) -> Control {
    let role = ax_text(element, "AXRole").unwrap_or_default();
    let mut label = ax_text(element, "AXTitle").or_else(|| ax_text(element, "AXDescription"));
    // The words of a button on a web page are a text element inside it. The
    // value of anything else, a text field above all, is not read.
    if label.is_none() && role == "AXStaticText" {
        label = ax_text(element, "AXValue");
    }
    Control { role, label: label.unwrap_or_default() }
}

/// The accessibility element at a screen position, or the error macOS
/// gave.
fn ax_hit(at: ScreenPoint) -> std::result::Result<CFType, i32> {
    let of_the_screen = ax_system().ok_or(AX_FAILURE).and_then(|system| ax_hit_in(&system, at));
    if of_the_screen.is_ok() {
        return of_the_screen;
    }
    // As in `ax_focused`: where the whole screen gives no answer, the app
    // in front is asked what it has at that place.
    match front_pid().and_then(ax_app_of) {
        Some(app) => ax_hit_in(&app, at).or(of_the_screen),
        None => of_the_screen,
    }
}

/// What `root`, the whole screen or one app, has at a screen position.
fn ax_hit_in(root: &CFType, at: ScreenPoint) -> std::result::Result<CFType, i32> {
    let mut found: CFTypeRef = std::ptr::null();
    // SAFETY: `root` is live, and `found` a valid place for the result.
    let status = unsafe {
        AXUIElementCopyElementAtPosition(root.as_CFTypeRef(), at.x as f32, at.y as f32, &mut found)
    };
    if status != AX_SUCCESS {
        return Err(status);
    }
    if found.is_null() {
        return Err(AX_NO_VALUE);
    }
    // SAFETY: on success the function hands over an element the caller owns.
    Ok(unsafe { CFType::wrap_under_create_rule(found) })
}

/// An element in a line: its role and what it is called, where it says.
fn ax_line(element: &CFType) -> String {
    let control = ax_control(element);
    let role = if control.role.is_empty() { "(no role)".to_string() } else { control.role };
    let label: String = control.label.chars().take(60).collect();
    if label.is_empty() {
        role
    } else {
        format!("{role} {label:?}")
    }
}

/// See [`super::look`].
pub fn look(wait: Duration, say: &mut dyn FnMut(String)) {
    use super::ax_error;
    say(format!(
        "In {} s this reads the app in front and what is under the pointer. Bring the app forward and \
         rest the pointer on the button now. Nothing is clicked or typed.",
        wait.as_secs()
    ));
    sleep(wait);

    say(format!("accessibility permitted for this program: {}", accessibility_granted()));
    let (asn, only, whole) = front_as_listed();
    say(format!("the system's list names the app in front: {asn:?}"));
    say(format!("  asked for its process alone, it answers: {only:?}"));
    if !whole.is_empty() {
        let line =
            whole.lines().find(|line| line.contains("pid")).unwrap_or("(no line with a process in it)");
        say(format!("  in all it has on the app: {:?}", line.trim()));
    }
    say(format!("  the frontmost window belongs to process {:?}", front_window_pid()));
    let listed = front_pid();
    say(format!("in front, by the system's list: process {listed:?}"));
    let focused = ax_system().ok_or(AX_FAILURE).and_then(|system| ax_copy(&system, "AXFocusedApplication"));
    match &focused {
        Ok(app) => say(format!("in front, by the keyboard's focus: process {:?}", ax_pid(app))),
        Err(code) => say(format!("in front, by the keyboard's focus: {}", ax_error(*code))),
    }
    let Some(app) = focused.ok().or_else(|| listed.and_then(ax_app_of)) else {
        say("No app in front could be reached. Nothing more can be read.".into());
        return;
    };
    // How long the app takes to answer the simplest question, given far
    // more time than a task gives it: slow, or not answering at all?
    // SAFETY: `app` is a live accessibility element.
    unsafe { AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), 5.0) };
    let asked = Instant::now();
    let role = ax_copy(&app, "AXRole");
    say(format!(
        "the app answers what it is in {} ms, given 5 s: {}",
        asked.elapsed().as_millis(),
        match &role {
            Ok(_) => ax_line(&app),
            Err(code) => ax_error(*code),
        }
    ));
    // SAFETY: as above. Back to what a task allows.
    unsafe { AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), AX_TIMEOUT_SECONDS) };
    let pid = ax_pid(&app);
    let id = pid.and_then(bundle_id_of_process).unwrap_or_default();
    say(format!(
        "app: {} (process {pid:?})",
        if id.is_empty() { "(no identifier found)" } else { id.as_str() }
    ));
    say(format!(
        "  a browser asked for its address: {}; a Chromium browser: {}",
        super::is_browser_id(&id),
        super::is_chromium_browser(&id)
    ));

    // What a task does first: ask the app to describe its windows.
    let manual = ax_set_yes(&app, "AXManualAccessibility");
    say(format!("asked to describe its windows (AXManualAccessibility): {}", ax_error(manual)));
    if manual != AX_SUCCESS && super::is_chromium_browser(&id) {
        let enhanced = ax_set_yes(&app, "AXEnhancedUserInterface");
        say(format!("asked the way a screen reader does (AXEnhancedUserInterface): {}", ax_error(enhanced)));
    }
    sleep(Duration::from_millis(800));

    // The page's address.
    let window = ax_copy(&app, "AXFocusedWindow").or_else(|first| {
        say(format!("focused window: {}", ax_error(first)));
        ax_copy(&app, "AXMainWindow")
    });
    match &window {
        Err(code) => say(format!("window: {}", ax_error(*code))),
        Ok(window) => {
            say(format!("window: {}", ax_line(window)));
            match ax_copy(window, "AXDocument") {
                Ok(value) => {
                    let text = value.downcast::<CFString>().map(|text| text.to_string());
                    say(format!("  its document: {text:?}"));
                }
                Err(code) => say(format!("  its document: {}", ax_error(code))),
            }
            match ax_copy(window, "AXChildren") {
                Ok(value) => {
                    let roles: Vec<String> = value
                        .downcast::<CFArray>()
                        .map(|children| {
                            children
                                .iter()
                                .filter(|child| !child.is_null())
                                .take(12)
                                // SAFETY: an element of a live array, taken
                                // under the get rule as in the search below.
                                .map(|child| {
                                    ax_line(&unsafe { CFType::wrap_under_get_rule((*child).cast()) })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    say(format!("  directly inside it: {}", roles.join(", ")));
                }
                Err(code) => say(format!("  what is inside it: {}", ax_error(code))),
            }
        }
    }
    let started = Instant::now();
    let address = ax_page_address();
    say(format!("page address, as a task would get it: {address:?} ({} ms)", started.elapsed().as_millis()));

    // What is under the pointer, asked three times: an app that answers
    // in its own time may say more the second time.
    let pointer = MacDesktop::source()
        .ok()
        .and_then(|source| CGEvent::new(source).ok())
        .map(|event| event.location())
        .map(|at| (at.x.round().max(0.0) as u32, at.y.round().max(0.0) as u32));
    let Some((x, y)) = pointer else {
        say("The pointer's position could not be read.".into());
        return;
    };
    let at = ScreenPoint { x, y };
    say(format!("pointer at ({x}, {y})"));
    let line = |found: std::result::Result<CFType, i32>| match found {
        Ok(element) => ax_line(&element),
        Err(code) => ax_error(code),
    };
    say(format!(
        "  asked of the whole screen: {}",
        line(ax_system().ok_or(AX_FAILURE).and_then(|system| ax_hit_in(&system, at)))
    ));
    say(format!("  asked of the app: {}", line(ax_hit_in(&app, at))));
    for attempt in 1..=3 {
        let started = Instant::now();
        match ax_hit(at) {
            Err(code) => {
                say(format!("  look {attempt}: {} ({} ms)", ax_error(code), started.elapsed().as_millis()))
            }
            Ok(element) => {
                let mut chain = vec![ax_line(&element)];
                let mut above = element;
                for _ in 0..7 {
                    let Some(parent) = ax_attribute(&above, "AXParent") else { break };
                    chain.push(ax_line(&parent));
                    above = parent;
                }
                say(format!(
                    "  look {attempt} ({} ms): {}",
                    started.elapsed().as_millis(),
                    chain.join("  <  ")
                ));
            }
        }
        sleep(Duration::from_millis(250));
    }
    match ax_control_at(at) {
        Some(control) => say(format!(
            "a click here would be taken as: {} (a word that asks: {:?})",
            control.describe(),
            control.consequential_word(&[])
        )),
        None => say("a click here would be taken as: nothing that has a name".into()),
    }

    // What Return would press: the element that has the keyboard's focus,
    // and the default button of the window it is in.
    say("the keyboard's focus:".into());
    say(format!(
        "  asked of the whole screen: {}",
        line(ax_system().ok_or(AX_FAILURE).and_then(|system| ax_copy(&system, "AXFocusedUIElement")))
    ));
    say(format!("  asked of the app: {}", line(ax_copy(&app, "AXFocusedUIElement"))));
    match ax_focused() {
        None => say("  nothing has it, as far as a task could tell".into()),
        Some(focused) => {
            let window = ax_copy(&focused, "AXWindow");
            say(format!(
                "  its window: {}",
                match &window {
                    Ok(window) => ax_line(window),
                    Err(code) => ax_error(*code),
                }
            ));
            if let Ok(window) = window {
                say(format!("  that window's default button: {}", line(ax_copy(&window, "AXDefaultButton"))));
            }
        }
    }
    // The app's own windows too: a dialog can be in front without the
    // focus being read inside it.
    for name in ["AXFocusedWindow", "AXMainWindow"] {
        match ax_copy(&app, name) {
            Ok(window) => say(format!(
                "  the app's {name}: {}, default button: {}",
                ax_line(&window),
                line(ax_copy(&window, "AXDefaultButton"))
            )),
            Err(code) => say(format!("  the app's {name}: {}", ax_error(code))),
        }
    }
    // The windows on the screen from the front, and for the owners of the
    // first few what each says is its default button: a dialog can belong
    // to a program that is neither the app in front nor the one with the
    // focus.
    say("windows on the screen, from the front:".into());
    let windows = windows_in_front(8);
    for (owner, owner_pid, layer, w, h) in &windows {
        say(format!("  {owner} (process {owner_pid}), layer {layer}, {w}x{h}"));
    }
    let mut asked = vec![pid.unwrap_or(0)];
    for (owner, owner_pid, _, _, _) in windows.iter().take(5) {
        if *owner_pid <= 0 || asked.contains(owner_pid) {
            continue;
        }
        asked.push(*owner_pid);
        let Some(other) = ax_app_of(*owner_pid) else { continue };
        let focused_window = ax_copy(&other, "AXFocusedWindow");
        say(format!(
            "  {owner}: its focused window: {}; that window's default button: {}; its focus: {}",
            match &focused_window {
                Ok(window) => ax_line(window),
                Err(code) => ax_error(*code),
            },
            match &focused_window {
                Ok(window) => line(ax_copy(window, "AXDefaultButton")),
                Err(_) => "-".to_string(),
            },
            line(ax_copy(&other, "AXFocusedUIElement"))
        ));
    }
    let targets = ax_key_targets();
    let pressed: Vec<String> = targets
        .pressed_by(clawdive_core::control::Presses::Return)
        .into_iter()
        .map(|control| {
            format!("{} (a word that asks: {:?})", control.describe(), control.consequential_word(&[]))
        })
        .collect();
    say(format!(
        "Return here would be taken as pressing: {}",
        if pressed.is_empty() { "nothing that has a name".to_string() } else { pressed.join("; ") }
    ));
}

/// The button, link or other control at a screen position, as the
/// accessibility interface describes it. `None` when nothing answers:
/// without the Accessibility permission, or for an app that draws its own
/// controls.
fn ax_control_at(at: ScreenPoint) -> Option<Control> {
    let mut element = ax_hit(at).ok()?;

    // The element under the pointer, or the nearest thing above it that can
    // be pressed. A button without a label of its own takes the first text
    // found below it.
    let under_pointer = ax_control(&element);
    let mut text = under_pointer.label.clone();
    let mut control = under_pointer.clone();
    for _ in 0..AX_LEVELS {
        if !control.role.is_empty() && control.is_pressable() {
            let label = if control.label.is_empty() { text } else { control.label };
            return Some(Control { role: control.role, label });
        }
        let Some(parent) = ax_attribute(&element, "AXParent") else { break };
        element = parent;
        control = ax_control(&element);
        if text.is_empty() {
            text.clone_from(&control.label);
        }
    }
    Some(under_pointer)
}

// UCKeyTranslate and LMGetKbdType live in CoreServices; Carbon has the rest.
#[link(name = "CoreServices", kind = "framework")]
extern "C" {}

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: CFStringRef;
    fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut c_void;
    fn TISGetInputSourceProperty(source: *mut c_void, key: CFStringRef) -> *const c_void;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(
        key_layout: *const c_void,
        virtual_key_code: u16,
        key_action: u16,
        modifier_key_state: u32,
        keyboard_type: u32,
        key_translate_options: u32,
        dead_key_state: *mut u32,
        max_string_length: usize,
        actual_string_length: *mut usize,
        unicode_string: *mut u16,
    ) -> i32;
}

/// `kUCKeyActionDisplay`: translate as if for display, without side effects.
const KEY_ACTION_DISPLAY: u16 = 3;
/// `kUCKeyTranslateNoDeadKeysMask`.
const NO_DEAD_KEYS: u32 = 1;
/// Shift in the modifier format `UCKeyTranslate` expects (`shiftKey >> 8`).
const UC_SHIFT: u32 = 2;

/// Whether this process may post input events.
pub fn accessibility_granted() -> bool {
    // SAFETY: AXIsProcessTrusted takes no arguments and only reads state.
    unsafe { AXIsProcessTrusted() != 0 }
}

/// Asks macOS to show its Accessibility prompt, which leads the user to
/// the setting and puts this program on the list there. Returns whether
/// the permission is already granted.
pub fn request_accessibility() -> bool {
    // SAFETY: the key is a constant of the framework, and the dictionary
    // lives until the call returns.
    unsafe {
        let key = CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt);
        let options =
            CFDictionary::from_CFType_pairs(&[(key, core_foundation::boolean::CFBoolean::true_value())]);
        AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef()) != 0
    }
}

/// Whether this process may capture the screen.
pub fn screen_recording_granted() -> bool {
    ScreenCaptureAccess.preflight()
}

/// Asks macOS to show its Screen Recording prompt, if it has not already.
pub fn request_screen_recording() -> bool {
    ScreenCaptureAccess.request()
}

/// Maps characters to key codes for the keyboard layout in use, so that a
/// shortcut such as ⌘Z hits the right key on QWERTZ and AZERTY keyboards.
///
/// Returns an empty map when the layout cannot be read; callers then fall
/// back to US ANSI positions.
fn layout_map() -> HashMap<char, (u16, bool)> {
    let mut map = HashMap::new();
    // SAFETY: the TIS functions are called on the main thread (clawdive is
    // single-threaded). The input source is released below. The layout data
    // pointer is owned by the input source and used only before that release.
    unsafe {
        let source = TISCopyCurrentKeyboardLayoutInputSource();
        if source.is_null() {
            return map;
        }
        let data_ref = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) as CFDataRef;
        if !data_ref.is_null() {
            let data = CFData::wrap_under_get_rule(data_ref);
            let layout = data.bytes().as_ptr() as *const c_void;
            let keyboard_type = u32::from(LMGetKbdType());
            for shift in [false, true] {
                for code in 0u16..128 {
                    let mut dead_keys: u32 = 0;
                    let mut length: usize = 0;
                    let mut buffer = [0u16; 4];
                    let status = UCKeyTranslate(
                        layout,
                        code,
                        KEY_ACTION_DISPLAY,
                        if shift { UC_SHIFT } else { 0 },
                        keyboard_type,
                        NO_DEAD_KEYS,
                        &mut dead_keys,
                        buffer.len(),
                        &mut length,
                        buffer.as_mut_ptr(),
                    );
                    if status != 0 || length != 1 {
                        continue;
                    }
                    let Some(character) = char::from_u32(u32::from(buffer[0])) else { continue };
                    if character.is_control() || character == ' ' {
                        continue;
                    }
                    // First hit wins: unshifted before shifted, main block
                    // before the numeric keypad.
                    map.entry(character).or_insert((code, shift));
                }
            }
        }
        CFRelease(source as *const c_void);
    }
    map
}

/// The browser macOS opens web links in, by bundle identifier. Read from
/// the user's own settings; nothing is asked of any app.
pub fn default_browser() -> Option<String> {
    let output = Command::new("/usr/bin/defaults")
        .args(["read", "com.apple.LaunchServices/com.apple.launchservices.secure", "LSHandlers"])
        .output()
        .ok()?;
    // No such setting at all: nothing was ever changed, and links open in
    // Safari.
    let handlers = if output.status.success() { String::from_utf8_lossy(&output.stdout) } else { "".into() };
    Some(super::default_browser_in(&handlers))
}

/// The Mac this process runs on.
pub struct MacDesktop {
    layout: HashMap<char, (u16, bool)>,
    typing: Typing,
    /// The bundle identifier of each process that owned a window, empty
    /// where it has none.
    app_ids: HashMap<i32, String>,
    /// The processes that were asked to describe their windows.
    woken: HashSet<i32>,
    /// The screen, held for the task this desktop was opened for.
    _lock: Option<super::lock::DesktopLock>,
    /// The frame around the screen while a task has it.
    frame: super::frame::ScreenFrame,
    /// Screenshots without the windows of private apps, where the app's
    /// program is beside this engine to take them.
    shots: super::shots::AppShots,
    /// The apps whose windows are to be left out of screenshots.
    keep_out: Vec<String>,
    /// The apps whose windows were left out of the last screenshot. `None`
    /// if it was `screencapture`'s, which leaves nothing out.
    left_out: Option<Vec<String>>,
}

/// The locale for `pbcopy` and `pbpaste`. Without a UTF-8 locale they treat
/// text as Mac Roman and mangle everything outside ASCII.
const PASTEBOARD_LOCALE: &str = "en_US.UTF-8";
/// Longest wait for an opened app to come to the front before it is asked
/// again.
const APP_FRONT_TIMEOUT: Duration = Duration::from_secs(4);
/// Longest wait after asking again. An app that was not running has to
/// start first, which takes a browser with many tabs several seconds.
const APP_LAUNCH_TIMEOUT: Duration = Duration::from_secs(10);
/// How long to leave the text on the clipboard after ⌘V before putting the
/// old contents back. The app reads the clipboard when it handles the key,
/// which can lag behind the key event.
const PASTE_GRACE: Duration = Duration::from_millis(400);

/// The clipboard's contents as plain text, if it could be read.
pub fn clipboard_text() -> Option<Vec<u8>> {
    let output = Command::new("/usr/bin/pbpaste").env("LC_ALL", PASTEBOARD_LOCALE).output().ok()?;
    output.status.success().then_some(output.stdout)
}

/// Replaces the clipboard with `bytes` as plain text.
fn set_clipboard(bytes: &[u8]) -> Result<()> {
    let mut child = Command::new("/usr/bin/pbcopy")
        .env("LC_ALL", PASTEBOARD_LOCALE)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("running `pbcopy`")?;
    // Dropping the handle at the end of this statement closes the pipe,
    // which is what tells pbcopy the text is complete.
    child
        .stdin
        .take()
        .context("opening a pipe to `pbcopy`")?
        .write_all(bytes)
        .context("writing to `pbcopy`")?;
    if !child.wait().context("waiting for `pbcopy`")?.success() {
        bail!("`pbcopy` failed");
    }
    Ok(())
}

impl MacDesktop {
    /// Reads the keyboard layout. Does not check permissions; see
    /// [`accessibility_granted`] and [`screen_recording_granted`].
    pub fn new(typing: Typing) -> Result<MacDesktop> {
        Ok(MacDesktop {
            layout: layout_map(),
            typing,
            app_ids: HashMap::new(),
            woken: HashSet::new(),
            _lock: None,
            frame: super::frame::ScreenFrame::off(),
            shots: super::shots::AppShots::for_this_engine(),
            keep_out: Vec::new(),
            left_out: None,
        })
    }

    /// Shows `frame` around the screen from the first time this desktop is
    /// looked at or acted on until it is dropped.
    pub fn framed(mut self, frame: super::frame::ScreenFrame) -> MacDesktop {
        self.frame = frame;
        self
    }

    /// Keeps `lock` for as long as this desktop lives.
    pub fn holding(mut self, lock: Option<super::lock::DesktopLock>) -> MacDesktop {
        self._lock = lock;
        self
    }

    /// Enters text by putting it on the clipboard and pressing ⌘V, then
    /// restores the clipboard's previous plain text.
    ///
    /// Pasted text arrives exactly as written: apps do not autocorrect or
    /// autocapitalise it, and it does not depend on the keyboard layout.
    /// Anything on the clipboard that is not plain text (an image, a copied
    /// file) cannot be put back and is lost.
    fn paste_text(&self, text: &str) -> Result<()> {
        let saved = clipboard_text();
        if set_clipboard(text.as_bytes()).is_err() {
            // Nothing has been entered yet, so typing it instead is safe.
            return Self::type_text(text);
        }
        sleep(Duration::from_millis(60));
        let paste =
            KeyCombo { modifiers: Modifiers { cmd: true, ..Modifiers::default() }, key: Key::Char('v') };
        let result = self.press(&paste);
        sleep(PASTE_GRACE);
        if let Some(saved) = saved {
            let _ = set_clipboard(&saved);
        }
        result
    }

    fn source() -> Result<CGEventSource> {
        CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .map_err(|()| anyhow!("could not create an event source"))
    }

    fn mouse(kind: CGEventType, at: CGPoint, button: CGMouseButton, click_state: Option<i64>) -> Result<()> {
        let event = CGEvent::new_mouse_event(Self::source()?, kind, at, button)
            .map_err(|()| anyhow!("could not create a mouse event"))?;
        if let Some(state) = click_state {
            event.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, state);
        }
        event.set_flags(CGEventFlags::CGEventFlagNull);
        event.post(CGEventTapLocation::HID);
        Ok(())
    }

    fn move_to(at: CGPoint) -> Result<()> {
        Self::mouse(CGEventType::MouseMoved, at, CGMouseButton::Left, None)?;
        sleep(Duration::from_millis(40));
        Ok(())
    }

    fn click(at: CGPoint, button: Button, count: u8) -> Result<()> {
        let (down, up, cg_button) = match button {
            Button::Left => (CGEventType::LeftMouseDown, CGEventType::LeftMouseUp, CGMouseButton::Left),
            Button::Right => (CGEventType::RightMouseDown, CGEventType::RightMouseUp, CGMouseButton::Right),
            Button::Middle => (CGEventType::OtherMouseDown, CGEventType::OtherMouseUp, CGMouseButton::Center),
        };
        Self::move_to(at)?;
        for click in 1..=i64::from(count.clamp(1, 3)) {
            Self::mouse(down, at, cg_button, Some(click))?;
            sleep(Duration::from_millis(15));
            Self::mouse(up, at, cg_button, Some(click))?;
            sleep(Duration::from_millis(70));
        }
        Ok(())
    }

    fn drag(from: CGPoint, to: CGPoint) -> Result<()> {
        const STEPS: u32 = 16;
        Self::move_to(from)?;
        Self::mouse(CGEventType::LeftMouseDown, from, CGMouseButton::Left, Some(1))?;
        sleep(Duration::from_millis(90));
        for step in 1..=STEPS {
            let t = f64::from(step) / f64::from(STEPS);
            let at = CGPoint::new(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
            Self::mouse(CGEventType::LeftMouseDragged, at, CGMouseButton::Left, Some(1))?;
            sleep(Duration::from_millis(12));
        }
        sleep(Duration::from_millis(70));
        Self::mouse(CGEventType::LeftMouseUp, to, CGMouseButton::Left, Some(1))
    }

    fn scroll(at: CGPoint, dx: i32, dy: i32) -> Result<()> {
        Self::move_to(at)?;
        // Quartz: positive wheel1 scrolls up, positive wheel2 scrolls left.
        // Actions: positive dy scrolls down, positive dx scrolls right.
        let event = CGEvent::new_scroll_event(Self::source()?, ScrollEventUnit::LINE, 2, -dy, -dx, 0)
            .map_err(|()| anyhow!("could not create a scroll event"))?;
        event.post(CGEventTapLocation::HID);
        Ok(())
    }

    fn key_event(code: u16, flags: CGEventFlags, down: bool, text: Option<&str>) -> Result<()> {
        let event = CGEvent::new_keyboard_event(Self::source()?, code, down)
            .map_err(|()| anyhow!("could not create a keyboard event"))?;
        if let Some(text) = text {
            event.set_string(text);
        }
        event.set_flags(flags);
        event.post(CGEventTapLocation::HID);
        Ok(())
    }

    fn tap(code: u16, flags: CGEventFlags) -> Result<()> {
        Self::key_event(code, flags, true, None)?;
        sleep(Duration::from_millis(12));
        Self::key_event(code, flags, false, None)?;
        sleep(Duration::from_millis(12));
        Ok(())
    }

    /// Types text by attaching each character to a key event, which does not
    /// depend on the keyboard layout. Line breaks and tabs go as real keys.
    fn type_text(text: &str) -> Result<()> {
        let none = CGEventFlags::CGEventFlagNull;
        let mut buffer = [0u8; 4];
        let mut previous_was_cr = false;
        for character in text.chars() {
            match character {
                '\n' if previous_was_cr => {}
                '\n' | '\r' => Self::tap(keymap::named(clawdive_core::keys::NamedKey::Return), none)?,
                '\t' => Self::tap(keymap::named(clawdive_core::keys::NamedKey::Tab), none)?,
                other if other.is_control() => {}
                other => {
                    let text = other.encode_utf8(&mut buffer);
                    Self::key_event(0, none, true, Some(text))?;
                    Self::key_event(0, none, false, Some(text))?;
                    sleep(Duration::from_millis(4));
                }
            }
            previous_was_cr = character == '\r';
        }
        Ok(())
    }

    fn flags(modifiers: Modifiers) -> CGEventFlags {
        let mut flags = CGEventFlags::CGEventFlagNull;
        if modifiers.cmd {
            flags |= CGEventFlags::CGEventFlagCommand;
        }
        if modifiers.shift {
            flags |= CGEventFlags::CGEventFlagShift;
        }
        if modifiers.alt {
            flags |= CGEventFlags::CGEventFlagAlternate;
        }
        if modifiers.ctrl {
            flags |= CGEventFlags::CGEventFlagControl;
        }
        if modifiers.function {
            flags |= CGEventFlags::CGEventFlagSecondaryFn;
        }
        flags
    }

    fn press(&self, combo: &KeyCombo) -> Result<()> {
        let mut flags = Self::flags(combo.modifiers);
        match combo.key {
            Key::Named(named) => {
                if keymap::is_function_area(named) {
                    flags |= CGEventFlags::CGEventFlagSecondaryFn;
                }
                if keymap::is_arrow(named) {
                    flags |= CGEventFlags::CGEventFlagNumericPad;
                }
                Self::tap(keymap::named(named), flags)
            }
            Key::Char(character) => {
                let found = self.layout.get(&character).copied().or_else(|| keymap::us_ansi(character));
                match found {
                    Some((code, needs_shift)) => {
                        if needs_shift {
                            flags |= CGEventFlags::CGEventFlagShift;
                        }
                        Self::tap(code, flags)
                    }
                    None if combo.modifiers.is_empty() => {
                        let mut buffer = [0u8; 4];
                        Self::type_text(character.encode_utf8(&mut buffer))
                    }
                    None => bail!(
                        "the key {character:?} is not on the current keyboard layout, so it cannot \
                         be combined with modifiers"
                    ),
                }
            }
        }
    }

    /// The bundle identifier of an installed app, looked up by name. Does
    /// not launch the app.
    fn bundle_id_of(app: &str) -> Option<String> {
        let output = Command::new("/usr/bin/osascript")
            .args(["-e", "on run argv", "-e", "id of application (item 1 of argv)", "-e", "end run", "--"])
            .arg(app)
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let id = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (output.status.success() && super::is_bundle_id(&id)).then_some(id)
    }

    /// Whether the app with this identifier comes to the front within
    /// `wait`.
    fn in_front_within(&mut self, id: &str, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        loop {
            if self.frontmost().as_deref() == Some(id) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            sleep(Duration::from_millis(80));
        }
    }

    /// Opens an app and waits until it is in front, so that keystrokes sent
    /// straight afterwards reach it. `open` returns as soon as the launch is
    /// under way, which is too early. An app that does not come to the front
    /// is an error: the next keys would go to whatever is there instead.
    fn open_app(&mut self, app: &str) -> Result<()> {
        // `--` is not accepted by `open`; the action parser has already
        // rejected names that start with a dash.
        let target = Self::bundle_id_of(app);
        let output = Command::new("/usr/bin/open").arg("-a").arg(app).output().context("running `open`")?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr);
            bail!("could not open {app:?}: {}", message.trim());
        }
        match target {
            Some(target) => {
                if !self.in_front_within(&target, APP_FRONT_TIMEOUT) {
                    // A launch can take longer than that, and macOS does
                    // not always hand the focus to an app that something
                    // in the background opened. Ask once more, by
                    // identifier, and allow the time a launch takes.
                    self.activate(&target);
                    if !self.in_front_within(&target, APP_LAUNCH_TIMEOUT) {
                        let front = self.frontmost();
                        bail!(
                            "{}",
                            super::not_in_front(
                                app,
                                front.as_deref(),
                                APP_FRONT_TIMEOUT + APP_LAUNCH_TIMEOUT
                            )
                        );
                    }
                }
            }
            // The app's identifier could not be looked up: allow a moment.
            None => sleep(Duration::from_millis(600)),
        }
        Ok(())
    }
}

fn point(at: ScreenPoint) -> CGPoint {
    CGPoint::new(f64::from(at.x), f64::from(at.y))
}

impl Desktop for MacDesktop {
    fn capture(&mut self) -> Result<RawCapture> {
        self.frame.working();
        // The app in front is asked to describe its windows as soon as it
        // is seen, so that it has done so by the time something is clicked.
        ax_wake(&mut self.woken);
        // With apps to keep private, the app's program takes the picture
        // without their windows, if it is beside this engine. If it cannot,
        // `screencapture` does as before, and `left_out` says so to
        // `windows`, which then vouches for no window.
        self.left_out = None;
        if !self.keep_out.is_empty() {
            if let Some((bytes, screen)) = self.shots.take(&self.keep_out) {
                self.left_out = Some(self.keep_out.clone());
                return Ok(RawCapture { bytes, screen });
            }
        }
        let bounds = CGDisplay::main().bounds();
        let screen = Size { w: bounds.size.width.round() as u32, h: bounds.size.height.round() as u32 };
        let directory = tempfile::tempdir().context("creating a temporary directory")?;
        let path = directory.path().join("screen.png");
        // -x: no sound. -m: main display only. -C: include the pointer.
        let status = Command::new("/usr/sbin/screencapture")
            .args(["-x", "-m", "-C", "-t", "png"])
            .arg(&path)
            .status()
            .context("running `screencapture`")?;
        let bytes = std::fs::read(&path).unwrap_or_default();
        if !status.success() || bytes.is_empty() {
            bail!(
                "could not capture the screen. Grant Screen Recording to the app that runs clawdive \
                 in System Settings > Privacy & Security > Screen Recording, then restart that app"
            );
        }
        Ok(RawCapture { bytes, screen })
    }

    fn perform(&mut self, approved: &Approved, frame: &Frame) -> Result<()> {
        self.frame.working();
        match approved.action() {
            Action::Click { at, button, count } => Self::click(point(frame.to_screen(*at)), *button, *count),
            Action::Move { at } => Self::move_to(point(frame.to_screen(*at))),
            Action::Drag { from, to } => {
                Self::drag(point(frame.to_screen(*from)), point(frame.to_screen(*to)))
            }
            Action::Scroll { at, dx, dy } => Self::scroll(point(frame.to_screen(*at)), *dx, *dy),
            Action::Type { text } => match self.typing {
                // Pasted text that ends in a line break: the text, then
                // Return. See `before_final_break`.
                Typing::Paste => match clawdive_core::action::before_final_break(text) {
                    Some(before) => {
                        if !before.is_empty() {
                            self.paste_text(before)?;
                        }
                        self.press(&KeyCombo {
                            modifiers: Modifiers::default(),
                            key: Key::Named(clawdive_core::keys::NamedKey::Return),
                        })
                    }
                    None => self.paste_text(text),
                },
                Typing::Keys => Self::type_text(text),
            },
            Action::Key { keys } => {
                let combo = KeyCombo::parse(keys).map_err(|error| anyhow!("{error}"))?;
                self.press(&combo)
            }
            Action::OpenApp { app } => self.open_app(app),
            // These never reach the desktop; the agent handles them.
            Action::Wait { .. }
            | Action::Ask { .. }
            | Action::Done { .. }
            | Action::Save { .. }
            | Action::UseScreen { .. }
            | Action::Send { .. } => Ok(()),
            // Commands are run by the command runner, never from here.
            Action::Run { .. } => Err(anyhow!("a command is not an action on the desktop")),
            // What a fill types is not in the action; see `fill`.
            Action::Fill { .. } => Err(anyhow!("a stored credential is filled in through `fill`")),
        }
    }

    fn fill(&mut self, approved: &Approved, text: &crate::credentials::Secret) -> Result<()> {
        self.frame.working();
        if !matches!(approved.action(), Action::Fill { .. }) {
            return Err(anyhow!("not a fill"));
        }
        // Key by key, whatever the setting for typing: the clipboard is
        // read by other programs.
        Self::type_text(text.expose())
    }

    fn control_at(&mut self, at: ScreenPoint) -> Option<Control> {
        if !ax_wake(&mut self.woken) {
            return ax_control_at(at);
        }
        // The app was asked to describe its windows just now, and does so
        // in its own time: look until something that can be pressed
        // answers, a few times.
        let mut found = None;
        for _ in 0..AX_WAKE_TRIES {
            sleep(AX_WAKE_PAUSE);
            found = ax_control_at(at);
            if found.as_ref().is_some_and(Control::is_pressable) {
                break;
            }
        }
        found
    }

    fn page_address(&mut self) -> Option<String> {
        ax_page_address()
    }

    fn in_use(&mut self) {
        self.frame.working();
    }

    fn default_browser(&mut self) -> Option<String> {
        default_browser()
    }

    fn clipboard_text(&mut self) -> Option<Vec<u8>> {
        clipboard_text()
    }

    fn windows(&mut self) -> Option<Vec<Window>> {
        // A window in front is said to hide what is behind it only when
        // the last screenshot left out the windows of exactly the apps
        // that are private now. Then a private window is not in the
        // picture at all, and a see-through window in front shows nothing
        // of it.
        let vouch = super::shots::vouches(self.left_out.as_deref(), &self.keep_out);
        window_list(&mut self.app_ids, vouch)
    }

    fn keep_out(&mut self, apps: &[String]) {
        self.keep_out = apps.to_vec();
    }

    fn private_left_out(&mut self) -> bool {
        self.left_out.is_some()
    }

    fn app_id(&mut self, app: &str) -> Option<String> {
        Self::bundle_id_of(app)
    }

    fn password_field_focused(&mut self) -> Option<bool> {
        ax_password_field_focused()
    }

    fn key_targets(&mut self) -> clawdive_core::control::KeyTargets {
        if ax_wake(&mut self.woken) {
            sleep(AX_WAKE_PAUSE);
        }
        ax_key_targets()
    }

    fn pointer(&mut self) -> Option<(i64, i64)> {
        let event = CGEvent::new(Self::source().ok()?).ok()?;
        let location = event.location();
        Some((location.x.round() as i64, location.y.round() as i64))
    }

    fn frontmost(&mut self) -> Option<String> {
        let front = Command::new("/usr/bin/lsappinfo").arg("front").output().ok()?;
        let asn = String::from_utf8_lossy(&front.stdout).trim().to_string();
        if asn.is_empty() {
            return None;
        }
        let info =
            Command::new("/usr/bin/lsappinfo").args(["info", "-only", "bundleid", &asn]).output().ok()?;
        super::parse_bundle_id(&String::from_utf8_lossy(&info.stdout))
    }

    fn activate(&mut self, id: &str) {
        if !super::is_bundle_id(id) {
            return;
        }
        // Best effort: a failure here must not clutter the run's output.
        let _ = Command::new("/usr/bin/open")
            .arg("-b")
            .arg(id)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        sleep(Duration::from_millis(350));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // These two run the calls into macOS for real. They cannot check the
    // answers, which depend on what is on the screen, only that an answer
    // comes back.

    #[test]
    fn the_window_server_gives_a_list_of_windows() {
        let windows = window_list(&mut HashMap::new(), false);
        assert!(windows.is_some(), "no window list");
        for window in windows.unwrap() {
            assert!(window.area.w > 0 && window.area.h > 0, "{window:?}");
            assert!(window.id.is_empty() || crate::desktop::is_bundle_id(&window.id), "{window:?}");
        }
    }

    #[test]
    fn the_look_at_the_app_in_front_ends_and_says_something() {
        // Whatever is in front, and with or without the permission: it
        // has to come back, and say at least where it started and whether
        // it may look.
        let mut lines = Vec::new();
        look(Duration::ZERO, &mut |line| lines.push(line));
        assert!(lines.len() >= 3, "{lines:?}");
        assert!(lines[1].starts_with("accessibility permitted for this program: "), "{lines:?}");
        // The page's address, read as a task does, comes back too.
        let _ = ax_page_address();
        let _ = ax_wake(&mut HashSet::new());
    }

    #[test]
    fn an_app_is_asked_for_its_identifier() {
        // An app that every Mac has, wherever the system keeps it.
        let calculator = ["/System/Applications/Calculator.app", "/Applications/Calculator.app"]
            .iter()
            .map(std::path::Path::new)
            .find(|app| app.exists());
        if let Some(calculator) = calculator {
            assert_eq!(bundle_id_at(calculator).as_deref(), Some("com.apple.calculator"));
        }
        assert_eq!(bundle_id_at(std::path::Path::new("/no/such/Thing.app")), None);
        // The test's own program is in no app.
        let own = i32::try_from(std::process::id()).unwrap();
        assert_eq!(bundle_id_of_process(own), None);
    }

    #[test]
    fn asking_for_the_focused_field_comes_back_with_or_without_permission() {
        // Without the Accessibility permission the answer is `None`.
        let _ = ax_password_field_focused();
    }

    #[test]
    fn asking_what_is_under_the_pointer_comes_back_with_or_without_permission() {
        // Without the Accessibility permission the answer is `None`.
        let control = ax_control_at(ScreenPoint { x: 20, y: 20 });
        assert!(control.is_none_or(|control| control.label.chars().count() < 10_000));
    }
}
