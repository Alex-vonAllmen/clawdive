import Foundation

/// A mouse button.
public enum MouseButton: String, Equatable {
    case left, right, middle
}

/// Modifier keys held during a key press.
public struct KeyModifiers: OptionSet, Equatable {
    public let rawValue: Int
    public init(rawValue: Int) { self.rawValue = rawValue }

    public static let command = KeyModifiers(rawValue: 1 << 0)
    public static let shift = KeyModifiers(rawValue: 1 << 1)
    public static let option = KeyModifiers(rawValue: 1 << 2)
    public static let control = KeyModifiers(rawValue: 1 << 3)
    public static let function = KeyModifiers(rawValue: 1 << 4)

    /// Reads the protocol's list of names. Unknown names make it `nil`, so a
    /// modifier this app does not understand is never silently dropped.
    public init?(names: [String]) {
        var value: KeyModifiers = []
        for name in names {
            switch name {
            case "cmd": value.insert(.command)
            case "shift": value.insert(.shift)
            case "alt": value.insert(.option)
            case "ctrl": value.insert(.control)
            case "fn": value.insert(.function)
            default: return nil
            }
        }
        self = value
    }
}

/// The key of a key press.
public enum KeySpec: Equatable {
    /// A character, to be mapped through the keyboard layout.
    case character(Character)
    /// A named key with its macOS virtual key code.
    case named(name: String, keyCode: UInt16)
}

/// An action the engine asks the app to perform. Positions are in screen
/// points with the origin at the top left of the captured display.
///
/// The engine sends one only after the action has passed its approval gate.
/// This app performs nothing that did not arrive as one of these.
public enum DesktopAction: Equatable {
    case click(x: Double, y: Double, button: MouseButton, count: Int)
    case move(x: Double, y: Double)
    case drag(fromX: Double, fromY: Double, toX: Double, toY: Double)
    case scroll(x: Double, y: Double, dx: Int, dy: Int)
    case type(text: String, paste: Bool)
    case key(modifiers: KeyModifiers, key: KeySpec)
    case openApp(name: String)

    /// Decodes the `action` object of a `perform` request. `nil` if it is
    /// malformed or of a kind this app does not know.
    public init?(_ object: JSONObject) {
        func number(_ key: String) -> Double? { (object[key] as? NSNumber)?.doubleValue }
        func integer(_ key: String) -> Int? { (object[key] as? NSNumber)?.intValue }

        switch object["action"] as? String {
        case "click":
            let count = integer("count") ?? 1
            guard let x = number("x"), let y = number("y"),
                  let button = MouseButton(rawValue: object["button"] as? String ?? "left"),
                  (1...3).contains(count)
            else { return nil }
            self = .click(x: x, y: y, button: button, count: count)
        case "move":
            guard let x = number("x"), let y = number("y") else { return nil }
            self = .move(x: x, y: y)
        case "drag":
            guard let x = number("x"), let y = number("y"),
                  let toX = number("to_x"), let toY = number("to_y")
            else { return nil }
            self = .drag(fromX: x, fromY: y, toX: toX, toY: toY)
        case "scroll":
            guard let x = number("x"), let y = number("y") else { return nil }
            self = .scroll(x: x, y: y, dx: integer("dx") ?? 0, dy: integer("dy") ?? 0)
        case "type":
            guard let text = object["text"] as? String else { return nil }
            self = .type(text: text, paste: (object["method"] as? String ?? "paste") == "paste")
        case "key":
            guard let modifiers = KeyModifiers(names: object["modifiers"] as? [String] ?? []),
                  let key = object["key"] as? JSONObject
            else { return nil }
            if let text = key["char"] as? String, text.count == 1, let character = text.first {
                self = .key(modifiers: modifiers, key: .character(character))
            } else if let name = key["named"] as? String,
                      let code = (key["mac_key_code"] as? NSNumber)?.intValue, (0...127).contains(code) {
                self = .key(modifiers: modifiers, key: .named(name: name, keyCode: UInt16(code)))
            } else {
                return nil
            }
        case "open_app":
            guard let name = object["app"] as? String, !name.isEmpty, !name.hasPrefix("-") else { return nil }
            self = .openApp(name: name)
        default:
            return nil
        }
    }
}
