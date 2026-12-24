import AppKit
import ApplicationServices

/// Has the app in front describe what is in its windows, where it does not
/// by itself.
///
/// Chrome and the apps built on it say nothing of a page's buttons and
/// links until something asks them to. A click on "Send" then lands on
/// nothing that has a name, and the engine cannot ask because of the
/// button's label. Each process is asked once.
public enum AccessibilityWake {
    private static let state = NSLock()
    private static var woken = Set<pid_t>()

    /// How long an app gets to describe its windows after it was asked to.
    public static let pause: TimeInterval = 0.25
    /// How often a click's target is looked up again in that time.
    public static let tries = 3

    /// Browsers built on Chromium, by bundle identifier in lower case, and
    /// their channels such as `com.google.chrome.canary`.
    static let chromiumFamilies = [
        "com.google.chrome", "org.chromium.chromium", "com.microsoft.edgemac", "com.brave.browser",
    ]
    static let chromiumOthers: Set<String> = [
        "com.operasoftware.opera", "com.vivaldi.vivaldi", "company.thebrowser.browser",
    ]

    /// Whether the app with this bundle identifier is a Chromium browser.
    static func isChromiumBrowser(_ bundleID: String?) -> Bool {
        guard let id = bundleID?.lowercased() else { return false }
        if chromiumOthers.contains(id) { return true }
        return chromiumFamilies.contains { id == $0 || id.hasPrefix($0 + ".") }
    }

    /// Asks the app in front, if it has not been asked. `true` when this
    /// call did the asking: the app then needs a moment.
    @discardableResult
    public static func frontApp() -> Bool {
        guard let app = NSWorkspace.shared.frontmostApplication else { return false }
        let pid = app.processIdentifier
        guard pid != ProcessInfo.processInfo.processIdentifier else { return false }
        state.lock()
        let new = woken.insert(pid).inserted
        state.unlock()
        guard new else { return false }

        let element = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(element, 0.5)
        // The attribute made for this, which Chrome and Electron apps know.
        if AXUIElementSetAttributeValue(element, "AXManualAccessibility" as CFString, kCFBooleanTrue) == .success {
            return true
        }
        // What a screen reader sets. It changes how such an app moves its
        // windows, so it is kept to the browsers that need it.
        guard isChromiumBrowser(app.bundleIdentifier) else { return false }
        return AXUIElementSetAttributeValue(element, "AXEnhancedUserInterface" as CFString, kCFBooleanTrue)
            == .success
    }
}
