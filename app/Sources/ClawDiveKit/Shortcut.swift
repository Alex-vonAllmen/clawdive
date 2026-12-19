import Carbon.HIToolbox
import Foundation

/// A system-wide keyboard shortcut: what to register, and how to show it.
public struct Shortcut: Equatable {
    /// The virtual key code.
    public let keyCode: UInt32
    /// Carbon modifier masks, as `RegisterEventHotKey` takes them.
    public let modifiers: UInt32
    /// The shortcut as menus write it, such as "⌃⌥C".
    public let label: String

    /// Control-Option-C: used until the engine reports the user's choice.
    public static let standard = Shortcut(
        keyCode: UInt32(kVK_ANSI_C), modifiers: UInt32(controlKey | optionKey), label: "⌃⌥C")

    public init(keyCode: UInt32, modifiers: UInt32, label: String) {
        self.keyCode = keyCode
        self.modifiers = modifiers
        self.label = label
    }

    /// Reads the `shortcut` of the engine's `ready` message, which has the
    /// form of a `key` action. `layout` holds the keys of the keyboard
    /// layout in use, so that a letter means the key labelled with it.
    ///
    /// `nil` if the object is malformed, if it holds neither Control, Option
    /// nor Command (it would take an ordinary key away from typing), if it
    /// uses fn, or if the layout has no key for the character.
    public init?(wire object: JSONObject, layout: [Character: KeyStroke]) {
        guard let action = DesktopAction(object), case .key(let held, let key) = action else { return nil }
        guard !held.contains(.function), !held.isDisjoint(with: [.control, .option, .command]) else { return nil }

        var mask = 0
        var text = ""
        if held.contains(.control) { mask |= controlKey; text += "⌃" }
        if held.contains(.option) { mask |= optionKey; text += "⌥" }
        if held.contains(.shift) { mask |= shiftKey; text += "⇧" }
        if held.contains(.command) { mask |= cmdKey; text += "⌘" }

        let code: UInt16
        switch key {
        case .named(let name, let keyCode):
            code = keyCode
            text += Shortcut.display(name)
        case .character(let character):
            guard let lower = character.lowercased().first,
                  let stroke = layout[lower] ?? KeyMap.usKeyStroke(for: lower)
            else { return nil }
            code = stroke.code
            text += character.uppercased()
        }
        self.init(keyCode: UInt32(code), modifiers: UInt32(mask), label: text)
    }

    /// A named key as menus write it.
    static func display(_ name: String) -> String {
        switch name {
        case "space": return "Space"
        case "return": return "↩"
        case "tab": return "⇥"
        case "escape": return "⎋"
        case "delete": return "⌫"
        case "forward_delete": return "⌦"
        case "up": return "↑"
        case "down": return "↓"
        case "left": return "←"
        case "right": return "→"
        default: return name.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }
}
