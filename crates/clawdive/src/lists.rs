//! The user's lists of web sites and apps, and what the user has answered
//! about the rest during this task.
//!
//! The lists themselves and the matching are in [`clawdive_core::sites`]
//! and [`clawdive_core::apps`]. This module adds what one task needs on
//! top: the setting for what is on no list, and a memory of the user's
//! answers, so that a site or an app is asked about once per task. A yes
//! holds until the task ends. So does a no: what the user declined is then
//! refused without a further question.

use crate::config::{Config, Unlisted};
use anyhow::Result;
use clawdive_core::action::OffApp;
use clawdive_core::apps::{self, Right};
use clawdive_core::sites::{self, Place};

/// What the lists say about one use of a site or an app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ruling<Asked> {
    /// It may go ahead without a question.
    Free,
    /// The user is to be asked, about this.
    Ask(Asked),
    /// It must not happen. The text says why, in words for the model.
    Refuse(String),
}

/// Browsers, by the name macOS shows for them and by bundle identifier,
/// lower case. Text without `https://` in front is taken for an address
/// only when it is typed into one of these.
const BROWSERS: &[&str] = &[
    "safari",
    "safari technology preview",
    "google chrome",
    "chrome",
    "chromium",
    "firefox",
    "arc",
    "dia",
    "microsoft edge",
    "brave browser",
    "opera",
    "vivaldi",
    "orion",
    "duckduckgo",
    "zen",
    "zen browser",
    "comet",
    "chatgpt atlas",
    "com.apple.safari",
    "com.apple.safaritechnologypreview",
    "com.google.chrome",
    "org.chromium.chromium",
    "org.mozilla.firefox",
    "company.thebrowser.browser",
    "company.thebrowser.dia",
    "com.microsoft.edgemac",
    "com.brave.browser",
    "com.operasoftware.opera",
    "com.vivaldi.vivaldi",
    "com.kagi.kagimacos",
    "com.duckduckgo.macos.browser",
    "app.zen-browser.zen",
];

/// Whether `app`, a name or a bundle identifier, is a web browser.
pub fn is_browser(app: &str) -> bool {
    BROWSERS.contains(&apps::plain(app).as_str())
}

/// Apps in which pasted text is run line by line: terminals, and editors
/// that have one built in. By name or bundle identifier, as
/// [`clawdive_core::apps::plain`] gives them.
const RUNS_PASTED_LINES: &[&str] = &[
    "terminal",
    "com.apple.terminal",
    "iterm",
    "iterm2",
    "com.googlecode.iterm2",
    "warp",
    "dev.warp.warp-stable",
    "kitty",
    "net.kovidgoyal.kitty",
    "alacritty",
    "org.alacritty",
    "wezterm",
    "com.github.wez.wezterm",
    "ghostty",
    "com.mitchellh.ghostty",
    "hyper",
    "co.zeit.hyper",
    "tabby",
    "org.tabby",
    "rio",
    "com.raphaelamorim.rio",
    "code",
    "visual studio code",
    "com.microsoft.vscode",
    "cursor",
    "zed",
    "dev.zed.zed",
    "windsurf",
    "console",
    "script editor",
    "com.apple.scripteditor2",
];

/// Whether a line break in text pasted into this app may run something:
/// the app is a terminal or has one, or it is an editor from JetBrains,
/// which all have one. `app` is its name and `id` its bundle identifier,
/// either of which may be empty.
pub fn runs_pasted_lines(app: &str, id: &str) -> bool {
    let known = |text: &str| RUNS_PASTED_LINES.contains(&apps::plain(text).as_str());
    known(app) || known(id) || id.to_lowercase().starts_with("com.jetbrains.")
}

/// Which browser a task is to use, and why, where nothing in the task
/// says. In this order:
///
/// 1. the browser in front, which the task is most likely about;
/// 2. a browser the user put on their list of apps for everything: the
///    one this Mac opens links in if it is among them, or else the first
///    of them;
/// 3. the browser this Mac opens links in.
///
/// `front` is the app in front if it is a browser, `listed` the entries of
/// the list of apps for everything, names or identifiers, and `default`
/// the identifier of the browser that opens links. `None` where none of
/// the three is known: the model then picks as it did before.
///
/// Without this the model picked for itself and differently from task to
/// task: Chrome for two tasks and Safari for a third on the same Mac, with
/// the page it needed open and signed in to in only one of them.
pub fn browser_to_use(
    front: Option<&str>,
    listed: &[String],
    default: Option<&str>,
) -> Option<(String, &'static str)> {
    if let Some(front) = front {
        return Some((front.to_string(), "it is the app in front"));
    }
    // An entry as the user would say it: a name stays, an identifier of a
    // known browser becomes its name.
    let shown = |entry: &str| crate::desktop::browser_name(entry).map_or(entry, |name| name).to_string();
    let same = |entry: &str, id: &str| {
        let entry = apps::plain(entry);
        entry == apps::plain(id)
            || crate::desktop::browser_name(id).is_some_and(|name| entry == apps::plain(name))
    };
    let listed: Vec<&String> = listed.iter().filter(|entry| is_browser(entry)).collect();
    if let Some(default) = default {
        if let Some(entry) = listed.iter().find(|entry| same(entry, default)) {
            return Some((
                shown(entry),
                "your list of apps allows it for everything, and it is the browser this Mac opens links in",
            ));
        }
    }
    if let Some(entry) = listed.first() {
        return Some((shown(entry), "your list of apps allows it for everything"));
    }
    default.map(|default| (shown(default), "it is the browser this Mac opens links in"))
}

use clawdive_core::sites::within;

/// The lists and this task's answers.
#[derive(Debug, Clone)]
pub struct Lists {
    sites: sites::Rules,
    sites_unlisted: Unlisted,
    apps: apps::Rules,
    apps_unlisted: Unlisted,
    apps_restrict: bool,
    /// Sites the user said yes to during this task.
    sites_yes: Vec<String>,
    /// Sites the user said no to during this task.
    sites_no: Vec<String>,
    /// Apps the user said yes to during this task, with the right asked for.
    apps_yes: Vec<(String, Right)>,
    /// Apps the user said no to during this task, with the right asked for.
    apps_no: Vec<(String, Right)>,
    /// Nobody is asked in this run: what would be asked about is refused.
    confined: bool,
}

impl Default for Lists {
    /// Lists that leave everything free: for callers without a
    /// configuration.
    fn default() -> Self {
        Lists {
            sites: sites::Rules::default(),
            sites_unlisted: Unlisted::Allow,
            apps: apps::Rules::default(),
            apps_unlisted: Unlisted::Allow,
            apps_restrict: false,
            sites_yes: Vec::new(),
            sites_no: Vec::new(),
            apps_yes: Vec::new(),
            apps_no: Vec::new(),
            confined: false,
        }
    }
}

impl Lists {
    /// The lists as the configuration has them, with no answers yet.
    pub fn from_config(config: &Config) -> Result<Lists> {
        Ok(Lists {
            sites: config.sites.rules()?,
            sites_unlisted: config.sites.unlisted,
            apps: config.apps.rules(),
            apps_unlisted: config.apps.unlisted,
            apps_restrict: config.apps.restricts(),
            ..Lists::default()
        })
    }

    /// Lists that keep the agent off every site and out of every app: for
    /// a configuration whose lists cannot be read.
    pub fn closed() -> Lists {
        Lists {
            sites_unlisted: Unlisted::Block,
            apps_unlisted: Unlisted::Block,
            apps_restrict: true,
            ..Lists::default()
        }
    }

    /// For a run in which nobody is asked about anything: what would be
    /// asked about is used. The lists themselves still hold.
    pub fn nobody_is_asked(&mut self) {
        if self.sites_unlisted == Unlisted::Ask {
            self.sites_unlisted = Unlisted::Allow;
        }
        if self.apps_unlisted == Unlisted::Ask {
            self.apps_unlisted = Unlisted::Allow;
        }
    }

    /// For a run of a saved task: the sites and apps it was saved with are
    /// allowed on top of the user's lists, the apps for everything. What
    /// the user blocked stays blocked.
    ///
    /// With `confine`, the run is kept to that: for a task that runs
    /// without questions, nothing outside the lists is used, since nobody
    /// would be asked about it.
    pub fn for_task(&mut self, sites: &[String], apps: &[String], confine: bool) -> Result<()> {
        self.sites = self.sites.allowing(sites).map_err(|problem| anyhow::anyhow!(problem))?;
        self.apps = self.apps.allowing(apps);
        if confine {
            self.sites_unlisted = Unlisted::Block;
            self.apps_unlisted = Unlisted::Block;
            self.apps_restrict = true;
            self.confined = true;
        }
        Ok(())
    }

    /// Whether any site could be asked about or refused. When not, the
    /// desktop is not asked which page a browser shows.
    pub fn sites_matter(&self) -> bool {
        !self.sites.is_empty() || self.sites_unlisted != Unlisted::Allow
    }

    /// Whether any app could be asked about or refused.
    pub fn apps_matter(&self) -> bool {
        !self.apps.is_empty() || self.apps_unlisted != Unlisted::Allow
    }

    /// Whether an action is to be refused where the desktop cannot say
    /// which app it goes to: the user has named apps to keep out of or to
    /// only look at, or confined the agent to the listed ones.
    pub fn apps_restrict(&self) -> bool {
        self.apps_restrict
    }

    /// What the lists say about using the site at `place`.
    pub fn site(&self, place: &Place) -> Ruling<String> {
        self.site_in(place, false)
    }

    /// What the lists say about using the site at `place`. With
    /// `own_browser`, the page is loaded in a browser that the user's own
    /// list of apps has for everything, where a site on neither list is
    /// not asked about. The decision is the core's ([`sites::verdict`]);
    /// this puts it into words.
    pub fn site_in(&self, place: &Place, own_browser: bool) -> Ruling<String> {
        let site = place.site();
        let decided = sites::verdict(sites::Use {
            standing: self.sites.standing(place),
            declined: self.sites_no.iter().any(|no| within(&place.host, no)),
            granted: self.sites_yes.iter().any(|yes| within(&place.host, yes)),
            unlisted: self.sites_unlisted,
            own_browser,
        });
        match decided {
            sites::Verdict::Free => Ruling::Free,
            sites::Verdict::Ask => Ruling::Ask(site),
            sites::Verdict::Refuse(sites::Refused::Blocked) => Ruling::Refuse(format!(
                "{site} is on the user's list of blocked sites. ClawDive does not use it, and the user is \
                 not asked. Do not try to reach its content another way, through a cache, an archive, a \
                 proxy or a translation service. Do the task without it, or say that it cannot be done \
                 without it."
            )),
            sites::Verdict::Refuse(sites::Refused::Declined) => Ruling::Refuse(format!(
                "The user declined the use of {site} for this task. Do not try to reach its content \
                 another way. Go on without it."
            )),
            sites::Verdict::Refuse(sites::Refused::NotListed) => Ruling::Refuse(format!(
                "{site} is not on the user's list of sites, and only listed sites may be used. The user \
                 is not asked. Do the task with the sites that are allowed, or say that it needs {site}."
            )),
        }
    }

    /// What the lists say about an action in `app` that needs `needs`.
    /// `id` is the app's bundle identifier, empty where it is not known.
    /// The decision is the core's ([`apps::verdict`]); this puts it into
    /// words.
    pub fn app(&self, app: &str, id: &str, needs: Right) -> Ruling<OffApp> {
        let name = app.trim().to_string();
        let plain = apps::plain(app);
        let said = |answers: &[(String, Right)]| -> Vec<Right> {
            answers.iter().filter(|(answered, _)| *answered == plain).map(|(_, right)| *right).collect()
        };
        let decided = apps::verdict(apps::Use {
            standing: self.apps.standing(app, id),
            needs,
            // A no to looking covers changing too, so the least declined
            // counts; a yes to changing covers looking, so the most granted.
            declined: said(&self.apps_no).into_iter().min(),
            granted: said(&self.apps_yes).into_iter().max(),
            unlisted: self.apps_unlisted,
            confined: self.confined,
        });
        match decided {
            apps::Verdict::Free => Ruling::Free,
            apps::Verdict::Ask { needs, listed } => {
                Ruling::Ask(OffApp { name, id: id.trim().to_string(), needs, listed })
            }
            apps::Verdict::Refuse(apps::Refused::Prohibited) => Ruling::Refuse(format!(
                "{name} is on the user's list of apps that ClawDive never uses. The user is not asked. \
                 Do the task without it, or say that it cannot be done without it."
            )),
            apps::Verdict::Refuse(apps::Refused::Declined) => Ruling::Refuse(format!(
                "The user declined this use of {name} for this task. Go on without it."
            )),
            apps::Verdict::Refuse(apps::Refused::Confined) => Ruling::Refuse(format!(
                "{name} may not be used for this in this run: the task runs without questions, and only \
                 the apps it was saved with and the ones on the user's list may be used. Do what the \
                 steps call for with those, or say that the task needs {name}."
            )),
            apps::Verdict::Refuse(apps::Refused::NotListed) => Ruling::Refuse(format!(
                "{name} is not on the user's list of apps, and only listed apps may be used. The user is \
                 not asked. Do the task with the apps that are allowed, or say that it needs {name}."
            )),
        }
    }

    /// Whether the user's own list has this app for everything. The setting
    /// for apps on no list does not count: this is about what the user
    /// named.
    pub fn listed_for_everything(&self, app: &str, id: &str) -> bool {
        self.apps.standing(app, id) == apps::Standing::Allowed(Right::Full)
    }

    /// Whether the user said yes, in this task, to everything in this app:
    /// to an action that changes something there. The prompt they answered
    /// said that the yes holds for the rest of the task.
    pub fn allowed_in_this_task(&self, app: &str) -> bool {
        let plain = apps::plain(app);
        self.apps_yes.iter().any(|(answered, right)| *answered == plain && *right == Right::Full)
            && !self.apps_no.iter().any(|(answered, _)| *answered == plain)
    }

    /// Records the user's answer about a site, for the rest of the task.
    pub fn answered_site(&mut self, site: &str, yes: bool) {
        let list = if yes { &mut self.sites_yes } else { &mut self.sites_no };
        if !list.iter().any(|known| known == site) {
            list.push(site.to_string());
        }
    }

    /// Records the user's answer about a use of an app, for the rest of
    /// the task.
    pub fn answered_app(&mut self, asked: &OffApp, yes: bool) {
        let list = if yes { &mut self.apps_yes } else { &mut self.apps_no };
        list.push((apps::plain(&asked.name), asked.needs));
    }
}

/// One of the user's lists, as a place to put an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    /// `[sites] allow`.
    SitesAllow,
    /// `[sites] block`.
    SitesBlock,
    /// `[apps] full`.
    AppsFull,
    /// `[apps] read`.
    AppsRead,
    /// `[apps] never`.
    AppsNever,
}

impl List {
    fn is_of_sites(self) -> bool {
        matches!(self, List::SitesAllow | List::SitesBlock)
    }
}

/// An entry as it is compared with the ones on a list: a site in the form
/// the lists are matched in, an app without regard to case.
fn entry_key(entry: &str, site: bool) -> Result<String> {
    if site {
        sites::Pattern::parse(entry).map(|pattern| pattern.text()).map_err(|problem| anyhow::anyhow!(problem))
    } else if entry.trim().is_empty() {
        anyhow::bail!("an app needs a name")
    } else {
        Ok(apps::plain(entry))
    }
}

/// Changes the lists in the config file `file`: each of `entries` is taken
/// off the lists of its kind, sites or apps, and put on `onto`, if one is
/// given. So an entry is on one list at most, and `None` removes it.
///
/// The rest of the file stays as it is, comments included. Returns the
/// entries as they are now written. A file that is not there yet is
/// started from the standard one.
pub fn change(
    file: &std::path::Path,
    entries: &[String],
    sites: bool,
    onto: Option<List>,
) -> Result<Vec<String>> {
    use serde_json::json;
    if onto.is_some_and(|list| list.is_of_sites() != sites) {
        anyhow::bail!("a site goes on a list of sites, and an app on a list of apps");
    }
    let config = if file.exists() { Config::load(file)? } else { Config::default() };
    let mut written = Vec::new();
    let mut keys = Vec::new();
    for entry in entries {
        let key = entry_key(entry, sites)?;
        // A site is written in its matched form; an app as the user spelt it.
        written.push(if sites { key.clone() } else { entry.trim().to_string() });
        keys.push(key);
    }
    let without = |list: &[String]| -> Vec<String> {
        list.iter()
            .filter(|known| entry_key(known, sites).map_or(true, |key| !keys.contains(&key)))
            .cloned()
            .collect()
    };
    let with = |list: &[String], this: List| -> Vec<String> {
        let mut list = without(list);
        if onto == Some(this) {
            list.extend(written.iter().cloned());
        }
        list
    };
    let set = if sites {
        vec![
            ("sites.allow".to_string(), json!(with(&config.sites.allow, List::SitesAllow))),
            ("sites.block".to_string(), json!(with(&config.sites.block, List::SitesBlock))),
        ]
    } else {
        vec![
            ("apps.full".to_string(), json!(with(&config.apps.full, List::AppsFull))),
            ("apps.read".to_string(), json!(with(&config.apps.read, List::AppsRead))),
            ("apps.never".to_string(), json!(with(&config.apps.never, List::AppsNever))),
        ]
    };
    crate::settings::apply(file, &crate::settings::Changes { set, ..Default::default() })?;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browser_a_task_uses_is_the_same_from_task_to_task() {
        let listed = |entries: &[&str]| entries.iter().map(|entry| entry.to_string()).collect::<Vec<_>>();
        let chosen = |front: Option<&str>, entries: &[&str], default: Option<&str>| {
            browser_to_use(front, &listed(entries), default)
        };
        // The browser in front is the one the task is about.
        let (browser, why) = chosen(Some("Arc"), &["Safari"], Some("com.google.chrome")).unwrap();
        assert_eq!((browser.as_str(), why), ("Arc", "it is the app in front"));
        // A browser the user listed for everything comes before the one
        // that opens links, and a listed app that is no browser is passed
        // over.
        let (browser, why) = chosen(None, &["Notes", "Safari"], Some("com.google.chrome")).unwrap();
        assert_eq!((browser.as_str(), why), ("Safari", "your list of apps allows it for everything"));
        // Of several listed, the one that opens links, however it is listed.
        for entries in [["Safari", "Google Chrome"], ["Safari", "com.google.Chrome"]] {
            let (browser, why) = chosen(None, &entries, Some("com.google.chrome")).unwrap();
            assert_eq!(browser, "Google Chrome", "{entries:?}");
            assert!(why.contains("allows it for everything") && why.contains("opens links"), "{why}");
        }
        // The Mac this was written for: both listed, links open in Safari.
        assert_eq!(
            chosen(None, &["Safari", "com.google.Chrome"], Some("com.apple.safari")).unwrap().0,
            "Safari"
        );
        // Nothing listed: the browser that opens links, by its name.
        let (browser, why) = chosen(None, &[], Some("org.mozilla.firefox")).unwrap();
        assert_eq!((browser.as_str(), why), ("Firefox", "it is the browser this Mac opens links in"));
        // A browser not known by name is given as it is.
        assert_eq!(chosen(None, &[], Some("com.example.browser")).unwrap().0, "com.example.browser");
        // Nothing known: nothing is said, and the model picks as before.
        assert_eq!(chosen(None, &["Notes"], None), None);
    }

    #[test]
    fn a_terminal_runs_what_is_pasted_and_a_document_does_not() {
        for (app, id) in [
            ("Terminal", "com.apple.Terminal"),
            ("iTerm2", ""),
            ("", "com.googlecode.iterm2"),
            ("Code", "com.microsoft.VSCode"),
            ("PyCharm", "com.jetbrains.pycharm"),
            ("Ghostty", ""),
        ] {
            assert!(runs_pasted_lines(app, id), "{app} {id}");
        }
        for (app, id) in
            [("TextEdit", "com.apple.TextEdit"), ("Google Chrome", "com.google.Chrome"), ("Notes", "")]
        {
            assert!(!runs_pasted_lines(app, id), "{app} {id}");
        }
    }

    fn place(address: &str) -> Place {
        sites::place(address).expect("an address")
    }

    fn lists(change: impl FnOnce(&mut Config)) -> Lists {
        let mut config = Config::default();
        change(&mut config);
        Lists::from_config(&config).expect("usable lists")
    }

    #[test]
    fn an_unlisted_site_is_asked_about_once_and_the_answer_holds_for_the_task() {
        let mut lists = lists(|_| {});
        assert!(lists.sites_matter());
        assert_eq!(lists.site(&place("https://www.example.com/a")), Ruling::Ask("example.com".into()));
        lists.answered_site("example.com", true);
        assert_eq!(lists.site(&place("https://www.example.com/b")), Ruling::Free);
        assert_eq!(lists.site(&place("https://shop.example.com/")), Ruling::Free);
        assert_eq!(lists.site(&place("https://example.org/")), Ruling::Ask("example.org".into()));
        lists.answered_site("example.org", false);
        assert!(matches!(lists.site(&place("https://example.org/again")), Ruling::Refuse(_)));
        // A yes to a subdomain is not a yes to the whole site.
        lists.answered_site("docs.example.net", true);
        assert_eq!(lists.site(&place("https://docs.example.net/")), Ruling::Free);
        assert_eq!(lists.site(&place("https://example.net/")), Ruling::Ask("example.net".into()));
    }

    #[test]
    fn the_lists_decide_before_any_answer_and_the_setting_decides_the_rest() {
        let mut listed = lists(|config| {
            config.sites.allow = vec!["wikipedia.org".into()];
            config.sites.block = vec!["facebook.com".into()];
        });
        assert_eq!(listed.site(&place("https://en.wikipedia.org/wiki/Rust")), Ruling::Free);
        assert!(matches!(listed.site(&place("https://m.facebook.com/")), Ruling::Refuse(_)));
        // A yes during the task does not lift a block.
        listed.answered_site("facebook.com", true);
        assert!(matches!(listed.site(&place("https://m.facebook.com/")), Ruling::Refuse(_)));

        let open = lists(|config| config.sites.unlisted = Unlisted::Allow);
        assert!(!open.sites_matter());
        assert_eq!(open.site(&place("https://anything.example/")), Ruling::Free);
        let closed = lists(|config| {
            config.sites.unlisted = Unlisted::Block;
            config.sites.allow = vec!["intranet.example".into()];
        });
        assert_eq!(closed.site(&place("https://intranet.example/")), Ruling::Free);
        assert!(matches!(closed.site(&place("https://anything.example/")), Ruling::Refuse(_)));
        assert!(Lists::from_config(&{
            let mut config = Config::default();
            config.sites.allow = vec!["two words".into()];
            config
        })
        .is_err());
    }

    #[test]
    fn an_app_is_free_within_its_right_and_asked_about_beyond_it() {
        let mut lists = lists(|config| {
            config.apps.full = vec!["Safari".into()];
            config.apps.read = vec!["Bear".into()];
            config.apps.never = vec!["Messages".into()];
        });
        assert!(lists.apps_matter() && lists.apps_restrict());
        assert_eq!(lists.app("Safari", "", Right::Full), Ruling::Free);
        assert_eq!(lists.app("bear.app", "", Right::Read), Ruling::Free);
        let beyond =
            OffApp { name: "Bear".into(), id: String::new(), needs: Right::Full, listed: Some(Right::Read) };
        assert_eq!(lists.app("Bear", "", Right::Full), Ruling::Ask(beyond.clone()));
        assert!(matches!(lists.app("Messages", "", Right::Read), Ruling::Refuse(_)));
        // An app on no list is asked about as a whole, whatever the action
        // needs: one yes covers looking and changing for the task.
        let unlisted = OffApp { name: "Notes".into(), id: String::new(), needs: Right::Full, listed: None };
        assert_eq!(lists.app("Notes", "", Right::Read), Ruling::Ask(unlisted.clone()));
        lists.answered_app(&unlisted, true);
        assert_eq!(lists.app("Notes", "", Right::Read), Ruling::Free);
        assert_eq!(lists.app("Notes", "", Right::Full), Ruling::Free);
        // And one no keeps the agent out of it.
        let declined = OffApp { name: "Mail".into(), id: String::new(), needs: Right::Full, listed: None };
        assert_eq!(lists.app("Mail", "", Right::Read), Ruling::Ask(declined.clone()));
        lists.answered_app(&declined, false);
        assert!(matches!(lists.app("Mail", "", Right::Read), Ruling::Refuse(_)));
        assert!(matches!(lists.app("Mail", "", Right::Full), Ruling::Refuse(_)));

        // An app listed for looking is still asked about for more, and the
        // answer is about that: a yes covers it, a no leaves looking free.
        lists.answered_app(&beyond, true);
        assert_eq!(lists.app("Bear", "", Right::Full), Ruling::Free);
        let mut other = self::lists(|config| config.apps.read = vec!["Bear".into()]);
        other.answered_app(&beyond, false);
        assert!(matches!(other.app("Bear", "", Right::Full), Ruling::Refuse(_)));
        assert_eq!(other.app("Bear", "", Right::Read), Ruling::Free);
    }

    #[test]
    fn an_app_listed_by_its_identifier_is_known_whatever_it_is_called() {
        let lists = lists(|config| {
            config.apps.full = vec!["com.apple.Safari".into()];
            config.apps.read = vec!["com.apple.Notes".into()];
            config.apps.never = vec!["com.apple.MobileSMS".into()];
        });
        assert_eq!(lists.app("Safari", "com.apple.Safari", Right::Full), Ruling::Free);
        assert_eq!(lists.app("Notizen", "com.apple.Notes", Right::Read), Ruling::Free);
        // What is asked about carries the identifier, for a host that
        // offers to put the app on the list.
        let asked = OffApp {
            name: "Notizen".into(),
            id: "com.apple.Notes".into(),
            needs: Right::Full,
            listed: Some(Right::Read),
        };
        assert_eq!(lists.app("Notizen", "com.apple.Notes", Right::Full), Ruling::Ask(asked));
        assert!(matches!(lists.app("Nachrichten", "com.apple.MobileSMS", Right::Read), Ruling::Refuse(_)));
        // Where the desktop gives no identifier, such an entry matches
        // nothing: the app is asked about like an unlisted one.
        assert!(matches!(lists.app("Safari", "", Right::Read), Ruling::Ask(_)));
        // The same name on another app is another app.
        assert!(matches!(lists.app("Safari", "com.example.other", Right::Read), Ruling::Ask(_)));
    }

    #[test]
    fn the_setting_for_unlisted_apps_does_not_touch_a_listed_one() {
        let open = lists(|config| {
            config.apps.unlisted = Unlisted::Allow;
            config.apps.read = vec!["Bear".into()];
        });
        assert_eq!(open.app("Notes", "", Right::Full), Ruling::Free);
        // Bear was given reading only: more is asked about all the same.
        assert!(matches!(open.app("Bear", "", Right::Full), Ruling::Ask(_)));
        let closed = lists(|config| {
            config.apps.unlisted = Unlisted::Block;
            config.apps.full = vec!["Safari".into()];
        });
        assert_eq!(closed.app("Safari", "", Right::Full), Ruling::Free);
        assert!(matches!(closed.app("Notes", "", Right::Read), Ruling::Refuse(_)));
        assert!(closed.apps_restrict());
        let plain = lists(|_| {});
        assert!(plain.apps_matter() && !plain.apps_restrict());
        let free = Lists::default();
        assert!(!free.apps_matter() && !free.sites_matter());
    }

    #[test]
    fn a_saved_task_brings_its_own_apps_and_sites_and_can_be_confined_to_them() {
        let user = |config: &mut Config| {
            config.sites.block = vec!["facebook.com".into()];
            config.apps.read = vec!["Bear".into()];
            config.apps.never = vec!["Messages".into()];
        };
        let task_sites = vec!["dashboard.example".to_string(), "facebook.com".to_string()];
        let task_apps = vec!["Bear".to_string(), "Mail".to_string(), "Messages".to_string()];

        // Asked about as usual: the task's own are free, the rest asks.
        let mut usual = lists(user);
        usual.for_task(&task_sites, &task_apps, false).unwrap();
        assert_eq!(usual.site(&place("https://dashboard.example/week")), Ruling::Free);
        assert!(matches!(usual.site(&place("https://other.example/")), Ruling::Ask(_)));
        assert_eq!(usual.app("Mail", "", Right::Full), Ruling::Free);
        // Saved with Bear, the task may type there though the list says reading.
        assert_eq!(usual.app("Bear", "", Right::Full), Ruling::Free);
        assert!(matches!(usual.app("Notes", "", Right::Read), Ruling::Ask(_)));
        // What the user blocked stays blocked, whatever the task was saved with.
        assert!(matches!(usual.site(&place("https://facebook.com/")), Ruling::Refuse(_)));
        assert!(matches!(usual.app("Messages", "", Right::Read), Ruling::Refuse(_)));

        // Without questions: nothing outside the lists, and nothing asked.
        let mut confined = lists(|config| {
            user(config);
            config.apps.read.push("Notes".into());
            config.apps.full = vec!["Safari".into()];
        });
        confined.for_task(&task_sites, &task_apps, true).unwrap();
        assert_eq!(confined.site(&place("https://dashboard.example/week")), Ruling::Free);
        assert!(matches!(confined.site(&place("https://other.example/")), Ruling::Refuse(_)));
        assert_eq!(confined.app("Mail", "", Right::Full), Ruling::Free);
        assert_eq!(confined.app("Safari", "", Right::Full), Ruling::Free);
        assert!(matches!(confined.app("Finder", "", Right::Read), Ruling::Refuse(_)));
        // Listed by the user for reading only: reading is free, more is refused.
        assert_eq!(confined.app("Notes", "", Right::Read), Ruling::Free);
        assert!(matches!(confined.app("Notes", "", Right::Full), Ruling::Refuse(_)));
        assert!(confined.apps_restrict());
        assert!(lists(|_| {}).for_task(&["not one".to_string()], &[], false).is_err());
    }

    #[test]
    fn browsers_are_known_by_name_and_by_identifier() {
        for browser in ["Safari", "Google Chrome", "google chrome.app", "com.apple.Safari", "Arc", "Firefox"]
        {
            assert!(is_browser(browser), "{browser}");
        }
        for other in ["Bear", "Finder", "Terminal", "com.apple.finder", ""] {
            assert!(!is_browser(other), "{other}");
        }
    }

    #[test]
    fn an_entry_is_put_on_one_list_and_taken_off_the_others() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("config.toml");
        let entries = |words: &[&str]| words.iter().map(|word| word.to_string()).collect::<Vec<_>>();

        // A file that is not there yet is started, and a site is written
        // in the form it is matched in.
        let written = change(
            &file,
            &entries(&["https://www.Example.com/", "news.example/World"]),
            true,
            Some(List::SitesAllow),
        )
        .unwrap();
        assert_eq!(written, ["www.example.com", "news.example/world"]);
        let config = Config::load(&file).unwrap();
        assert_eq!(config.sites.allow, ["www.example.com", "news.example/world"]);
        // The comments of the standard file are kept.
        assert!(std::fs::read_to_string(&file).unwrap().contains("# Which web sites ClawDive may use."));

        // Blocking a listed site moves it; it is not on both lists.
        change(&file, &entries(&["WWW.example.com"]), true, Some(List::SitesBlock)).unwrap();
        let config = Config::load(&file).unwrap();
        assert_eq!(config.sites.allow, ["news.example/world"]);
        assert_eq!(config.sites.block, ["www.example.com"]);
        change(&file, &entries(&["www.example.com", "not.listed.example"]), true, None).unwrap();
        assert!(Config::load(&file).unwrap().sites.block.is_empty());

        // Apps keep the spelling they were given and are matched without it.
        change(&file, &entries(&["Bear", "Google Chrome"]), false, Some(List::AppsFull)).unwrap();
        change(&file, &entries(&["bear.app"]), false, Some(List::AppsRead)).unwrap();
        change(&file, &entries(&["Messages"]), false, Some(List::AppsNever)).unwrap();
        let config = Config::load(&file).unwrap();
        assert_eq!(config.apps.full, ["Google Chrome"]);
        assert_eq!(config.apps.read, ["bear.app"]);
        assert_eq!(config.apps.never, ["Messages"]);

        // What cannot be an entry changes nothing.
        assert!(change(&file, &entries(&["two words"]), true, Some(List::SitesAllow)).is_err());
        assert!(change(&file, &entries(&["x.example"]), true, Some(List::AppsFull)).is_err());
        assert!(change(&file, &entries(&[" "]), false, Some(List::AppsFull)).is_err());
        assert_eq!(Config::load(&file).unwrap().sites.allow, ["news.example/world"]);
    }
}
