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
        | Action::Save { .. }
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
/// plain name and plain identifier: it is one of the two, letter for
/// letter. An empty entry stands for no app, and an app whose identifier
/// is not known is not found by an empty one.
pub fn stands_for(entry: &[u8], name: &[u8], id: &[u8]) -> bool {
    !entry.is_empty() && (entry == name || (!id.is_empty() && entry == id))
}

/// Where an app stands, from what its two lists say: whether an entry of
/// the list of apps never used stands for it, and the right of the first
/// entry of the other list that does. An app on both is prohibited.
pub fn standing_of(prohibited: bool, allowed: Option<Right>) -> Standing {
    match (prohibited, allowed) {
        (true, _) => Standing::Prohibited,
        (false, Some(right)) => Standing::Allowed(right),
        (false, None) => Standing::Unlisted,
    }
}

/// Why an app is not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// It is on the user's list of apps never used.
    Prohibited,
    /// The user said no to this use of it during this task.
    Declined,
    /// Nobody is asked in this run, and this would have to be asked.
    Confined,
    /// It is on no list, and only listed apps may be used.
    NotListed,
}

/// What the lists and this task's answers come to for one use of an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// It may go ahead without a question.
    Free,
    /// The user is to be asked for `needs`. `listed` is the right the
    /// user's list gives the app, if it gives one.
    Ask {
        /// The right asked for.
        needs: Right,
        /// The right the app is listed with.
        listed: Option<Right>,
    },
    /// It must not happen.
    Refuse(Refused),
}

/// Everything that decides whether an app may be used for an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Use {
    /// Where the app stands with the user's lists.
    pub standing: Standing,
    /// The right the action needs.
    pub needs: Right,
    /// The least right the user said no to for this app during this task.
    pub declined: Option<Right>,
    /// The most the user said yes to for this app during this task.
    pub granted: Option<Right>,
    /// What happens with an app that is on no list.
    pub unlisted: crate::sites::Unlisted,
    /// Nobody is asked in this run: what would be asked about is refused.
    pub confined: bool,
}

/// The right that is asked for, and that this task's answers are held
/// to. An app on no list is asked about once, as a whole, so a yes covers
/// everything in it and a no keeps the agent out of it; looking and
/// changing are told apart only for an app the user listed for looking.
pub fn asked_for(standing: Standing, needs: Right) -> Right {
    match standing {
        Standing::Allowed(_) => needs,
        Standing::Unlisted | Standing::Prohibited => Right::Full,
    }
}

/// Decides one use of an app.
///
/// An app on the list of those never used is refused, whatever else
/// holds. One whose listed right covers the action is used. Otherwise this
/// task's answers come first, a no before a yes: a no to looking covers
/// changing, a yes to changing covers looking. Then, in a run in which
/// nobody is asked, it is refused. What goes beyond a right the user gave
/// is always theirs to decide; for an app on no list the setting decides.
pub fn verdict(of: Use) -> Verdict {
    let listed = match of.standing {
        Standing::Prohibited => return Verdict::Refuse(Refused::Prohibited),
        Standing::Allowed(right) if right.covers(of.needs) => return Verdict::Free,
        Standing::Allowed(right) => Some(right),
        Standing::Unlisted => None,
    };
    let needs = asked_for(of.standing, of.needs);
    if of.declined.is_some_and(|declined| needs.covers(declined)) {
        return Verdict::Refuse(Refused::Declined);
    }
    if of.granted.is_some_and(|granted| granted.covers(needs)) {
        return Verdict::Free;
    }
    if of.confined {
        return Verdict::Refuse(Refused::Confined);
    }
    match (listed, of.unlisted) {
        (Some(_), _) | (None, crate::sites::Unlisted::Ask) => Verdict::Ask { needs, listed },
        (None, crate::sites::Unlisted::Allow) => Verdict::Free,
        (None, crate::sites::Unlisted::Block) => Verdict::Refuse(Refused::NotListed),
    }
}

/// Whether `entry`, a line of one of the user's lists, names the app that
/// macOS calls `name` and whose bundle identifier is `id`.
///
/// An entry is the app's name or its identifier, and either is compared
/// without regard to case and without a trailing `.app`. `id` is empty
/// where the desktop cannot tell it, and an entry that is an identifier
/// then matches nothing.
pub fn names(entry: &str, name: &str, id: &str) -> bool {
    stands_for(plain(entry).as_bytes(), plain(name).as_bytes(), plain(id).as_bytes())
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
        let fits = |entry: &String| stands_for(entry.as_bytes(), name.as_bytes(), id.as_bytes());
        let prohibited = self.prohibited.iter().any(fits);
        let allowed = self.allow.iter().find(|(entry, _)| fits(entry)).map(|(_, right)| *right);
        standing_of(prohibited, allowed)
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

    #[test]
    fn the_verdict_on_an_app_follows_the_list_then_the_answers_then_the_setting() {
        use crate::sites::Unlisted;
        let of = |standing, needs, declined, granted, unlisted, confined| {
            verdict(Use { standing, needs, declined, granted, unlisted, confined })
        };
        let (read, full) = (Right::Read, Right::Full);
        // The never list holds against everything, the other list too.
        assert_eq!(standing_of(true, Some(full)), Standing::Prohibited);
        assert_eq!(
            of(Standing::Prohibited, read, None, Some(full), Unlisted::Allow, false),
            Verdict::Refuse(Refused::Prohibited)
        );
        // Listed for looking: looking is free, changing is asked about,
        // and a yes to looking does not cover it.
        let listed = Standing::Allowed(read);
        assert_eq!(of(listed, read, None, None, Unlisted::Block, true), Verdict::Free);
        assert_eq!(
            of(listed, full, None, Some(read), Unlisted::Allow, false),
            Verdict::Ask { needs: full, listed: Some(read) }
        );
        assert_eq!(of(listed, full, None, Some(full), Unlisted::Ask, false), Verdict::Free);
        // On no list, an app is asked about as a whole.
        assert_eq!(
            of(Standing::Unlisted, read, None, None, Unlisted::Ask, false),
            Verdict::Ask { needs: full, listed: None }
        );
        assert_eq!(
            of(Standing::Unlisted, read, Some(full), None, Unlisted::Allow, false),
            Verdict::Refuse(Refused::Declined)
        );
        assert_eq!(
            of(Standing::Unlisted, read, None, None, Unlisted::Ask, true),
            Verdict::Refuse(Refused::Confined)
        );
        assert_eq!(
            of(Standing::Unlisted, read, None, None, Unlisted::Block, false),
            Verdict::Refuse(Refused::NotListed)
        );
    }
}
