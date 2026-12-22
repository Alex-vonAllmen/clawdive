//! What an AppleScript reaches for, read from its text before it runs.
//!
//! A script can ask any app for anything, and through System Events it can
//! read the windows of every app at once. Screenshots and outlines leave
//! out the apps the user keeps private; a script that lists "every window
//! of every process" brings their window titles back in. On the first run
//! of that test on a Mac this is what happened: asked to describe the
//! windows on the screen, the model wrote such a script, and the titles of
//! a password manager's and a messenger's windows went to the model.
//!
//! So a script is read first. [`reach`] says which apps it names and
//! whether it also looks at apps it does not name: every process, the app
//! in front, an app held in a variable, or another script it runs. The
//! agent refuses a script that names a private or prohibited app, and,
//! while the user keeps any app private, one that looks at apps it does
//! not name.
//!
//! This reads text, and text can be written to get past a reader. It
//! catches the direct ways, which are the ones a model reaches for by
//! itself. The script is still shown to the user in full and always asked
//! about.

/// What a script reaches for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reach {
    /// The apps and processes it names, as written.
    pub apps: Vec<String>,
    /// Why it may look at an app it does not name, if it may.
    pub unnamed: Option<&'static str>,
    /// It sends keys or clicks to whichever app is in front.
    pub front: bool,
    /// The web addresses written in it.
    pub addresses: Vec<String>,
}

const EVERY_APP: &str = "it goes through processes or applications without naming one";
const HIDDEN: &str = "it runs another script, which cannot be read here";

/// A script with its string literals taken out: the text outside them in
/// lower case, each literal replaced by `"N"` with N its place in the list.
fn without_literals(script: &str, quotes: &[char]) -> (String, Vec<String>) {
    let mut outside = String::new();
    let mut literals = Vec::new();
    let mut characters = script.chars();
    while let Some(character) = characters.next() {
        if !quotes.contains(&character) {
            outside.extend(character.to_lowercase());
            continue;
        }
        let mut literal = String::new();
        while let Some(inner) = characters.next() {
            if inner == '\\' {
                if let Some(escaped) = characters.next() {
                    literal.push(escaped);
                }
            } else if inner == character {
                break;
            } else {
                literal.push(inner);
            }
        }
        outside.push_str(&format!("\"{}\"", literals.len()));
        literals.push(literal);
    }
    (outside, literals)
}

/// The literal that `text` begins with, after spaces, if it begins with one.
fn literal_at<'a>(text: &str, literals: &'a [String]) -> Option<&'a str> {
    let rest = text.trim_start().strip_prefix('"')?;
    let index: usize = rest.split('"').next()?.parse().ok()?;
    literals.get(index).map(String::as_str)
}

fn is_word_boundary(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
}

/// Every place where `word` stands as a word of its own, with what follows it.
fn after_word<'a>(text: &'a str, word: &str) -> Vec<&'a str> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(offset) = text[from..].find(word) {
        let (start, end) = (from + offset, from + offset + word.len());
        let ends = text[end..].chars().next().is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        if is_word_boundary(text, start) && ends {
            found.push(&text[end..]);
        }
        from = end;
    }
    found
}

/// The web addresses among a script's string literals.
fn addresses_in(literals: &[String]) -> Vec<String> {
    literals
        .iter()
        .map(|literal| literal.trim())
        .filter(|literal| literal.starts_with("https://") || literal.starts_with("http://"))
        .map(str::to_string)
        .collect()
}

/// Words that mark a script as one to ask about even in an app the user
/// has listed for everything: it may send, delete, pay, publish, end a
/// session, run something else or reach for a secret. Driven by hand, the
/// same things are asked about by the label of the button. The list errs
/// towards asking.
const CONSEQUENTIAL: &[&str] = &[
    "send",
    "delete",
    "remove",
    "trash",
    "erase",
    "empty",
    "quit",
    "shut down",
    "shutdown",
    "restart",
    "log out",
    "logout",
    "sleep",
    "pay",
    "buy",
    "purchase",
    "order",
    "checkout",
    "post",
    "publish",
    "submit",
    "reply",
    "forward",
    "print",
    "do javascript",
    "do shell script",
    "doshellscript",
    "dojavascript",
    "password",
    "keychain",
    "install",
    "eject",
    "format",
    "move",
    "duplicate",
    "share",
    "export",
    "upload",
    "download",
    "sign",
    "confirm",
    "accept",
    "transfer",
    "book",
];

/// Whether a script holds a word that makes it one to ask about. The whole
/// text is searched, what it says to an app and what is in its literals: a
/// button to click is named in a literal.
pub fn consequential_word(script: &str) -> Option<&'static str> {
    let lower = script.to_lowercase();
    CONSEQUENTIAL.iter().copied().find(|word| {
        lower.match_indices(word).any(|(at, _)| {
            let before = lower[..at].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
            // "send" also in "sends" and "sending"; "post" not in "position".
            let rest = &lower[at + word.len()..];
            let after = rest.chars().next().is_none_or(|c| !c.is_alphanumeric())
                || ["s", "ing", "ed", "d"].iter().any(|ending| {
                    rest.strip_prefix(ending)
                        .is_some_and(|more| more.chars().next().is_none_or(|c| !c.is_alphanumeric()))
                });
            before && after
        })
    })
}

/// Whether a script holds a word that makes it one to ask about.
pub fn is_consequential(script: &str) -> bool {
    consequential_word(script).is_some()
}

fn is_system_events(name: &str) -> bool {
    matches!(name.trim().to_lowercase().as_str(), "system events" | "com.apple.systemevents")
}

/// What an AppleScript, or with `jxa` a script in JavaScript for
/// Automation, reaches for.
pub fn reach(script: &str, jxa: bool) -> Reach {
    let mut reach = Reach::default();
    let name = |reach: &mut Reach, app: &str| {
        let app = app.trim();
        if !app.is_empty() && !is_system_events(app) && !reach.apps.iter().any(|known| known == app) {
            reach.apps.push(app.to_string());
        }
    };
    if jxa {
        let (text, literals) = without_literals(script, &['"', '\'', '`']);
        for rest in after_word(&text, "application") {
            let rest = rest.trim_start();
            // `Application.currentApplication()` is the script itself.
            if rest.starts_with(".currentapplication") {
                continue;
            }
            match rest.strip_prefix('(').and_then(|inner| literal_at(inner, &literals)) {
                Some(app) => name(&mut reach, app),
                None => reach.unnamed = Some(EVERY_APP),
            }
        }
        for word in ["processes", "applicationprocesses"] {
            for rest in after_word(&text, word) {
                let named = rest
                    .strip_prefix(".byname(")
                    .or_else(|| rest.strip_prefix('['))
                    .and_then(|inner| literal_at(inner, &literals));
                match named {
                    Some(app) => name(&mut reach, app),
                    None => reach.unnamed = Some(EVERY_APP),
                }
            }
        }
        if ["runscript", "osascript", "eval("].iter().any(|hidden| text.contains(hidden)) {
            reach.unnamed = Some(HIDDEN);
        }
        reach.front = ["keystroke(", "keycode("].iter().any(|key| text.contains(key));
        reach.addresses = addresses_in(&literals);
        return reach;
    }

    let (text, literals) = without_literals(script, &['"']);
    // Each of these names an app when a literal follows, and reaches for
    // one it does not name otherwise: `every process`, `process 1`,
    // `application appName`, `the frontmost application`.
    for word in ["application", "applications", "process", "processes"] {
        for rest in after_word(&text, word) {
            let rest = rest.trim_start();
            // `application process "Safari"` is read at its second word.
            if word == "application" && (rest.starts_with("process") || rest.starts_with("id ")) {
                if let Some(app) = rest.strip_prefix("id ").and_then(|id| literal_at(id, &literals)) {
                    name(&mut reach, app);
                }
                if rest.starts_with("id ") && literal_at(&rest[3..], &literals).is_none() {
                    reach.unnamed = Some(EVERY_APP);
                }
                continue;
            }
            match literal_at(rest, &literals) {
                Some(app) => name(&mut reach, app),
                None => reach.unnamed = Some(EVERY_APP),
            }
        }
    }
    if ["run script", "load script", "osascript", "run applescript"]
        .iter()
        .any(|hidden| text.contains(hidden))
        || literals.iter().any(|literal| literal.to_lowercase().contains("osascript"))
    {
        reach.unnamed = Some(HIDDEN);
    }
    reach.front = !after_word(&text, "keystroke").is_empty() || text.contains("key code");
    reach.addresses = addresses_in(&literals);
    reach
}

/// `output` with every line taken out that names one of `apps`, and how
/// many lines that was. Names are compared without regard to case.
pub fn without_lines_about(output: &str, apps: &[String]) -> (String, usize) {
    let apps: Vec<String> =
        apps.iter().map(|app| app.trim().to_lowercase()).filter(|app| app.chars().count() >= 3).collect();
    if apps.is_empty() {
        return (output.to_string(), 0);
    }
    let mut kept = 0;
    let lines: Vec<&str> = output
        .lines()
        .map(|line| {
            let lower = line.to_lowercase();
            if apps.iter().any(|app| lower.contains(app.as_str())) {
                kept += 1;
                "[a line about an app the user keeps private, kept on this Mac]"
            } else {
                line
            }
        })
        .collect();
    (lines.join("\n"), kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps(script: &str) -> Vec<String> {
        reach(script, false).apps
    }

    #[test]
    fn the_apps_a_script_names_are_found() {
        assert_eq!(apps("tell application \"Safari\" to get URL of front document"), ["Safari"]);
        assert_eq!(apps("tell application id \"com.apple.MobileSMS\" to activate"), ["com.apple.MobileSMS"]);
        let menu =
            "tell application \"System Events\"\n tell process \"Safari\"\n  click menu item \"Export as \
                    PDF…\" of menu \"File\" of menu bar 1\n end tell\nend tell";
        assert_eq!(reach(menu, false), Reach { apps: vec!["Safari".into()], ..Reach::default() });
        assert_eq!(
            apps("TELL APPLICATION PROCESS \"Notes\" of application \"System Events\" to get windows"),
            ["Notes"]
        );
        // Words inside text are not the script's own.
        let said = reach("display dialog \"every process of every application\"", false);
        assert_eq!(said, Reach::default());
        assert_eq!(reach("return 1 + 1", false), Reach::default());
    }

    #[test]
    fn a_script_that_looks_at_apps_it_does_not_name_is_told_apart() {
        // The script that listed every window on the first run on a Mac.
        let listing = "tell application \"System Events\"\n set out to \"\"\n repeat with p in (every \
                       application process whose visible is true)\n set pn to name of p\n repeat with w in \
                       (every window of p)\n set out to out & pn & \" | \" & (name of w) & linefeed\n end \
                       repeat\n end repeat\n return out\nend tell";
        assert_eq!(reach(listing, false).unnamed, Some(EVERY_APP));
        for script in [
            "tell application \"System Events\" to get name of every process",
            "tell application \"System Events\" to get name of first process whose frontmost is true",
            "tell application \"System Events\" to get windows of process 1",
            "tell application \"Finder\" to get name of processes",
            "set a to \"Mess\" & \"ages\"\ntell application a to get chats",
            "tell application id bundleName to activate",
            "tell (path to frontmost application as text) to activate",
            "get name of every application",
        ] {
            assert_eq!(reach(script, false).unnamed, Some(EVERY_APP), "{script}");
        }
        for script in [
            "run script \"tell application \\\"Messages\\\" to get chats\"",
            "do shell script \"osascript -e 'tell application \\\"Messages\\\" to get chats'\"",
            "set s to load script file \"x.scpt\"",
        ] {
            assert_eq!(reach(script, false).unnamed, Some(HIDDEN), "{script}");
        }
        // Keys go to whichever app is in front.
        assert!(
            reach("tell application \"System Events\" to keystroke \"v\" using command down", false).front
        );
        assert!(reach("tell application \"System Events\" to key code 36", false).front);
        assert!(!reach("tell application \"Safari\" to activate", false).front);
    }

    #[test]
    fn javascript_for_automation_is_read_the_same_way() {
        let named = reach("const s = Application('Safari'); s.documents[0].url()", true);
        assert_eq!(named, Reach { apps: vec!["Safari".into()], ..Reach::default() });
        let own =
            reach("var app = Application.currentApplication(); app.includeStandardAdditions = true", true);
        assert_eq!(own, Reach::default());
        let one = reach("Application(\"System Events\").processes.byName('Notes').windows()", true);
        assert_eq!(one, Reach { apps: vec!["Notes".into()], ..Reach::default() });
        for script in [
            "Application('System Events').processes().map(p => p.name())",
            "Application('System Events').applicationProcesses.whose({visible: true})()",
            "const n = 'Mess' + 'ages'; Application(n).chats()",
        ] {
            assert_eq!(reach(script, true).unnamed, Some(EVERY_APP), "{script}");
        }
        assert_eq!(reach("eval('Application(\"Messages\")')", true).unnamed, Some(HIDDEN));
        assert!(reach("Application('System Events').keystroke('v')", true).front);
    }

    #[test]
    fn addresses_and_words_that_call_for_a_question_are_found() {
        let open = "tell application \"Safari\"\nactivate\nopen location \"https://example.com\"\nend tell";
        assert_eq!(reach(open, false).addresses, ["https://example.com"]);
        assert!(!is_consequential(open));
        assert!(!is_consequential("tell application \"Safari\" to get URL of front document"));
        assert!(!is_consequential("tell application \"Finder\" to get position of window 1"));
        for script in [
            "tell application \"Mail\" to send theMessage",
            "tell application \"Messages\" to send \"hi\" to buddy \"Sam\"",
            "tell application \"Notes\" to delete note 1",
            "tell application \"Safari\" to do JavaScript \"document.forms[0].submit()\" in document 1",
            "tell application \"Finder\" to empty the trash",
            "do shell script \"ls\"",
            "tell application \"System Events\" to tell process \"Mail\" to click button \"Send\" of window 1",
            "tell application \"Safari\" to quit",
            "tell application \"Calendar\" to make new event with properties {summary:\"Sending invites\"}",
        ] {
            assert!(is_consequential(script), "{script}");
        }
    }

    #[test]
    fn lines_about_a_private_app_are_taken_out_of_what_a_script_printed() {
        let printed = "Safari | Subscribe to read\nPasswords | Searching 'All'\nMail | All Inboxes";
        let (text, kept) = without_lines_about(printed, &["passwords".into(), "Signal".into()]);
        assert_eq!(kept, 1);
        assert!(!text.contains("Searching") && text.contains("Safari") && text.contains("Mail"), "{text}");
        assert_eq!(without_lines_about(printed, &[]), (printed.to_string(), 0));
        // A name too short to mean anything is not looked for.
        assert_eq!(without_lines_about(printed, &["a".into()]).1, 0);
    }
}
