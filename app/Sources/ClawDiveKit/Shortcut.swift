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

/// A shortcut in its two spellings: as the config file writes it
/// (`ctrl+alt+c`), and as a Mac shows it (⌃⌥C). The user only ever sees the
/// second.
public enum ShortcutText {
    /// The modifiers as a Mac writes them, in the order it writes them.
    static func symbols(_ held: KeyModifiers) -> String {
        var text = ""
        if held.contains(.control) { text += "⌃" }
        if held.contains(.option) { text += "⌥" }
        if held.contains(.shift) { text += "⇧" }
        if held.contains(.command) { text += "⌘" }
        return text
    }

    /// `ctrl+alt+c` as ⌃⌥C. Text that is not a shortcut comes back as it is.
    public static func display(_ config: String) -> String {
        let parts = config.lowercased().split(separator: "+").map { $0.trimmingCharacters(in: .whitespaces) }
        guard let key = parts.last, !key.isEmpty else { return config }
        var held: KeyModifiers = []
        for part in parts.dropLast() {
            switch part {
            case "ctrl", "control": held.insert(.control)
            case "alt", "option", "opt": held.insert(.option)
            case "shift": held.insert(.shift)
            case "cmd", "command", "super", "meta", "win": held.insert(.command)
            default: return config
            }
        }
        return symbols(held) + (key.count == 1 ? key.uppercased() : Shortcut.display(key))
    }

    /// Keys with a name, by their virtual key code.
    static let named: [UInt16: String] = [
        49: "space", 36: "return", 48: "tab", 123: "left", 124: "right", 125: "down", 126: "up",
        122: "f1", 120: "f2", 99: "f3", 118: "f4", 96: "f5", 97: "f6", 98: "f7", 100: "f8", 101: "f9",
        109: "f10", 103: "f11", 111: "f12",
    ]

    /// The config file's name for a key: a named key, or a letter or digit
    /// as the keyboard layout in use produces it. `nil` for anything else.
    public static func keyName(keyCode: UInt16, characters: String?) -> String? {
        if let name = named[keyCode] {
            return name
        }
        guard let characters, characters.count == 1, let character = characters.lowercased().first,
              character.isASCII, character.isLetter || character.isNumber
        else { return nil }
        return String(character)
    }

    /// The config file's spelling of a key press, or `nil` if it cannot be
    /// a system-wide shortcut: it needs Control, Option or Command, or it
    /// would take an ordinary key away from typing.
    public static func config(held: KeyModifiers, keyCode: UInt16, characters: String?) -> String? {
        guard !held.isDisjoint(with: [.control, .option, .command]), !held.contains(.function),
              let key = keyName(keyCode: keyCode, characters: characters)
        else { return nil }
        var parts: [String] = []
        if held.contains(.control) { parts.append("ctrl") }
        if held.contains(.option) { parts.append("alt") }
        if held.contains(.shift) { parts.append("shift") }
        if held.contains(.command) { parts.append("cmd") }
        parts.append(key)
        return parts.joined(separator: "+")
    }
}
