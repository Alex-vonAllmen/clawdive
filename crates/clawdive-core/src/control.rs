//! What is under the pointer, and whether pressing it is consequential.
//!
//! A model can click a Send or Delete button without marking the click as
//! consequential. Where the desktop can say what control is at a position
//! (the accessibility interface of the operating system), its role and
//! label are checked here against a list of words, and a match makes the
//! click one that is asked about, whatever the model said.
//!
//! This narrows a gap; it does not close it. A control drawn by the app
//! itself has no label, a label can be in a language this list does not
//! know, and a harmless label can hide a consequential action.

/// A control as the desktop describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Control {
    /// The kind of control, in the desktop's own words (`AXButton` on
    /// macOS). Empty when the desktop could not tell.
    pub role: String,
    /// The text on it, or its accessible description.
    pub label: String,
}

/// A key that presses a control without a click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presses {
    /// Return: the button or link that has the keyboard's focus, and the
    /// default button of a window or dialog wherever the focus is.
    Return,
    /// Space: the button that has the keyboard's focus.
    Space,
}

/// What the keyboard would press, as far as the desktop can tell.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeyTargets {
    /// The element that has the keyboard's focus.
    pub focused: Option<Control>,
    /// The default button of the window that has the focus: the one drawn
    /// highlighted, which Return presses.
    pub default_button: Option<Control>,
}

impl KeyTargets {
    /// The controls that `key` would press: the focused one if it is
    /// something that can be pressed, and for Return the default button.
    /// A text field that has the focus is not pressed by either key.
    pub fn pressed_by(&self, key: Presses) -> Vec<&Control> {
        let focused = self.focused.as_ref().filter(|control| control.is_pressable());
        let default_button = match key {
            Presses::Return => self.default_button.as_ref(),
            Presses::Space => None,
        };
        focused.into_iter().chain(default_button).collect()
    }
}

/// The longest label that is looked at or shown, in characters.
pub const MAX_LABEL_CHARS: usize = 200;

/// A label of up to this many words is searched whole; a longer one, such
/// as a link that is a sentence, only at its start.
const SHORT_LABEL_WORDS: usize = 4;

/// Words that mark a control as consequential wherever they stand in a
/// short label: "Send", "Send message", "Nachricht senden", "Pay now".
const ANYWHERE: &[&str] = &[
    // English
    "send",
    "delete",
    "remove",
    "erase",
    "pay",
    "buy",
    "purchase",
    "submit",
    "publish",
    "uninstall",
    "discard",
    "donate",
    "place order",
    "place your order",
    "empty trash",
    "move to trash",
    // The same in British English, where the Trash is the Bin.
    "empty bin",
    "move to bin",
    // German
    "senden",
    "absenden",
    "abschicken",
    "löschen",
    "entfernen",
    "bezahlen",
    "zahlen",
    "kaufen",
    "bestellen",
    "buchen",
    "veröffentlichen",
    "überweisen",
    "verwerfen",
    "deinstallieren",
    "spenden",
    "papierkorb entleeren",
    // French, Italian, Spanish
    "envoyer",
    "supprimer",
    "payer",
    "acheter",
    "publier",
    "invia",
    "elimina",
    "paga",
    "acquista",
    "pubblica",
    "enviar",
    "eliminar",
    "borrar",
    "pagar",
    "comprar",
    "publicar",
];

/// Words that count only as the first word of a label, because elsewhere
/// they are usually a noun: "Post" and "Order now", but not "View post" or
/// "Sort order".
const AT_THE_START: &[&str] = &[
    "post",
    "tweet",
    "comment",
    "order",
    "book",
    "transfer",
    "confirm",
    "merge",
    "reset",
    "trash",
    "bin",
    "posten",
    "kommentieren",
    "bestätigen",
    "zurücksetzen",
];

/// The words of a text, lowercased, without punctuation or symbols.
fn words(text: &str) -> Vec<String> {
    text.chars()
        .take(MAX_LABEL_CHARS)
        .collect::<String>()
        .to_lowercase()
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

/// Whether `phrase` stands in `label` at `start`.
fn stands_at(label: &[String], phrase: &[String], start: usize) -> bool {
    !phrase.is_empty() && label.len() >= start + phrase.len() && label[start..start + phrase.len()] == *phrase
}

/// Whether `phrase` stands anywhere in a short label, or at the start of
/// a long one.
fn found(label: &[String], phrase: &[String]) -> bool {
    if label.len() <= SHORT_LABEL_WORDS {
        (0..label.len()).any(|start| stands_at(label, phrase, start))
    } else {
        stands_at(label, phrase, 0)
    }
}

impl Control {
    /// The role in a plain form: lowercase, without the `AX` that macOS puts
    /// in front and without spaces.
    fn plain_role(&self) -> String {
        let role: String =
            self.role.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
        role.strip_prefix("ax").map(str::to_string).unwrap_or(role)
    }

    /// Whether this is a control that does something when pressed. A text
    /// field that happens to contain "send" is not; a control the desktop
    /// could not name is taken to be one, which errs towards asking.
    pub fn is_pressable(&self) -> bool {
        matches!(
            self.plain_role().as_str(),
            "" | "button" | "link" | "hyperlink" | "menuitem" | "splitbutton" | "defaultbutton"
        )
    }

    /// The word or phrase in the label that marks this control as one that
    /// sends, pays, deletes or publishes, if there is one. `extra` holds
    /// the user's own words, which count wherever they stand.
    pub fn consequential_word(&self, extra: &[String]) -> Option<String> {
        if !self.is_pressable() {
            return None;
        }
        let label = words(&self.label);
        let anywhere = ANYWHERE.iter().map(|word| (*word).to_string()).chain(extra.iter().cloned());
        for entry in anywhere {
            if found(&label, &words(&entry)) {
                return Some(entry);
            }
        }
        AT_THE_START
            .iter()
            .find(|entry| stands_at(&label, &words(entry), 0))
            .map(|entry| (*entry).to_string())
    }

    /// The control in words for the user: `the button "Send"`.
    pub fn describe(&self) -> String {
        let kind = match self.plain_role().as_str() {
            "button" | "splitbutton" | "defaultbutton" => "button",
            "link" | "hyperlink" => "link",
            "menuitem" => "menu item",
            _ => "control",
        };
        let mut label: String = self.label.split_whitespace().collect::<Vec<_>>().join(" ");
        if label.chars().count() > 80 {
            label = label.chars().take(80).collect::<String>() + "…";
        }
        format!("the {kind} \"{label}\"")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn control(role: &str, label: &str) -> Control {
        Control { role: role.into(), label: label.into() }
    }

    fn word(role: &str, label: &str) -> Option<String> {
        control(role, label).consequential_word(&[])
    }

    #[test]
    fn buttons_that_send_pay_or_delete_are_recognised() {
        for label in [
            "Send",
            "send",
            "SEND",
            "Send message",
            "Send Reply",
            "  Send…",
            "✉ Send",
            "Delete",
            "Delete draft",
            "Delete…",
            "Pay now",
            "Confirm and pay",
            "Buy now",
            "Place order",
            "Place your order",
            "Submit",
            "Publish",
            "Move to Trash",
            "Empty Trash",
            "Nachricht senden",
            "Jetzt kaufen",
            "Zahlungspflichtig bestellen",
            "Konto löschen",
            "LÖSCHEN",
            "Envoyer",
            "Post",
            "Comment",
            "Merge pull request",
            "Order now",
            "Confirm",
        ] {
            assert!(word("AXButton", label).is_some(), "{label:?} should be asked about");
        }
    }

    #[test]
    fn ordinary_buttons_and_nouns_are_not() {
        for label in [
            "",
            "Cancel",
            "OK",
            "Next",
            "Save",
            "Open",
            "Search",
            "Reply",
            "New Message",
            "Sender",
            "Resend code later today maybe",
            "View post",
            "Sort order",
            "Address Book",
            "View comments",
            "Unsent",
            "Payment methods",
            "Buyer protection",
            "Abbrechen",
            "Weiter",
        ] {
            assert_eq!(word("AXButton", label), None, "{label:?} should not be asked about");
        }
    }

    #[test]
    fn a_long_label_counts_only_by_its_first_word() {
        // A link that is a sentence.
        assert_eq!(word("AXLink", "How to delete your account in three steps"), None);
        assert_eq!(word("AXLink", "Read about the ways you can pay us"), None);
        assert!(word("AXLink", "Delete your account and all of its data").is_some());
        // Four words are still searched whole.
        assert!(word("AXLink", "Go ahead and delete").is_some());
    }

    #[test]
    fn only_controls_that_can_be_pressed_count() {
        // Text that mentions sending is not a button.
        for role in ["AXTextField", "AXTextArea", "AXStaticText", "AXWebArea", "AXGroup", "AXCheckBox"] {
            assert_eq!(word(role, "Send"), None, "{role}");
        }
        for role in ["AXButton", "button", "Button", "AXLink", "Hyperlink", "AXMenuItem", "menu item", ""] {
            assert!(word(role, "Send").is_some(), "{role:?}");
        }
    }

    #[test]
    fn the_users_own_words_count_wherever_they_stand() {
        let extra = vec!["Check out".to_string(), "freigeben".to_string()];
        let found = |label: &str| control("AXButton", label).consequential_word(&extra);
        assert_eq!(found("Proceed to check out"), Some("Check out".into()));
        assert_eq!(found("Zahlung freigeben"), Some("freigeben".into()));
        assert_eq!(found("Checkout"), None);
        assert_eq!(control("AXButton", "Check out").consequential_word(&[]), None);
        // An empty word matches nothing.
        assert_eq!(control("AXButton", "Next").consequential_word(&[String::new(), "…".into()]), None);
    }

    #[test]
    fn a_control_is_described_for_the_prompt() {
        assert_eq!(control("AXButton", "Send").describe(), "the button \"Send\"");
        assert_eq!(control("AXLink", " Delete\n account ").describe(), "the link \"Delete account\"");
        assert_eq!(control("AXMenuItem", "Empty Trash").describe(), "the menu item \"Empty Trash\"");
        assert_eq!(control("", "Pay").describe(), "the control \"Pay\"");
        let long = control("AXButton", &"x".repeat(300)).describe();
        assert_eq!(long.chars().count(), "the button \"\"".chars().count() + 81);
    }

    #[test]
    fn a_very_long_label_is_cut_before_it_is_searched() {
        let label = format!("{} send", "word ".repeat(100));
        assert_eq!(word("AXButton", &label), None);
    }

    #[test]
    fn return_presses_the_default_button_and_space_only_what_has_the_focus() {
        let control = |role: &str, label: &str| Control { role: role.into(), label: label.into() };
        let targets = KeyTargets {
            focused: Some(control("AXTextField", "Send to")),
            default_button: Some(control("AXButton", "Delete")),
        };
        // A text field is pressed by neither key, whatever it is called.
        assert_eq!(targets.pressed_by(Presses::Return), vec![&control("AXButton", "Delete")]);
        assert!(targets.pressed_by(Presses::Space).is_empty());
        // A button with the focus is pressed by both.
        let targets = KeyTargets { focused: Some(control("AXButton", "Send")), default_button: None };
        assert_eq!(targets.pressed_by(Presses::Return), vec![&control("AXButton", "Send")]);
        assert_eq!(targets.pressed_by(Presses::Space), vec![&control("AXButton", "Send")]);
        assert!(KeyTargets::default().pressed_by(Presses::Return).is_empty());
    }

    #[test]
    fn the_bin_is_the_trash_in_british_english() {
        let button = |label: &str| Control { role: "AXButton".into(), label: label.into() };
        for label in ["Empty Bin", "Empty Bin…", "Move to Bin", "Bin"] {
            assert!(button(label).consequential_word(&[]).is_some(), "{label}");
        }
        // A word that only begins the same way is another word.
        for label in ["Binary", "Combine", "Robin"] {
            assert!(button(label).consequential_word(&[]).is_none(), "{label}");
        }
    }
}
