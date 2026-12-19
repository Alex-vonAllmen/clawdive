//! The command-line tools ClawDive knows about, and the step in which the
//! user chooses which of them it may use.
//!
//! Nothing is used without the user's say-so. `clawdive tools` looks for the
//! tools below on this Mac, shows what it found in plain words, and writes
//! the ones the user picks into the config file. For each it can also mark
//! the tool's reading commands as safe to run without asking; everything
//! else stays subject to approval.
//!
//! The list is short on purpose: only tools whose commands are documented
//! well enough to say which of them only read. Any other program can be
//! added by hand under `[tools]`.

use crate::config::ToolConfig;
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// A tool ClawDive knows.
#[derive(Debug, Clone, Copy)]
pub struct Known {
    /// The program's name.
    pub name: &'static str,
    /// What it is for, for the user and the model.
    pub about: &'static str,
    /// How it is used, for the model.
    pub usage: &'static str,
    /// Argument patterns of commands that only read.
    pub reads: &'static [&'static str],
    /// What those reading commands are, in words for the user.
    pub reads_in_words: &'static str,
    /// Environment variables it may need.
    pub env: &'static [&'static str],
}

/// The tools ClawDive knows, in the order they are shown.
pub const KNOWN: &[Known] = &[
    Known {
        name: "gog",
        about: "Google Workspace: Gmail, Calendar, Drive, Contacts, Sheets and Docs.",
        usage: "gog gmail search 'newer_than:7d' --max 10\n\
                gog gmail send --to a@b.com --subject \"Hi\" --body \"Hello\"\n\
                gog gmail drafts create --to a@b.com --subject \"Hi\" --body \"Hello\"\n\
                gog calendar events <calendarId> --from <iso> --to <iso>\n\
                gog calendar create <calendarId> --summary \"Title\" --from <iso> --to <iso>\n\
                gog drive search \"query\" --max 10\n\
                gog contacts list --max 20\n\
                gog sheets get <sheetId> \"Tab!A1:D10\" --json",
        reads: &[
            "gmail search **",
            "gmail messages search **",
            "calendar events **",
            "calendar colors",
            "drive search **",
            "contacts list **",
            "sheets get **",
        ],
        reads_in_words: "searching mail, listing calendar events, searching Drive, listing contacts, reading sheets",
        env: &["GOG_ACCOUNT", "GOG_HOME", "GOG_CONFIG_DIR", "GOG_KEYRING_BACKEND", "GOG_KEYRING_PASSWORD"],
    },
    Known {
        name: "gh",
        about: "GitHub: issues, pull requests, checks, releases and repositories.",
        usage: "gh search issues --involves @me --state closed --sort updated --limit 30 --json repository,number,title,closedAt,url\n\
                gh issue list --repo owner/repo --state open\n\
                gh issue view 42 --repo owner/repo\n\
                gh issue create --repo owner/repo --title \"...\" --body \"...\"\n\
                gh issue comment 42 --repo owner/repo --body \"...\"\n\
                gh pr list --repo owner/repo\n\
                gh pr view 55 --repo owner/repo\n\
                gh pr checks 55 --repo owner/repo",
        // `gh api` is left out on purpose: the same command reads or writes
        // depending on its options.
        reads: &[
            "auth status",
            "status",
            "search **",
            "issue list **",
            "issue view **",
            "issue status **",
            "pr list **",
            "pr view **",
            "pr checks **",
            "pr diff **",
            "pr status **",
            "repo list **",
            "repo view **",
            "release list **",
            "release view **",
            "run list **",
            "run view **",
            "workflow list **",
            "workflow view **",
            "label list **",
        ],
        reads_in_words: "searching, listing and viewing issues, pull requests, checks, runs, releases and repositories",
        env: &["GH_TOKEN", "GITHUB_TOKEN", "GH_HOST"],
    },
    Known {
        name: "remindctl",
        about: "Apple Reminders: list, add, edit, complete and delete reminders.",
        usage: "remindctl today | tomorrow | week | overdue | all\n\
                remindctl list            (all lists)\n\
                remindctl list Work       (one list)\n\
                remindctl add \"Buy milk\"",
        reads: &["today", "tomorrow", "week", "overdue", "all", "list", "list *"],
        reads_in_words: "showing reminders and lists",
        env: &[],
    },
    Known {
        name: "things",
        about: "Things 3: to-dos, projects, areas and tags.",
        usage: "things inbox --limit 50\nthings today\nthings upcoming\nthings search \"query\"\n\
                things projects | areas | tags",
        reads: &["inbox **", "today", "upcoming", "search *", "projects", "areas", "tags"],
        reads_in_words: "showing the inbox, today, upcoming, projects, and searching",
        env: &[],
    },
    Known {
        name: "himalaya",
        about: "Mail over IMAP and SMTP: list, read, search, write, reply, move and delete.",
        usage: "himalaya folder list\nhimalaya envelope list\nhimalaya envelope list from alice@example.com subject invoice\n\
                himalaya message read <id>",
        reads: &["folder list **", "envelope list **", "message read **"],
        reads_in_words: "listing folders and messages, reading messages",
        env: &[],
    },
    Known {
        name: "memo",
        about: "Apple Notes: create, view, edit, search and delete notes.",
        usage: "",
        reads: &[],
        reads_in_words: "",
        env: &[],
    },
    Known {
        name: "shortcuts",
        about: "The Mac's Shortcuts app: list your shortcuts and run one by name.",
        usage: "shortcuts list\nshortcuts run \"Name of the shortcut\"",
        reads: &["list", "list **"],
        reads_in_words: "listing your shortcuts",
        env: &[],
    },
];

/// A known tool that is installed here.
#[derive(Debug, Clone)]
pub struct Found {
    /// What ClawDive knows about it.
    pub known: Known,
    /// Where it is.
    pub path: PathBuf,
}

/// The known tools that are installed on this machine.
pub fn found() -> Vec<Found> {
    KNOWN
        .iter()
        .filter_map(|known| crate::commands::find(known.name).map(|path| Found { known: *known, path }))
        .collect()
}

/// The config entry for a known tool. `read_freely` marks its reading
/// commands as safe to run without asking.
pub fn entry(known: &Known, read_freely: bool) -> ToolConfig {
    ToolConfig {
        about: known.about.to_string(),
        usage: known.usage.to_string(),
        safe: if read_freely {
            known.reads.iter().map(|pattern| pattern.to_string()).collect()
        } else {
            Vec::new()
        },
        env: known.env.iter().map(|name| name.to_string()).collect(),
        ..ToolConfig::default()
    }
}

/// Writes tool entries into the config file, keeping everything else in it,
/// comments included. An entry for a tool that is already there is replaced.
pub fn save(config_file: &Path, entries: &[(String, ToolConfig)], removed: &[String]) -> Result<()> {
    use toml_edit::{value, Array, DocumentMut, Item, Table};
    let text = match std::fs::read_to_string(config_file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            bail!(
                "there is no config file at {} yet. Run `clawdive init --preset <name>` first",
                config_file.display()
            )
        }
        Err(error) => return Err(error).with_context(|| format!("reading {}", config_file.display())),
    };
    let mut document: DocumentMut =
        text.parse().with_context(|| format!("{} is not valid TOML", config_file.display()))?;
    if !document.contains_key("tools") {
        let mut tools = Table::new();
        tools.set_implicit(true);
        document.insert("tools", Item::Table(tools));
    }
    let tools = document["tools"].as_table_mut().context("`tools` in the config file is not a section")?;
    for name in removed {
        tools.remove(name);
    }
    for (name, tool) in entries {
        let list = |words: &[String]| words.iter().map(String::as_str).collect::<Array>();
        let mut table = Table::new();
        table.insert("about", value(tool.about.as_str()));
        if !tool.usage.is_empty() {
            table.insert("usage", value(tool.usage.as_str()));
        }
        table.insert("safe", value(list(&tool.safe)));
        if !tool.env.is_empty() {
            table.insert("env", value(list(&tool.env)));
        }
        if !tool.path.is_empty() {
            table.insert("path", value(tool.path.as_str()));
        }
        tools.insert(name, Item::Table(table));
    }
    let written = document.to_string();
    // Never leave the user with a file that no longer loads.
    toml::from_str::<crate::config::Config>(&written).context("the updated config file would not load")?;
    std::fs::write(config_file, written).with_context(|| format!("writing {}", config_file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn every_known_tool_makes_a_valid_entry() {
        let mut config =
            Config { model: crate::config::Preset::Anthropic.model_config(), ..Config::default() };
        for known in KNOWN {
            assert!(!known.about.is_empty());
            // A tool with reading commands says in words what they are.
            assert_eq!(known.reads.is_empty(), known.reads_in_words.is_empty(), "{}", known.name);
            config.tools.insert(known.name.to_string(), entry(known, true));
        }
        config.validate().unwrap();
        // Without the user's yes, nothing is marked safe.
        assert!(KNOWN.iter().all(|known| entry(known, false).safe.is_empty()));
    }

    #[test]
    fn saving_keeps_the_rest_of_the_file_and_replaces_only_what_it_was_given() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("config.toml");
        let before = "# My settings.\n[model]\nbase_url = \"http://localhost:1\"  # the server\nmodel = \"m\"\n\n\
                      [tools.mine]\nabout = \"Added by hand.\"\n\n[tools.gh]\nabout = \"old\"\nsafe = [\"**\"]\n";
        std::fs::write(&file, before).unwrap();

        let gog = KNOWN.iter().find(|known| known.name == "gog").unwrap();
        let gh = KNOWN.iter().find(|known| known.name == "gh").unwrap();
        save(&file, &[("gog".into(), entry(gog, true)), ("gh".into(), entry(gh, false))], &[]).unwrap();

        let after = std::fs::read_to_string(&file).unwrap();
        assert!(after.contains("# My settings."));
        assert!(after.contains("base_url = \"http://localhost:1\"  # the server"));
        let config = Config::load(&file).unwrap();
        assert_eq!(config.tools.keys().collect::<Vec<_>>(), vec!["gh", "gog", "mine"]);
        assert_eq!(config.tools["mine"].about, "Added by hand.");
        assert!(config.tools["gog"].safe.contains(&"gmail search **".to_string()));
        assert!(config.tools["gog"].usage.contains("gog gmail send"));
        // Replaced, and no longer free to do anything.
        assert!(config.tools["gh"].safe.is_empty());
        assert_eq!(config.tools["gh"].about, gh.about);

        save(&file, &[], &["gh".into(), "nothere".into()]).unwrap();
        let config = Config::load(&file).unwrap();
        assert_eq!(config.tools.keys().collect::<Vec<_>>(), vec!["gog", "mine"]);

        // A file that is not there is not made up.
        assert!(save(&directory.path().join("none.toml"), &[], &[]).is_err());
    }
}
