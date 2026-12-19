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
        case "forward_delete", "forwarddelete": return "⌦"
        case "pageup": return "Page Up"
        case "pagedown": return "Page Down"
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

    /// Punctuation the config file writes as a word, so that it cannot be
    /// taken for the `+` between the parts of a shortcut or lost at the end.
    static let words: [Character: String] = ["+": "plus", "-": "minus", ",": "comma", ".": "period", "/": "slash"]

    /// `ctrl+alt+c` as ⌃⌥C. Text that is not a shortcut comes back as it is.
    public static func display(_ config: String) -> String {
        var parts = config.lowercased().split(separator: "+", omittingEmptySubsequences: false)
            .map { $0.trimmingCharacters(in: .whitespaces) }
        // A plus sign written as itself: "cmd++".
        if config.hasSuffix("+"), parts.count >= 2 {
            parts.removeLast(2)
            parts.append("plus")
        }
        guard let key = parts.last, !key.isEmpty, !parts.dropLast().contains("") else { return config }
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
        if let symbol = words.first(where: { $0.value == key || (key == "dot" && $0.value == "period") })?.key {
            return symbols(held) + String(symbol)
        }
        return symbols(held) + (key.count == 1 ? key.uppercased() : Shortcut.display(key))
    }

    /// Keys with a name, by their virtual key code.
    static let named: [UInt16: String] = [
        49: "space", 36: "return", 48: "tab", 123: "left", 124: "right", 125: "down", 126: "up",
        115: "home", 119: "end", 116: "pageup", 121: "pagedown", 51: "delete", 117: "forwarddelete",
        122: "f1", 120: "f2", 99: "f3", 118: "f4", 96: "f5", 97: "f6", 98: "f7", 100: "f8", 101: "f9",
        109: "f10", 103: "f11", 111: "f12",
    ]

    /// The config file's name for a key: a named key, or the character the
    /// key produces on the keyboard layout in use, whether a letter, a
    /// digit or punctuation. `nil` for a key that produces nothing to see.
    public static func keyName(keyCode: UInt16, characters: String?) -> String? {
        if let name = named[keyCode] {
            return name
        }
        guard let characters, characters.count == 1, let character = characters.lowercased().first,
              !character.isWhitespace,
              // Keys without a character of their own report one from the
              // private-use range.
              character.unicodeScalars.allSatisfy({ scalar in
                  let category = scalar.properties.generalCategory
                  return category != .control && category != .privateUse && category != .format
              })
        else { return nil }
        return words[character] ?? String(character)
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
