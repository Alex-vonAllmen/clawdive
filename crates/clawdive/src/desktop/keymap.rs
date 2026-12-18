//! macOS virtual key codes.
//!
//! Named keys have the same code on every keyboard. Character keys do not:
//! the codes below are positions on a US ANSI keyboard, used only when the
//! current layout cannot be read.

use clawdive_core::keys::NamedKey;

/// The virtual key code of a named key.
pub fn named(key: NamedKey) -> u16 {
    match key {
        NamedKey::Return => 0x24,
        NamedKey::Tab => 0x30,
        NamedKey::Space => 0x31,
        NamedKey::Delete => 0x33,
        NamedKey::Escape => 0x35,
        NamedKey::ForwardDelete => 0x75,
        NamedKey::Home => 0x73,
        NamedKey::End => 0x77,
        NamedKey::PageUp => 0x74,
        NamedKey::PageDown => 0x79,
        NamedKey::Left => 0x7B,
        NamedKey::Right => 0x7C,
        NamedKey::Down => 0x7D,
        NamedKey::Up => 0x7E,
        NamedKey::F(n) => match n {
            1 => 0x7A,
            2 => 0x78,
            3 => 0x63,
            4 => 0x76,
            5 => 0x60,
            6 => 0x61,
            7 => 0x62,
            8 => 0x64,
            9 => 0x65,
            10 => 0x6D,
            11 => 0x67,
            _ => 0x6F,
        },
    }
}

/// Whether real events for this key carry the "function" flag.
pub fn is_function_area(key: NamedKey) -> bool {
    matches!(
        key,
        NamedKey::ForwardDelete
            | NamedKey::Home
            | NamedKey::End
            | NamedKey::PageUp
            | NamedKey::PageDown
            | NamedKey::Left
            | NamedKey::Right
            | NamedKey::Down
            | NamedKey::Up
            | NamedKey::F(_)
    )
}

/// Whether real events for this key carry the "numeric pad" flag.
pub fn is_arrow(key: NamedKey) -> bool {
    matches!(key, NamedKey::Left | NamedKey::Right | NamedKey::Down | NamedKey::Up)
}

const US_UNSHIFTED: &[(char, u16)] = &[
    ('a', 0x00),
    ('s', 0x01),
    ('d', 0x02),
    ('f', 0x03),
    ('h', 0x04),
    ('g', 0x05),
    ('z', 0x06),
    ('x', 0x07),
    ('c', 0x08),
    ('v', 0x09),
    ('b', 0x0B),
    ('q', 0x0C),
    ('w', 0x0D),
    ('e', 0x0E),
    ('r', 0x0F),
    ('y', 0x10),
    ('t', 0x11),
    ('1', 0x12),
    ('2', 0x13),
    ('3', 0x14),
    ('4', 0x15),
    ('6', 0x16),
    ('5', 0x17),
    ('=', 0x18),
    ('9', 0x19),
    ('7', 0x1A),
    ('-', 0x1B),
    ('8', 0x1C),
    ('0', 0x1D),
    (']', 0x1E),
    ('o', 0x1F),
    ('u', 0x20),
    ('[', 0x21),
    ('i', 0x22),
    ('p', 0x23),
    ('l', 0x25),
    ('j', 0x26),
    ('\'', 0x27),
    ('k', 0x28),
    (';', 0x29),
    ('\\', 0x2A),
    (',', 0x2B),
    ('/', 0x2C),
    ('n', 0x2D),
    ('m', 0x2E),
    ('.', 0x2F),
    ('`', 0x32),
];

const US_SHIFTED: &[(char, char)] = &[
    ('!', '1'),
    ('@', '2'),
    ('#', '3'),
    ('$', '4'),
    ('%', '5'),
    ('^', '6'),
    ('&', '7'),
    ('*', '8'),
    ('(', '9'),
    (')', '0'),
    ('_', '-'),
    ('+', '='),
    ('{', '['),
    ('}', ']'),
    ('|', '\\'),
    (':', ';'),
    ('"', '\''),
    ('<', ','),
    ('>', '.'),
    ('?', '/'),
    ('~', '`'),
];

/// The key code for a character on a US ANSI keyboard, and whether Shift is
/// needed to produce it.
pub fn us_ansi(character: char) -> Option<(u16, bool)> {
    let lower = character.to_ascii_lowercase();
    if let Some((_, code)) = US_UNSHIFTED.iter().find(|(c, _)| *c == lower) {
        return Some((*code, false));
    }
    let (_, base) = US_SHIFTED.iter().find(|(c, _)| *c == character)?;
    let (_, code) = US_UNSHIFTED.iter().find(|(c, _)| c == base)?;
    Some((*code, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn us_codes_are_unique_and_cover_the_alphabet() {
        let codes: HashSet<u16> = US_UNSHIFTED.iter().map(|(_, code)| *code).collect();
        assert_eq!(codes.len(), US_UNSHIFTED.len());
        for letter in 'a'..='z' {
            assert!(us_ansi(letter).is_some(), "{letter}");
        }
        for digit in '0'..='9' {
            assert!(us_ansi(digit).is_some(), "{digit}");
        }
    }

    #[test]
    fn well_known_codes() {
        assert_eq!(us_ansi('a'), Some((0x00, false)));
        assert_eq!(us_ansi('A'), Some((0x00, false)));
        assert_eq!(us_ansi('c'), Some((0x08, false)));
        assert_eq!(us_ansi('v'), Some((0x09, false)));
        assert_eq!(us_ansi('?'), Some((0x2C, true)));
        assert_eq!(us_ansi('+'), Some((0x18, true)));
        assert_eq!(us_ansi('é'), None);
        assert_eq!(named(NamedKey::Return), 0x24);
        assert_eq!(named(NamedKey::F(12)), 0x6F);
    }

    #[test]
    fn named_codes_do_not_collide_with_each_other() {
        let mut keys = vec![
            NamedKey::Return,
            NamedKey::Tab,
            NamedKey::Space,
            NamedKey::Delete,
            NamedKey::Escape,
            NamedKey::ForwardDelete,
            NamedKey::Home,
            NamedKey::End,
            NamedKey::PageUp,
            NamedKey::PageDown,
            NamedKey::Left,
            NamedKey::Right,
            NamedKey::Down,
            NamedKey::Up,
        ];
        keys.extend((1..=12).map(NamedKey::F));
        let codes: HashSet<u16> = keys.iter().map(|key| named(*key)).collect();
        assert_eq!(codes.len(), keys.len());
    }
}
