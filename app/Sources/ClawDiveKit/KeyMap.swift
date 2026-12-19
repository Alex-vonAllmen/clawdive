import Carbon.HIToolbox
import Foundation

/// Which key produces a character: its virtual key code, and whether Shift
/// must be held.
public typealias KeyStroke = (code: UInt16, shift: Bool)

/// Maps characters to keys.
public enum KeyMap {
    /// Key positions on a US ANSI keyboard. Used only when the keyboard
    /// layout in use cannot be read.
    static let usUnshifted: [Character: UInt16] = [
        "a": 0x00, "s": 0x01, "d": 0x02, "f": 0x03, "h": 0x04, "g": 0x05, "z": 0x06, "x": 0x07,
        "c": 0x08, "v": 0x09, "b": 0x0B, "q": 0x0C, "w": 0x0D, "e": 0x0E, "r": 0x0F, "y": 0x10,
        "t": 0x11, "1": 0x12, "2": 0x13, "3": 0x14, "4": 0x15, "6": 0x16, "5": 0x17, "=": 0x18,
        "9": 0x19, "7": 0x1A, "-": 0x1B, "8": 0x1C, "0": 0x1D, "]": 0x1E, "o": 0x1F, "u": 0x20,
        "[": 0x21, "i": 0x22, "p": 0x23, "l": 0x25, "j": 0x26, "'": 0x27, "k": 0x28, ";": 0x29,
        "\\": 0x2A, ",": 0x2B, "/": 0x2C, "n": 0x2D, "m": 0x2E, ".": 0x2F, "`": 0x32,
    ]

    static let usShifted: [Character: Character] = [
        "!": "1", "@": "2", "#": "3", "$": "4", "%": "5", "^": "6", "&": "7", "*": "8", "(": "9",
        ")": "0", "_": "-", "+": "=", "{": "[", "}": "]", "|": "\\", ":": ";", "\"": "'", "<": ",",
        ">": ".", "?": "/", "~": "`",
    ]

    /// The key for a character on a US ANSI keyboard.
    public static func usKeyStroke(for character: Character) -> KeyStroke? {
        let lower = Character(String(character).lowercased())
        if let code = usUnshifted[lower] {
            return (code, false)
        }
        if let base = usShifted[character], let code = usUnshifted[base] {
            return (code, true)
        }
        return nil
    }

    /// What each key produces with nothing held, by key code: the inverse
    /// of a layout, for naming the key that was pressed whatever Shift made
    /// of it. Shift-comma is the comma key, not "<".
    public static func unshifted(in layout: [Character: KeyStroke]) -> [UInt16: Character] {
        var keys: [UInt16: Character] = [:]
        for (character, stroke) in layout where !stroke.shift {
            // Two characters on one key cannot both be the unshifted one;
            // keep the choice the same from run to run.
            if let known = keys[stroke.code], String(known) <= String(character) {
                continue
            }
            keys[stroke.code] = character
        }
        return keys
    }

    /// The keys of the keyboard layout in use, so that a shortcut such as ⌘Z
    /// reaches the right key on QWERTZ and AZERTY keyboards.
    ///
    /// Call on the main thread. Returns an empty table if the layout cannot
    /// be read; callers then fall back to `usKeyStroke`.
    public static func currentLayout() -> [Character: KeyStroke] {
        var table: [Character: KeyStroke] = [:]
        guard let source = TISCopyCurrentKeyboardLayoutInputSource()?.takeRetainedValue(),
              let property = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData)
        else { return table }
        let layoutData = Unmanaged<CFData>.fromOpaque(property).takeUnretainedValue() as Data
        let keyboardType = UInt32(LMGetKbdType())
        // kUCKeyTranslateNoDeadKeysMask
        let noDeadKeys: OptionBits = 1

        layoutData.withUnsafeBytes { (raw: UnsafeRawBufferPointer) in
            guard let layout = raw.bindMemory(to: UCKeyboardLayout.self).baseAddress else { return }
            for shift in [false, true] {
                for code in UInt16(0)..<128 {
                    var deadKeyState: UInt32 = 0
                    var length: Int = 0
                    var characters = [UniChar](repeating: 0, count: 4)
                    // 2 is Shift in the modifier format UCKeyTranslate takes.
                    let modifierState: UInt32 = shift ? 2 : 0
                    let status = UCKeyTranslate(
                        layout, code, UInt16(kUCKeyActionDisplay), modifierState, keyboardType,
                        noDeadKeys, &deadKeyState, characters.count, &length, &characters)
                    guard status == noErr, length == 1, let scalar = Unicode.Scalar(characters[0]) else { continue }
                    let character = Character(scalar)
                    if scalar.properties.generalCategory == .control || character == " " {
                        continue
                    }
                    // First hit wins: unshifted before shifted, the main
                    // block before the numeric keypad.
                    if table[character] == nil {
                        table[character] = (code, shift)
                    }
                }
            }
        }
        return table
    }
}
