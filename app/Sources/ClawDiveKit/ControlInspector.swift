import AppKit
import ApplicationServices

/// A control as the accessibility interface describes it.
public struct ControlInfo: Equatable {
    /// The kind of control, such as `AXButton`. Empty if it has none.
    public let role: String
    /// Its title or accessible description. Empty if it has none.
    public let label: String

    public init(role: String, label: String) {
        self.role = role
        self.label = label
    }
}

/// Reads what is under a screen position, so that the engine can ask
/// before a click on a button that sends, pays or deletes.
///
/// It only reads. What it returns goes to the engine, which uses it to
/// decide whether to ask the user; it is not sent to the model.
public enum ControlInspector {
    /// Roles of things that do something when pressed.
    static let pressable: Set<String> = ["AXButton", "AXLink", "AXMenuItem"]
    /// How many levels above the element under the pointer are searched
    /// for the button or link it belongs to. The text of a button on a web
    /// page is often an element of its own, a few levels inside the button.
    static let levels = 5
    /// How long an app gets to answer. The system's default is six
    /// seconds, far too long to hold a click up for.
    static let timeout: Float = 0.5
    /// The longest label passed on.
    static let maxLabel = 200

    /// Chooses what to report from the element under the pointer and the
    /// elements above it, nearest first: the first that can be pressed, or
    /// else the element under the pointer itself. A pressable element with
    /// no label of its own takes the first text found below it.
    static func pick<Chain: Sequence>(from chain: Chain) -> ControlInfo? where Chain.Element == ControlInfo {
        var underPointer: ControlInfo?
        var text = ""
        var seen = 0
        for control in chain {
            if underPointer == nil { underPointer = control }
            if pressable.contains(control.role) {
                return ControlInfo(role: control.role, label: control.label.isEmpty ? text : control.label)
            }
            if text.isEmpty { text = control.label }
            seen += 1
            if seen >= levels { break }
        }
        return underPointer
    }

    /// The control at a screen position, in points from the top left of
    /// the main display. `nil` when nothing answers: Accessibility has not
    /// been granted, or the app there draws its own controls.
    public static func control(atX x: Int, y: Int) -> ControlInfo? {
        guard AccessibilityWake.frontApp() else { return lookUp(atX: x, y: y) }
        // The app was asked to describe its windows just now, and does so
        // in its own time: look until something that can be pressed
        // answers, a few times.
        var found: ControlInfo?
        for _ in 0..<AccessibilityWake.tries {
            Thread.sleep(forTimeInterval: AccessibilityWake.pause)
            found = lookUp(atX: x, y: y)
            if let found, pressable.contains(found.role) { break }
        }
        return found
    }

    private static func lookUp(atX x: Int, y: Int) -> ControlInfo? {
        let system = AXUIElementCreateSystemWide()
        AXUIElementSetMessagingTimeout(system, timeout)
        // The whole screen is asked first. On a real Mac that question has
        // been seen to run out of time while the app in front answered at
        // once, so the app is asked next.
        guard var element = hit(in: system, x: x, y: y) ?? hitInFrontApp(x: x, y: y) else { return nil }

        // One of this app's own windows, such as the progress overlay, can
        // sit over the point. It is not what a click is meant for: look
        // inside the app in front instead.
        var owner: pid_t = 0
        if AXUIElementGetPid(element, &owner) == .success, owner == ProcessInfo.processInfo.processIdentifier {
            guard let front = NSWorkspace.shared.frontmostApplication?.processIdentifier, front != owner,
                  let inside = hit(in: AXUIElementCreateApplication(front), x: x, y: y)
            else { return nil }
            element = inside
        }

        let chain = sequence(first: element) { parent(of: $0) }.lazy.map { describe($0) }
        return pick(from: chain)
    }

    /// Whether an element with this role and subrole is a password field.
    static func isPasswordField(role: String, subrole: String) -> Bool {
        role == "AXSecureTextField" || subrole == "AXSecureTextField"
    }

    /// Whether the keyboard's focus is in a password field, with the
    /// focused element's role. `nil` when nothing answers.
    public static func focusedField() -> (secure: Bool, role: String)? {
        guard let element = focusedElement() else { return nil }
        guard let role = text(element, kAXRoleAttribute) else { return nil }
        let subrole = text(element, kAXSubroleAttribute) ?? ""
        return (isPasswordField(role: role, subrole: subrole), role)
    }

    /// What the keyboard would press: the element that has the focus, and
    /// the default button of its window, which Return presses wherever
    /// the focus is. Either can be missing. Read only, like the rest.
    public static func keyTargets() -> (focused: ControlInfo?, defaultButton: ControlInfo?) {
        if AccessibilityWake.frontApp() { Thread.sleep(forTimeInterval: AccessibilityWake.pause) }
        guard let element = focusedElement() else { return (nil, nil) }
        var defaultButton: ControlInfo?
        if let window = attribute(element, kAXWindowAttribute), CFGetTypeID(window) == AXUIElementGetTypeID(),
           let button = attribute(window as! AXUIElement, kAXDefaultButtonAttribute),
           CFGetTypeID(button) == AXUIElementGetTypeID() {
            defaultButton = labelled(button as! AXUIElement)
        }
        return (labelled(element), defaultButton)
    }

    /// An element with its label. A button or link without one of its own
    /// takes the first text found directly inside it, as a button on a web
    /// page keeps its words there.
    private static func labelled(_ element: AXUIElement) -> ControlInfo {
        let own = describe(element)
        guard own.label.isEmpty, pressable.contains(own.role),
              let children = attribute(element, kAXChildrenAttribute) as? [AXUIElement]
        else { return own }
        return withLabel(own, from: children.prefix(levels).map { describe($0) })
    }

    /// `control` with the first label found among `inside`, if it has
    /// none of its own.
    static func withLabel(_ control: ControlInfo, from inside: [ControlInfo]) -> ControlInfo {
        guard control.label.isEmpty, let found = inside.first(where: { !$0.label.isEmpty }) else { return control }
        return ControlInfo(role: control.role, label: found.label)
    }

    /// The element that has the keyboard's focus: as the whole screen
    /// says, or else as the app in front says. See `lookUp` for why both.
    private static func focusedElement() -> AXUIElement? {
        func focus(of root: AXUIElement) -> AXUIElement? {
            AXUIElementSetMessagingTimeout(root, timeout)
            guard let value = attribute(root, kAXFocusedUIElementAttribute),
                  CFGetTypeID(value) == AXUIElementGetTypeID()
            else { return nil }
            // The type was checked on the line above.
            return (value as! AXUIElement)
        }
        if let element = focus(of: AXUIElementCreateSystemWide()) { return element }
        guard let front = NSWorkspace.shared.frontmostApplication?.processIdentifier,
              front != ProcessInfo.processInfo.processIdentifier
        else { return nil }
        return focus(of: AXUIElementCreateApplication(front))
    }

    /// What the app in front has at a position, if it is not this app.
    private static func hitInFrontApp(x: Int, y: Int) -> AXUIElement? {
        guard let front = NSWorkspace.shared.frontmostApplication?.processIdentifier,
              front != ProcessInfo.processInfo.processIdentifier
        else { return nil }
        let app = AXUIElementCreateApplication(front)
        AXUIElementSetMessagingTimeout(app, timeout)
        return hit(in: app, x: x, y: y)
    }

    private static func hit(in root: AXUIElement, x: Int, y: Int) -> AXUIElement? {
        var found: AXUIElement?
        guard AXUIElementCopyElementAtPosition(root, Float(x), Float(y), &found) == .success else { return nil }
        return found
    }

    private static func attribute(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success else { return nil }
        return value
    }

    private static func text(_ element: AXUIElement, _ name: String) -> String? {
        guard let value = attribute(element, name) as? String else { return nil }
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : String(trimmed.prefix(maxLabel))
    }

    private static func parent(of element: AXUIElement) -> AXUIElement? {
        guard let value = attribute(element, kAXParentAttribute),
              CFGetTypeID(value) == AXUIElementGetTypeID()
        else { return nil }
        // The type was checked on the line above.
        return (value as! AXUIElement)
    }

    private static func describe(_ element: AXUIElement) -> ControlInfo {
        let role = text(element, kAXRoleAttribute) ?? ""
        var label = text(element, kAXTitleAttribute) ?? text(element, kAXDescriptionAttribute)
        // The words of a button on a web page are a text element inside
        // it. The value of anything else, a text field above all, is not
        // read.
        if label == nil, role == "AXStaticText" {
            label = text(element, kAXValueAttribute)
        }
        return ControlInfo(role: role, label: label ?? "")
    }
}
