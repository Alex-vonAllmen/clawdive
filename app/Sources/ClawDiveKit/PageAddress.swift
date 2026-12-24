import AppKit
import ApplicationServices

/// Reads the address of the web page a browser shows in its front window,
/// so that the engine can keep the agent off sites the user has blocked,
/// whichever way the browser got there: a link, a redirect, a bookmark.
///
/// It only reads, through the accessibility interface, and the address goes
/// to the engine, which compares it with the user's lists. It is not sent
/// to the model.
///
/// What it cannot see: a browser that is not in `browsers`, a page in a
/// window that is not in front, and a browser that does not tell the
/// accessibility interface where it is. The engine then has no address, and
/// the page is not checked.
public enum PageAddress {
    /// The browsers that are asked, by bundle identifier, lower case. Other
    /// apps also show web content, chat and note apps among them, and
    /// their addresses are an implementation detail, not a site the user
    /// went to.
    static let browsers: Set<String> = [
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
        "app.zen-browser.zen",
        "ai.perplexity.comet",
        "com.openai.atlas",
    ]
    /// How long the browser gets to answer each question.
    static let timeout: Float = 0.5
    /// How many elements of a window are looked at, at most, in the search
    /// for its web page. A browser's page sits a few levels below its
    /// window, beside a toolbar of some dozens of elements.
    static let maxElements = 300
    /// How deep below the window the search goes.
    static let maxDepth = 12

    /// Whether the app with this bundle identifier is a browser that is asked.
    public static func isBrowser(bundleID: String?) -> Bool {
        guard let bundleID else { return false }
        return browsers.contains(bundleID.lowercased())
    }

    /// An address as it is passed on: `http` and `https` only. A browser's
    /// own pages (`about:`, `chrome://`, `file://`) are not sites.
    public static func usable(_ raw: String?) -> String? {
        guard let raw = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else { return nil }
        let lower = raw.lowercased()
        guard lower.hasPrefix("http://") || lower.hasPrefix("https://") else { return nil }
        return String(raw.prefix(4096))
    }

    /// The address of the page in the front window, if the app in front is
    /// a browser and says where it is. `nil` otherwise.
    public static func inFront() -> String? {
        guard let app = NSWorkspace.shared.frontmostApplication, isBrowser(bundleID: app.bundleIdentifier) else {
            return nil
        }
        // Asked with every screenshot, this is also where a browser is
        // first told to describe its page, well before anything is clicked.
        AccessibilityWake.frontApp()
        let element = AXUIElementCreateApplication(app.processIdentifier)
        AXUIElementSetMessagingTimeout(element, timeout)
        guard let window = child(of: element, kAXFocusedWindowAttribute) ?? child(of: element, kAXMainWindowAttribute)
        else { return nil }
        // Safari and the Chromium browsers name the page's address as the
        // window's document.
        if let address = usable(attribute(window, kAXDocumentAttribute) as? String) {
            return address
        }
        // Otherwise the page itself is asked: the web area in the window.
        return usable(webAreaAddress(below: window))
    }

    /// The address of the first web area found below `root`, searching
    /// level by level so that the page of the window, not a frame inside
    /// it, is the one found.
    private static func webAreaAddress(below root: AXUIElement) -> String? {
        var level = [root]
        var seen = 0
        for _ in 0..<maxDepth {
            var next: [AXUIElement] = []
            for element in level {
                seen += 1
                if seen > maxElements { return nil }
                if (attribute(element, kAXRoleAttribute) as? String) == "AXWebArea" {
                    if let url = attribute(element, kAXURLAttribute) as? URL {
                        return url.absoluteString
                    }
                    return attribute(element, kAXURLAttribute) as? String
                }
                if let children = attribute(element, kAXChildrenAttribute) as? [AXUIElement] {
                    next.append(contentsOf: children)
                }
            }
            if next.isEmpty { return nil }
            level = next
        }
        return nil
    }

    private static func attribute(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success else { return nil }
        return value
    }

    private static func child(of element: AXUIElement, _ name: String) -> AXUIElement? {
        guard let value = attribute(element, name), CFGetTypeID(value) == AXUIElementGetTypeID() else { return nil }
        // The type was checked on the line above.
        return (value as! AXUIElement)
    }
}
