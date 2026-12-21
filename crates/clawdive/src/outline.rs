//! A window as text: its buttons, fields and words, for a model to work
//! from without a screenshot.
//!
//! The accessibility interface of macOS describes a window as a tree of
//! elements. Written out as an outline, that tree tells a model most of
//! what a screenshot would, in words: which buttons there are and what
//! they are called, what a field holds, what the text says. Each thing
//! that can be used gets a short name, such as `e12`, and the model acts
//! on it by that name. The engine knows where `e12` is and clicks there.
//!
//! What this is good for: no picture leaves the Mac, only the window in
//! front is described and not the rest of the screen, a model that cannot
//! see pictures can do the work, and nobody has to guess at pixel
//! positions.
//!
//! What it leaves out: everything an app draws without saying what it is.
//! A picture, a chart, a canvas, a game, and the windows of apps that do
//! not describe themselves show up as nothing or as an unnamed box. The
//! stage that works from the outline hands over to the screenshot stage
//! when that is in the way.
//!
//! The outline is made from what the desktop reports and is not trusted
//! further than a screenshot is: what a field holds is checked for secrets
//! before it is passed on, and a field that hides what is typed has its
//! value left out altogether.

use crate::desktop::{Area, WindowTree};
use crate::privacy::Redactor;
use clawdive_core::geometry::ScreenPoint;

/// The most lines an outline has.
pub const MAX_LINES: usize = 400;
/// The most characters an outline has.
pub const MAX_CHARS: usize = 16_000;
/// The most characters of a label or of a piece of text that are shown.
const MAX_TEXT: usize = 160;
/// How deep the indentation goes.
const MAX_INDENT: u32 = 8;

/// Something in the outline that can be acted on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Its name in the outline: `e12`.
    pub name: String,
    /// The middle of it, on the screen.
    pub at: ScreenPoint,
    /// What it is, in the outline's word: `button`.
    pub kind: &'static str,
    /// What it is called.
    pub label: String,
}

/// A window written out for a model.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Outline {
    /// The text.
    pub text: String,
    /// The things in it that can be acted on.
    pub targets: Vec<Target>,
}

/// What an element is called in the outline, and whether it can be acted
/// on. `None` for an element that is only a container.
fn kind(role: &str, secure: bool) -> Option<(&'static str, bool)> {
    Some(match role {
        "AXButton" | "AXMenuButton" | "AXDisclosureTriangle" | "AXToolbarButton" => ("button", true),
        "AXLink" => ("link", true),
        "AXTextField" | "AXTextArea" | "AXSearchField" | "AXComboBox" if secure => ("password field", true),
        "AXSecureTextField" => ("password field", true),
        "AXTextField" | "AXSearchField" | "AXComboBox" => ("field", true),
        "AXTextArea" => ("text area", true),
        "AXCheckBox" | "AXSwitch" => ("checkbox", true),
        "AXRadioButton" => ("option", true),
        "AXPopUpButton" => ("pop-up menu", true),
        "AXMenuItem" | "AXMenuBarItem" => ("menu item", true),
        "AXTab" => ("tab", true),
        "AXSlider" | "AXIncrementor" | "AXStepper" => ("slider", true),
        "AXRow" | "AXCell" | "AXOutlineRow" => ("row", true),
        "AXImage" => ("image", true),
        "AXStaticText" => ("text", false),
        "AXHeading" => ("heading", false),
        _ => return None,
    })
}

/// A label or a piece of text on one line, cut to a readable length.
fn shown(text: &str) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= MAX_TEXT {
        return one_line;
    }
    let mut cut: String = one_line.chars().take(MAX_TEXT).collect();
    cut.push('…');
    cut
}

fn middle(area: Area) -> ScreenPoint {
    let x = area.x + i64::from(area.w) / 2;
    let y = area.y + i64::from(area.h) / 2;
    ScreenPoint { x: x.clamp(0, i64::from(u32::MAX)) as u32, y: y.clamp(0, i64::from(u32::MAX)) as u32 }
}

impl Outline {
    /// Writes `tree` out. What a field holds and what the text says go
    /// through `redactor` first, as a tool's output does.
    pub fn of(tree: &WindowTree, redactor: &Redactor) -> Outline {
        let mut lines: Vec<String> = Vec::new();
        let mut targets: Vec<Target> = Vec::new();
        let mut left_out = 0usize;
        let mut chars = 0usize;
        // An element that is only a container is not shown, and what it
        // holds moves up a level: `shift` is how far, at each depth.
        let mut hidden_above: Vec<bool> = Vec::new();
        // The label of the element that was shown last at each depth, so
        // that the words inside a button are not repeated under it.
        let mut last_label = String::new();
        for element in &tree.elements {
            let depth = element.depth as usize;
            hidden_above.truncate(depth);
            // A field that hides what is typed, by its mark or by its kind.
            let secure = element.secure || element.role == "AXSecureTextField";
            let label = shown(&redactor.redact(&element.label).text);
            let value = if secure { String::new() } else { shown(&redactor.redact(&element.value).text) };
            let Some((word, usable)) = kind(&element.role, secure) else {
                // A container with a name is worth a line of its own.
                let named = !label.is_empty()
                    && matches!(
                        element.role.as_str(),
                        "AXGroup"
                            | "AXWebArea"
                            | "AXToolbar"
                            | "AXTabGroup"
                            | "AXList"
                            | "AXTable"
                            | "AXOutline"
                            | "AXScrollArea"
                            | "AXSheet"
                            | "AXDialog"
                    );
                if named {
                    let indent = hidden_above.iter().filter(|hidden| !**hidden).count() as u32;
                    lines.push(format!("{}{label}:", "  ".repeat(indent.min(MAX_INDENT) as usize)));
                    hidden_above.push(false);
                } else {
                    hidden_above.push(true);
                }
                continue;
            };
            // Text that only repeats what was just said: the words inside
            // a button, a link's own text.
            let said = if label.is_empty() { &value } else { &label };
            if !usable && (said.is_empty() || *said == last_label) {
                hidden_above.push(true);
                continue;
            }
            // A row or an image with no name says nothing by itself.
            if matches!(word, "row" | "image") && label.is_empty() && value.is_empty() {
                hidden_above.push(true);
                continue;
            }
            let indent = hidden_above.iter().filter(|hidden| !**hidden).count() as u32;
            hidden_above.push(false);
            let mut line = "  ".repeat(indent.min(MAX_INDENT) as usize);
            // Usable, and somewhere a click can reach it.
            let place = element.area.filter(|area| area.w > 0 && area.h > 0);
            if usable {
                if let Some(area) = place {
                    let name = format!("e{}", targets.len() + 1);
                    line.push_str(&format!("[{name}] "));
                    targets.push(Target { name, at: middle(area), kind: word, label: label.clone() });
                }
            }
            line.push_str(word);
            if !label.is_empty() {
                line.push_str(&format!(" {label:?}"));
            }
            if !value.is_empty() && value != label {
                if usable {
                    line.push_str(&format!(" = {value:?}"));
                } else if label.is_empty() {
                    line.push_str(&format!(" {value:?}"));
                }
            }
            if element.focused {
                line.push_str(" (has the keyboard's focus)");
            }
            if usable && !element.enabled {
                line.push_str(" (switched off)");
            }
            last_label = said.clone();
            if lines.len() >= MAX_LINES || chars + line.len() > MAX_CHARS {
                // What does not fit is counted, and not named either.
                left_out += 1;
                if usable && place.is_some() {
                    targets.pop();
                }
                continue;
            }
            chars += line.len() + 1;
            lines.push(line);
        }
        let mut text = format!(
            "The window in front: {}{}\n",
            if tree.app.is_empty() { "an app" } else { &tree.app },
            if tree.window.is_empty() { String::new() } else { format!(", {:?}", shown(&tree.window)) }
        );
        if lines.is_empty() {
            text.push_str("(Nothing in it is described.)\n");
        }
        for line in &lines {
            text.push_str(line);
            text.push('\n');
        }
        if left_out > 0 || tree.cut {
            text.push_str(
                "(The window holds more than is listed here. Scroll, or narrow it down with the app's own \
                 search, to get at the rest.)\n",
            );
        }
        Outline { text, targets }
    }

    /// The thing with this name, if the outline has one.
    pub fn target(&self, name: &str) -> Option<&Target> {
        let name = name.trim().trim_matches(['[', ']']).to_ascii_lowercase();
        self.targets.iter().find(|target| target.name == name)
    }

    /// Whether the outline gives a model something to work with: at least
    /// a few things it can act on, or some text to read.
    pub fn is_usable(&self) -> bool {
        self.targets.len() >= 2 || self.text.lines().count() >= 6
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PrivacyConfig;
    use crate::desktop::Element;

    fn element(depth: u32, role: &str, label: &str, value: &str, at: Option<(i64, i64)>) -> Element {
        Element {
            depth,
            role: role.into(),
            label: label.into(),
            value: value.into(),
            area: at.map(|(x, y)| Area { x, y, w: 100, h: 20 }),
            enabled: true,
            ..Element::default()
        }
    }

    fn redactor() -> Redactor {
        Redactor::new(&PrivacyConfig::default()).unwrap()
    }

    fn compose() -> WindowTree {
        WindowTree {
            app: "Mail".into(),
            id: String::new(),
            window: "New Message".into(),
            elements: vec![
                element(0, "AXToolbar", "", "", None),
                element(1, "AXButton", "Send", "", Some((80, 96))),
                element(2, "AXStaticText", "", "Send", Some((85, 100))),
                element(1, "AXButton", "Attach", "", Some((150, 96))),
                element(0, "AXGroup", "", "", None),
                element(1, "AXStaticText", "", "To:", Some((90, 160))),
                element(1, "AXTextField", "To", "sam@example.com", Some((180, 154))),
                Element { focused: true, ..element(1, "AXTextField", "Subject", "", Some((180, 198))) },
                element(1, "AXTextArea", "Message", "Hello Sam,\nhere are   the numbers.", Some((80, 250))),
                element(0, "AXGroup", "Signature", "", None),
                element(1, "AXCheckBox", "Sign this message", "1", Some((90, 700))),
                Element { enabled: false, ..element(1, "AXButton", "Encrypt", "", Some((300, 700))) },
            ],
            cut: false,
        }
    }

    #[test]
    fn a_window_is_written_out_with_a_name_for_everything_that_can_be_used() {
        let outline = Outline::of(&compose(), &redactor());
        assert_eq!(
            outline.text,
            "The window in front: Mail, \"New Message\"\n\
             [e1] button \"Send\"\n\
             [e2] button \"Attach\"\n\
             text \"To:\"\n\
             [e3] field \"To\" = \"sam@example.com\"\n\
             [e4] field \"Subject\" (has the keyboard's focus)\n\
             [e5] text area \"Message\" = \"Hello Sam, here are the numbers.\"\n\
             Signature:\n\
             \x20 [e6] checkbox \"Sign this message\" = \"1\"\n\
             \x20 [e7] button \"Encrypt\" (switched off)\n"
        );
        // A name leads to the middle of the element.
        let send = outline.target("e1").unwrap();
        assert_eq!(
            (send.at, send.kind, send.label.as_str()),
            (ScreenPoint { x: 130, y: 106 }, "button", "Send")
        );
        assert_eq!(outline.target(" [E4] ").map(|target| target.label.as_str()), Some("Subject"));
        assert_eq!(outline.target("e8"), None);
        assert_eq!(outline.target("send"), None);
        assert!(outline.is_usable());
    }

    #[test]
    fn what_is_secret_is_not_written_out() {
        let token = format!("ghp_{}", "a1B2".repeat(9));
        let tree = WindowTree {
            app: "Safari".into(),
            id: String::new(),
            window: "Sign in".into(),
            elements: vec![
                element(0, "AXTextField", "User name", "alex", Some((10, 10))),
                // A field that hides what is typed: its value is never shown,
                // whatever the desktop reported for it.
                Element {
                    secure: true,
                    ..element(0, "AXTextField", "Password", "hunter2-typed", Some((10, 40)))
                },
                element(0, "AXSecureTextField", "Repeat password", "hunter2-typed", Some((10, 70))),
                // A token in a visible field and in running text: blanked by shape.
                element(0, "AXTextField", "API token", &token, Some((10, 100))),
                element(0, "AXStaticText", "", &format!("Your token is {token}"), Some((10, 130))),
            ],
            cut: false,
        };
        let mut redactor = redactor();
        redactor.also_blank(&crate::credentials::Secret::new("correct horse"));
        let mut with_filled = tree.clone();
        with_filled.elements.push(element(0, "AXStaticText", "", "You typed correct horse", Some((10, 160))));
        let outline = Outline::of(&with_filled, &redactor);
        assert!(outline.text.contains("[e2] password field \"Password\"\n"), "{}", outline.text);
        assert!(outline.text.contains("[e3] password field \"Repeat password\"\n"), "{}", outline.text);
        for secret in ["hunter2", "ghp_", "correct horse"] {
            assert!(!outline.text.contains(secret), "{secret} in {}", outline.text);
        }
        assert!(outline.text.contains("[withheld: GitHub token]"), "{}", outline.text);
        assert!(outline.text.contains("[withheld: stored credential]"), "{}", outline.text);
    }

    #[test]
    fn a_long_window_is_cut_and_says_so_and_an_empty_one_is_no_use() {
        let many: Vec<Element> = (0..MAX_LINES as i64 + 50)
            .map(|row| element(0, "AXButton", &format!("Button {row}"), "", Some((10, row * 20))))
            .collect();
        let outline = Outline::of(&WindowTree { elements: many, ..WindowTree::default() }, &redactor());
        assert_eq!(outline.targets.len(), MAX_LINES);
        assert!(
            outline.text.ends_with("to get at the rest.)\n"),
            "{}",
            &outline.text[outline.text.len() - 200..]
        );
        // Nothing has a name that is not also in the text.
        assert!(
            outline.text.contains(&format!("[e{MAX_LINES}] "))
                && !outline.text.contains(&format!("[e{}] ", MAX_LINES + 1))
        );

        // What the desktop itself cut short is said too.
        let cut = Outline::of(&WindowTree { cut: true, ..compose() }, &redactor());
        assert!(cut.text.ends_with("to get at the rest.)\n"));

        // A window that describes nothing, or only containers.
        let empty = Outline::of(&WindowTree { app: "Game".into(), ..WindowTree::default() }, &redactor());
        assert_eq!(empty.text, "The window in front: Game\n(Nothing in it is described.)\n");
        assert!(!empty.is_usable());
        let boxes = WindowTree {
            elements: vec![element(0, "AXGroup", "", "", None), element(1, "AXUnknown", "", "", None)],
            ..WindowTree::default()
        };
        assert!(!Outline::of(&boxes, &redactor()).is_usable());
        // An element with no place on the screen is shown and cannot be acted on.
        let placeless =
            WindowTree { elements: vec![element(0, "AXButton", "Ghost", "", None)], ..WindowTree::default() };
        let outline = Outline::of(&placeless, &redactor());
        assert!(outline.text.contains("button \"Ghost\"") && outline.targets.is_empty());
    }
}
