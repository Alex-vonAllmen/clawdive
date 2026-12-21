//! What the agent may do in an app: the user's list of apps, with a right
//! for each.
//!
//! The user lists the apps the agent may use unasked, each with what it may
//! do there, and the apps it must never use. A line of a list is the app's
//! name, as macOS shows it, or its bundle identifier (`com.apple.Safari`),
//! which stays the same in every language and whatever the app is renamed
//! to. See [`names`]. The rights:
//!
//! * `read`: look around. Clicks, scrolling, keys that move about, and the
//!   shortcuts that find, copy and switch.
//! * `full`: everything, typing and changing included.
//!
//! An action in an app that is not listed, or that needs more than the
//! app's right, is put to the user. [`needed`] says which right an action
//! needs, and it errs towards `full`.
//!
//! What `read` does not promise: a click is counted as looking, because
//! there is no moving about an app without clicks, yet a click can change
//! something, on a checkbox or a button. Buttons whose label says that they
//! send, pay, delete or publish are asked about by another rule
//! ([`crate::control`]); the rest is not caught. `read` keeps the agent from
//! typing and from the keyboard's ways of changing things, not from every
//! change.

use crate::action::Action;
use crate::keys::{Key, KeyCombo, NamedKey};

/// What the agent may do in an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Right {
    /// Look around: click, scroll, move about, find and copy.
    Read,
    /// Everything, typing and changing included.
    Full,
}

impl Right {
    /// Reads a right as the user writes it.
    pub fn parse(text: &str) -> Option<Right> {
        match text.trim().to_ascii_lowercase().as_str() {
            "read" | "look" | "read-only" | "readonly" => Some(Right::Read),
            "full" | "edit" | "write" | "all" => Some(Right::Full),
            _ => None,
        }
    }

    /// The right as it is written in the config file.
    pub fn name(self) -> &'static str {
        match self {
            Right::Read => "read",
            Right::Full => "full",
        }
    }

    /// Whether this right is enough for an action that needs `needed`.
    pub fn covers(self, needed: Right) -> bool {
        self >= needed
    }
}

/// The right a key combination needs. Keys that move about and shortcuts
/// that find, copy, reload and switch between windows and tabs are looking;
/// every other key may enter or change something.
fn key_needs(combo: &KeyCombo) -> Right {
    let m = combo.modifiers;
    let moves = matches!(
        combo.key,
        Key::Named(
            NamedKey::Up
                | NamedKey::Down
                | NamedKey::Left
                | NamedKey::Right
                | NamedKey::Home
                | NamedKey::End
                | NamedKey::PageUp
                | NamedKey::PageDown
                | NamedKey::Tab
        )
    );
    let reads = if m.function || (m.cmd && (m.ctrl || m.alt)) {
        false
    } else if m.cmd {
        moves
            || matches!(
                combo.key,
                Key::Char(
                    'c' | 'f' | 'g' | 'a' | 'l' | 'r' | 'w' | 't' | '[' | ']' | '+' | '=' | '-' | '`' | '0'
                        ..='9'
                )
            )
    } else if m.ctrl {
        !m.alt && matches!(combo.key, Key::Named(NamedKey::Tab))
    } else {
        // Alone, or with Shift or Option, which only change how far the
        // key moves and whether it selects.
        moves || matches!(combo.key, Key::Named(NamedKey::Escape | NamedKey::F(_)))
    };
    if reads {
        Right::Read
    } else {
        Right::Full
    }
}

/// The right an action needs in the app it goes to. `None` for an action
/// that goes to no app: a wait, a question, the end of the task, a command.
pub fn needed(action: &Action) -> Option<Right> {
    match action {
        Action::Click { .. } | Action::Move { .. } | Action::Scroll { .. } | Action::OpenApp { .. } => {
            Some(Right::Read)
        }
        // A drag moves what it takes hold of.
        Action::Drag { .. } | Action::Type { .. } | Action::Fill { .. } => Some(Right::Full),
        Action::Key { keys } => match KeyCombo::parse(keys) {
            Ok(combo) => Some(key_needs(&combo)),
            // A combination that cannot be read is never pressed.
            Err(_) => Some(Right::Read),
        },
        Action::Wait { .. }
        | Action::Ask { .. }
        | Action::Done { .. }
        | Action::Run { .. }
        | Action::UseScreen { .. }
        | Action::Send { .. } => None,
    }
}

/// Where an app stands with the user's lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Listed, with this right.
    Allowed(Right),
    /// On the list of apps the agent must never use.
    Prohibited,
    /// On neither list.
    Unlisted,
}

/// A name as it is compared: lower case, without `.app` at the end.
pub fn plain(name: &str) -> String {
    let name = name.trim().to_lowercase();
    name.strip_suffix(".app").map(str::to_string).unwrap_or(name)
}

/// Whether `entry`, already made [`plain`], stands for the app with this
/// plain name and plain identifier.
fn stands_for(entry: &str, name: &str, id: &str) -> bool {
    !entry.is_empty() && (entry == name || (!id.is_empty() && entry == id))
}

/// Whether `entry`, a line of one of the user's lists, names the app that
/// macOS calls `name` and whose bundle identifier is `id`.
///
/// An entry is the app's name or its identifier, and either is compared
/// without regard to case and without a trailing `.app`. `id` is empty
/// where the desktop cannot tell it, and an entry that is an identifier
/// then matches nothing.
pub fn names(entry: &str, name: &str, id: &str) -> bool {
    stands_for(&plain(entry), &plain(name), &plain(id))
}

/// The user's lists of apps.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    allow: Vec<(String, Right)>,
    prohibited: Vec<String>,
}

impl Rules {
    /// The lists as the user wrote them. An entry is an app's name or its
    /// bundle identifier; both are compared without regard to case, and a
    /// trailing `.app` is ignored. Where two entries of `allow` name one
    /// app, the first decides.
    pub fn new(allow: &[(String, Right)], prohibited: &[String]) -> Rules {
        Rules {
            allow: allow.iter().map(|(name, right)| (plain(name), *right)).collect(),
            prohibited: prohibited.iter().map(|name| plain(name)).collect(),
        }
    }

    /// Whether neither list has an entry.
    pub fn is_empty(&self) -> bool {
        self.allow.is_empty() && self.prohibited.is_empty()
    }

    /// These rules with `more` listed for everything, whatever right they
    /// had. An app on the list of those never used stays there.
    pub fn allowing(&self, more: &[String]) -> Rules {
        // In front of the user's own entries, so that they decide even
        // where the user wrote the same app another way, by identifier.
        let mut allow: Vec<(String, Right)> = more.iter().map(|name| (plain(name), Right::Full)).collect();
        let kept: Vec<(String, Right)> = self
            .allow
            .iter()
            .filter(|(name, _)| !allow.iter().any(|(new, _)| new == name))
            .cloned()
            .collect();
        allow.extend(kept);
        Rules { allow, prohibited: self.prohibited.clone() }
    }

    /// Where the app that macOS calls `name`, with the bundle identifier
    /// `id`, stands. `id` is empty where the desktop cannot tell it. An app
    /// on both lists is prohibited.
    pub fn standing(&self, name: &str, id: &str) -> Standing {
        let (name, id) = (plain(name), plain(id));
        if self.prohibited.iter().any(|entry| stands_for(entry, &name, &id)) {
            return Standing::Prohibited;
        }
        match self.allow.iter().find(|(entry, _)| stands_for(entry, &name, &id)) {
            Some((_, right)) => Standing::Allowed(*right),
            None => Standing::Unlisted,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::{Button, ModelPoint};

    fn key(keys: &str) -> Option<Right> {
        needed(&Action::Key { keys: keys.into() })
    }

    #[test]
    fn looking_needs_read_and_changing_needs_full() {
        let at = ModelPoint { x: 1, y: 2 };
        assert_eq!(needed(&Action::Click { at, button: Button::Left, count: 1 }), Some(Right::Read));
        assert_eq!(needed(&Action::Scroll { at, dx: 0, dy: 3 }), Some(Right::Read));
        assert_eq!(needed(&Action::Move { at }), Some(Right::Read));
        assert_eq!(needed(&Action::OpenApp { app: "Bear".into() }), Some(Right::Read));
        assert_eq!(needed(&Action::Type { text: "x".into() }), Some(Right::Full));
        assert_eq!(needed(&Action::Drag { from: at, to: at }), Some(Right::Full));
        assert_eq!(needed(&Action::Wait { ms: 1 }), None);
        assert_eq!(needed(&Action::Run { program: "fetch".into(), args: Vec::new() }), None);
    }

    #[test]
    fn keys_that_move_about_read_and_keys_that_enter_or_change_do_not() {
        for reading in [
            "down",
            "shift+down",
            "alt+right",
            "pagedown",
            "tab",
            "escape",
            "cmd+c",
            "cmd+f",
            "cmd+g",
            "cmd+shift+g",
            "cmd+a",
            "cmd+l",
            "cmd+r",
            "cmd+w",
            "cmd+t",
            "cmd+[",
            "cmd+2",
            "cmd+down",
            "ctrl+tab",
            "ctrl+shift+tab",
            "f5",
        ] {
            assert_eq!(key(reading), Some(Right::Read), "{reading}");
        }
        for changing in [
            "a",
            "shift+a",
            "space",
            "return",
            "delete",
            "cmd+v",
            "cmd+x",
            "cmd+z",
            "cmd+s",
            "cmd+b",
            "cmd+delete",
            "cmd+return",
            "cmd+alt+c",
            "cmd+ctrl+f",
            "ctrl+a",
            "ctrl+k",
            "alt+delete",
            "fn+down",
        ] {
            assert_eq!(key(changing), Some(Right::Full), "{changing}");
        }
    }

    #[test]
    fn rights_are_read_and_compared() {
        assert_eq!(Right::parse("Read"), Some(Right::Read));
        assert_eq!(Right::parse("edit"), Some(Right::Full));
        assert_eq!(Right::parse("full"), Some(Right::Full));
        assert_eq!(Right::parse("some"), None);
        assert!(Right::Full.covers(Right::Read));
        assert!(Right::Read.covers(Right::Read));
        assert!(!Right::Read.covers(Right::Full));
        assert_eq!(Right::parse(Right::Read.name()), Some(Right::Read));
        assert_eq!(Right::parse(Right::Full.name()), Some(Right::Full));
    }

    #[test]
    fn an_app_stands_where_the_lists_put_it() {
        let rules = Rules::new(
            &[("Safari".to_string(), Right::Full), ("Bear.app".to_string(), Right::Read)],
            &["Messages".to_string(), "bear".to_string()],
        );
        assert_eq!(rules.standing("safari", ""), Standing::Allowed(Right::Full));
        assert_eq!(rules.standing("Safari.app", ""), Standing::Allowed(Right::Full));
        assert_eq!(rules.standing("Notes", ""), Standing::Unlisted);
        assert_eq!(rules.standing("MESSAGES", ""), Standing::Prohibited);
        // On both lists: prohibited.
        assert_eq!(rules.standing("Bear", ""), Standing::Prohibited);
        assert!(!rules.is_empty());
        assert!(Rules::default().is_empty());

        // Listed for everything later: a lesser right is raised, an
        // unlisted app is listed, and a prohibited one stays prohibited.
        let more = Rules::new(&[("Notes".to_string(), Right::Read)], &["Messages".to_string()]).allowing(&[
            "notes".to_string(),
            "Mail".to_string(),
            "Messages".to_string(),
        ]);
        assert_eq!(more.standing("Notes", ""), Standing::Allowed(Right::Full));
        assert_eq!(more.standing("Mail", ""), Standing::Allowed(Right::Full));
        assert_eq!(more.standing("Messages", ""), Standing::Prohibited);
    }

    #[test]
    fn an_entry_can_be_a_bundle_identifier() {
        let rules = Rules::new(
            &[("com.apple.Notes".to_string(), Right::Read), ("dev.example.app".to_string(), Right::Full)],
            &["com.apple.MobileSMS".to_string()],
        );
        // Whatever the app is called on this Mac.
        assert_eq!(rules.standing("Notizen", "com.apple.Notes"), Standing::Allowed(Right::Read));
        assert_eq!(rules.standing("Notes", "COM.APPLE.NOTES"), Standing::Allowed(Right::Read));
        assert_eq!(rules.standing("Nachrichten", "com.apple.MobileSMS"), Standing::Prohibited);
        // An identifier that ends in ".app" is still one identifier.
        assert_eq!(rules.standing("Example", "dev.example.app"), Standing::Allowed(Right::Full));
        // A name alone does not match an identifier, and another app with
        // the listed app's name does not borrow its identifier.
        assert_eq!(rules.standing("Notes", ""), Standing::Unlisted);
        assert_eq!(rules.standing("Messages", "com.example.lookalike"), Standing::Unlisted);
        // A name that is spelt like the identifier is that entry.
        assert_eq!(rules.standing("com.apple.MobileSMS", ""), Standing::Prohibited);

        assert!(names("Safari", "safari.app", ""));
        assert!(names("com.apple.Safari", "Safari", "com.apple.safari"));
        assert!(!names("com.apple.Safari", "Safari", ""));
        assert!(!names("", "", ""));
        assert!(!names(" ", "Safari", ""));

        // An app listed for looking by its identifier, and brought along by
        // a saved task under its name: the task's entry decides.
        let more = rules.allowing(&["Notes".to_string(), "Nachrichten".to_string()]);
        assert_eq!(more.standing("Notes", "com.apple.Notes"), Standing::Allowed(Right::Full));
        assert_eq!(more.standing("Nachrichten", "com.apple.MobileSMS"), Standing::Prohibited);
    }
}
