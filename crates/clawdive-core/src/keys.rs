//! Key-combination parsing.
//!
//! Models write combinations in many dialects: `cmd+c`, `Command+C`,
//! `super+shift+Tab`, `ctrl+Page_Down`. [`KeyCombo::parse`] accepts those and
//! produces one normal form that the platform layer maps to key codes.

use std::fmt;

/// Modifier keys held during a key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    /// Command (⌘).
    pub cmd: bool,
    /// Shift (⇧).
    pub shift: bool,
    /// Option / Alt (⌥).
    pub alt: bool,
    /// Control (⌃).
    pub ctrl: bool,
    /// Function (fn).
    pub function: bool,
}

impl Modifiers {
    /// True when no modifier is held.
    pub fn is_empty(&self) -> bool {
        !(self.cmd || self.shift || self.alt || self.ctrl || self.function)
    }
}

/// A non-character key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum NamedKey {
    Return,
    Tab,
    Space,
    Escape,
    /// Backspace (⌫), labelled "delete" on Mac keyboards.
    Delete,
    /// Forward delete (⌦).
    ForwardDelete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    /// F1 to F12.
    F(u8),
}

/// The key being pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A printable character, lowercased.
    Char(char),
    /// A named key.
    Named(NamedKey),
}

/// A key with its modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCombo {
    /// Modifiers held.
    pub modifiers: Modifiers,
    /// The key pressed.
    pub key: Key,
}

/// Why a combination could not be parsed. Sent back to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyError(pub String);

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for KeyError {}

impl KeyCombo {
    /// Parses a combination such as `cmd+shift+4` or `Return`.
    pub fn parse(input: &str) -> Result<KeyCombo, KeyError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(KeyError("\"keys\" must not be empty".into()));
        }
        if trimmed.chars().count() > 64 {
            return Err(KeyError("\"keys\" is too long for one key combination".into()));
        }

        // Split on '+', keeping a trailing "+" as the plus key ("cmd++").
        let mut parts: Vec<&str> = trimmed.split('+').collect();
        if trimmed.ends_with('+') {
            // "cmd++" splits into ["cmd", "", ""]; "+" into ["", ""].
            parts.truncate(parts.len().saturating_sub(2));
            parts.push("+");
        }

        let mut modifiers = Modifiers::default();
        let mut key: Option<Key> = None;
        for part in parts {
            let token = normalize(part);
            if token.is_empty() {
                return Err(KeyError(format!("empty key name in {input:?}")));
            }
            if apply_modifier(&token, &mut modifiers) {
                continue;
            }
            if key.is_some() {
                return Err(KeyError(format!(
                    "{input:?} has more than one non-modifier key; send one combination per action"
                )));
            }
            key = Some(parse_key(&token).ok_or_else(|| {
                KeyError(format!(
                    "unknown key {part:?}; use a character, or return, tab, space, escape, delete, \
                     forwarddelete, up, down, left, right, home, end, pageup, pagedown, f1-f12"
                ))
            })?);
        }

        match key {
            Some(key) => Ok(KeyCombo { modifiers, key }),
            None => Err(KeyError(format!("{input:?} has only modifiers; add the key to press"))),
        }
    }
}

/// Lowercases and drops spaces and underscores, so `Page_Up` equals `pageup`.
/// A lone `+`, `_` or space survives as itself.
fn normalize(part: &str) -> String {
    let trimmed = part.trim();
    if trimmed.chars().count() == 1 {
        return trimmed.to_lowercase();
    }
    if part == " " {
        return " ".into();
    }
    trimmed.chars().filter(|c| *c != '_' && *c != ' ').flat_map(char::to_lowercase).collect()
}

fn apply_modifier(token: &str, modifiers: &mut Modifiers) -> bool {
    match token {
        "cmd" | "command" | "super" | "meta" | "win" | "⌘" => modifiers.cmd = true,
        "shift" | "⇧" => modifiers.shift = true,
        "alt" | "option" | "opt" | "⌥" => modifiers.alt = true,
        "ctrl" | "control" | "⌃" => modifiers.ctrl = true,
        "fn" | "function" => modifiers.function = true,
        _ => return false,
    }
    true
}

fn parse_key(token: &str) -> Option<Key> {
    let named = match token {
        "return" | "enter" | "kpenter" | "↩" => NamedKey::Return,
        "tab" | "⇥" => NamedKey::Tab,
        "space" | "spacebar" | " " => NamedKey::Space,
        "escape" | "esc" | "⎋" => NamedKey::Escape,
        "delete" | "backspace" | "⌫" => NamedKey::Delete,
        "forwarddelete" | "del" | "⌦" => NamedKey::ForwardDelete,
        "up" | "uparrow" | "arrowup" | "↑" => NamedKey::Up,
        "down" | "downarrow" | "arrowdown" | "↓" => NamedKey::Down,
        "left" | "leftarrow" | "arrowleft" | "←" => NamedKey::Left,
        "right" | "rightarrow" | "arrowright" | "→" => NamedKey::Right,
        "home" => NamedKey::Home,
        "end" => NamedKey::End,
        "pageup" | "pgup" | "prior" => NamedKey::PageUp,
        "pagedown" | "pgdn" | "pgdown" | "next" => NamedKey::PageDown,
        "plus" => return Some(Key::Char('+')),
        "minus" => return Some(Key::Char('-')),
        "comma" => return Some(Key::Char(',')),
        "period" | "dot" => return Some(Key::Char('.')),
        "slash" => return Some(Key::Char('/')),
        _ => {
            if let Some(number) = token.strip_prefix('f') {
                if let Ok(n) = number.parse::<u8>() {
                    if (1..=12).contains(&n) {
                        return Some(Key::Named(NamedKey::F(n)));
                    }
                }
            }
            let mut chars = token.chars();
            let first = chars.next()?;
            if chars.next().is_none() && !first.is_control() {
                return Some(Key::Char(first));
            }
            return None;
        }
    };
    Some(Key::Named(named))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(input: &str) -> KeyCombo {
        KeyCombo::parse(input).unwrap_or_else(|e| panic!("{input:?}: {e}"))
    }

    #[test]
    fn plain_keys() {
        assert_eq!(combo("a").key, Key::Char('a'));
        assert_eq!(combo("A").key, Key::Char('a'));
        assert_eq!(combo("Return").key, Key::Named(NamedKey::Return));
        assert_eq!(combo("Page_Down").key, Key::Named(NamedKey::PageDown));
        assert_eq!(combo("F5").key, Key::Named(NamedKey::F(5)));
        assert_eq!(combo("f").key, Key::Char('f'));
        assert!(combo("a").modifiers.is_empty());
    }

    #[test]
    fn modifiers_in_any_dialect() {
        let parsed = combo("Command+Shift+4");
        assert!(parsed.modifiers.cmd && parsed.modifiers.shift);
        assert_eq!(parsed.key, Key::Char('4'));

        let parsed = combo("super+alt+ctrl+fn+BackSpace");
        assert_eq!(
            parsed.modifiers,
            Modifiers { cmd: true, shift: false, alt: true, ctrl: true, function: true }
        );
        assert_eq!(parsed.key, Key::Named(NamedKey::Delete));
    }

    #[test]
    fn plus_key() {
        assert_eq!(combo("cmd++").key, Key::Char('+'));
        assert_eq!(combo("+").key, Key::Char('+'));
        assert_eq!(combo("cmd+plus").key, Key::Char('+'));
        assert_eq!(combo("cmd+-").key, Key::Char('-'));
    }

    #[test]
    fn space_key() {
        assert_eq!(combo("space").key, Key::Named(NamedKey::Space));
        assert_eq!(combo("cmd+space").key, Key::Named(NamedKey::Space));
    }

    #[test]
    fn errors() {
        assert!(KeyCombo::parse("").is_err());
        assert!(KeyCombo::parse("cmd").is_err());
        assert!(KeyCombo::parse("cmd+shift").is_err());
        assert!(KeyCombo::parse("a+b").is_err());
        assert!(KeyCombo::parse("cmd+notakey").is_err());
        assert!(KeyCombo::parse("f13").is_err());
        assert!(KeyCombo::parse("cmd++c").is_err());
        assert!(KeyCombo::parse(&"a".repeat(100)).is_err());
    }
}
