import AppKit
import ApplicationServices

/// One element of a window, as the accessibility interface describes it.
public struct OutlineElement: Equatable {
    public let depth: Int
    public let role: String
    public let label: String
    public let value: String
    /// Where it is, in points from the top left of the main display.
    public let frame: CGRect?
    public let enabled: Bool
    public let focused: Bool
    /// Whether it hides what is typed into it.
    public let secure: Bool

    /// The element as it is written in a `tree` reply. What a field that
    /// hides its text holds is never written.
    public var wire: JSONObject {
        var object: JSONObject = [
            "depth": depth, "role": role, "label": label, "value": secure ? "" : value,
            "enabled": enabled, "focused": focused, "secure": secure,
        ]
        if let frame {
            object["x"] = Double(frame.origin.x)
            object["y"] = Double(frame.origin.y)
            object["w"] = Double(frame.size.width)
            object["h"] = Double(frame.size.height)
        }
        return object
    }
}

/// Reads the window in front as a tree of its elements, through the
/// accessibility interface, so that a task can be worked on from text
/// without a screenshot being sent.
///
/// It only reads. What it returns goes to the engine, which blanks what
/// looks like a secret before any of it reaches a model.
///
/// What it leaves out: the value of a field that hides what is typed;
/// elements outside the window's own frame, which a person could not see
/// either; and everything beyond its limits on elements, depth and time.
public enum WindowOutline {
    /// How many elements are read at most.
    static let maxElements = 700
    /// How deep below the window the reading goes.
    static let maxDepth = 40
    /// How long reading may take in all, in seconds. An app that answers
    /// slowly gives a shorter outline, not a longer wait.
    static let maxSeconds: TimeInterval = 1.5
    /// How long an app gets to answer one question.
    static let timeout: Float = 0.4
    /// The longest label or value passed on.
    static let maxText = 400

    /// What was read: the app, the window's title, the elements in order
    /// (each followed by what it contains), and whether there was more.
    public struct Tree {
        public let app: String
        /// The app's bundle identifier, or empty if it has none.
        public let bundle: String
        public let window: String
        public let elements: [OutlineElement]
        public let cut: Bool

        public var wire: JSONObject {
            [
                "ok": true, "app": app, "bundle": bundle, "window": window, "elements": elements.map(\.wire),
                "cut": cut,
            ]
        }
    }

    /// Whether an element with this role and subrole hides what is typed.
    static func isSecure(role: String, subrole: String) -> Bool {
        role == "AXSecureTextField" || subrole == "AXSecureTextField"
    }

    /// A label or value as it is passed on: one piece of text, trimmed and
    /// cut to a length. Values that are not text become text where that
    /// says something: a ticked box is "1".
    static func text(_ value: Any?) -> String {
        let raw: String
        switch value {
        case let string as String: raw = string
        case let number as NSNumber: raw = number.stringValue
        default: return ""
        }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return String(trimmed.prefix(maxText))
    }

    /// Whether an element at `frame` is worth reading in a window at
    /// `window`: it has a size and lies at least partly inside. What has
    /// scrolled out of view is not on the screen.
    static func isInView(_ frame: CGRect?, window: CGRect?) -> Bool {
        guard let frame else { return true }
        if frame.width <= 0 || frame.height <= 0 { return false }
        guard let window else { return true }
        return frame.intersects(window)
    }

    /// The window in front, read. `nil` when nothing answers: Accessibility
    /// has not been granted, no app is in front, or the app has no window.
    public static func inFront() -> Tree? {
        guard let app = NSWorkspace.shared.frontmostApplication,
              app.processIdentifier != ProcessInfo.processInfo.processIdentifier
        else { return nil }
        let element = AXUIElementCreateApplication(app.processIdentifier)
        AXUIElementSetMessagingTimeout(element, timeout)
        guard let window = child(of: element, kAXFocusedWindowAttribute) ?? child(of: element, kAXMainWindowAttribute)
        else { return nil }
        let windowFrame = frame(of: values(of: window))
        let title = text(values(of: window)[kAXTitleAttribute])

        var elements: [OutlineElement] = []
        var cut = false
        let deadline = Date().addingTimeInterval(maxSeconds)
        // Depth first, so that an element is followed by what it contains.
        var stack: [(element: AXUIElement, depth: Int)] = children(of: window).reversed().map { ($0, 0) }
        while let (current, depth) = stack.popLast() {
            if elements.count >= maxElements || Date() > deadline {
                cut = true
                break
            }
            let read = values(of: current)
            let role = text(read[kAXRoleAttribute])
            let place = frame(of: read)
            // What is out of view is skipped with all it contains.
            guard isInView(place, window: windowFrame) else { continue }
            let secure = isSecure(role: role, subrole: text(read[kAXSubroleAttribute]))
            let title = text(read[kAXTitleAttribute])
            let label = title.isEmpty ? text(read[kAXDescriptionAttribute]) : title
            elements.append(
                OutlineElement(
                    depth: depth, role: role, label: label,
                    // Never asked for, and never kept, where the field hides it.
                    value: secure ? "" : text(read[kAXValueAttribute]),
                    frame: place,
                    enabled: (read[kAXEnabledAttribute] as? NSNumber)?.boolValue ?? true,
                    focused: (read[kAXFocusedAttribute] as? NSNumber)?.boolValue ?? false,
                    secure: secure))
            if depth < maxDepth {
                stack.append(contentsOf: children(of: current).reversed().map { ($0, depth + 1) })
            }
        }
        return Tree(
            app: app.localizedName ?? "", bundle: app.bundleIdentifier ?? "", window: title, elements: elements,
            cut: cut)
    }

    /// The attributes read of every element, asked for in one go.
    private static let wanted: [String] = [
        kAXRoleAttribute, kAXSubroleAttribute, kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute,
        kAXPositionAttribute, kAXSizeAttribute, kAXEnabledAttribute, kAXFocusedAttribute,
    ]

    /// Several attributes of an element with one question to its app.
    private static func values(of element: AXUIElement) -> [String: Any] {
        var raw: CFArray?
        let names = wanted as CFArray
        let asked = AXUIElementCopyMultipleAttributeValues(
            element, names, AXCopyMultipleAttributeOptions(rawValue: 0), &raw)
        guard asked == .success, let list = (raw as NSArray?) as? [AnyObject], list.count == wanted.count
        else { return [:] }
        var found: [String: Any] = [:]
        for (name, value) in zip(wanted, list) {
            // An attribute the element does not have comes back as an error value.
            if CFGetTypeID(value) == AXValueGetTypeID(), AXValueGetType(value as! AXValue) == .axError {
                continue
            }
            found[name] = value
        }
        return found
    }

    /// Where an element is, from its position and size.
    private static func frame(of values: [String: Any]) -> CGRect? {
        guard let position = values[kAXPositionAttribute], let size = values[kAXSizeAttribute],
              CFGetTypeID(position as CFTypeRef) == AXValueGetTypeID(),
              CFGetTypeID(size as CFTypeRef) == AXValueGetTypeID()
        else { return nil }
        var origin = CGPoint.zero
        var extent = CGSize.zero
        guard AXValueGetValue(position as! AXValue, .cgPoint, &origin),
              AXValueGetValue(size as! AXValue, .cgSize, &extent)
        else { return nil }
        return CGRect(origin: origin, size: extent)
    }

    /// What an element contains. Where it says which of its rows or
    /// children are in view, a long list or table, only those are taken.
    private static func children(of element: AXUIElement) -> [AXUIElement] {
        for name in [kAXVisibleRowsAttribute, kAXVisibleChildrenAttribute, kAXChildrenAttribute] {
            if let found = attribute(element, name) as? [AXUIElement], !found.isEmpty {
                return found
            }
        }
        return []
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
