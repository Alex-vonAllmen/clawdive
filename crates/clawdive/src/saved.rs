//! Saved tasks: a task kept as a name and a list of steps, to be carried
//! out again.
//!
//! A saved task is not a macro. Its steps are sentences, written for the
//! model, and a run of it is a run of the agent with those steps in hand:
//! it looks at the screen as it is now and does what each step means. That
//! is what lets a task recorded on one day work on another, when the
//! screen is not the same.
//!
//! What a saved task adds to a run, besides the steps:
//!
//! * **Its own apps and sites.** The ones it was saved with are allowed
//!   for its runs, on top of the user's lists.
//! * **How it is approved.** `usual` leaves the approval gate as the user
//!   set it. `none` lets it run without questions, and then confines it to
//!   its own apps and sites and the user's lists: nothing else is used,
//!   since nobody would be asked.
//! * **Steps that are always asked about.** A step marked `ask` is carried
//!   out with the gate in its strictest mode, in which every action needs
//!   a yes, whatever the task or the configuration say otherwise.
//!
//! That last part is done by running a saved task in stretches
//! ([`Segment`]): the steps up to a marked one, the marked one, the rest.
//! Each stretch is a run of the agent's loop with its own mode of the
//! gate. So a marked step is enforced by the gate itself, and does not
//! rest on the model saying which of its actions belongs to which step.

use anyhow::{anyhow, bail, Context, Result};
use clawdive_core::policy::ConfirmMode;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The most steps a saved task may have.
pub const MAX_STEPS: usize = 40;
/// The longest name, in characters.
pub const MAX_NAME: usize = 80;

/// How a saved task's actions are approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    /// The approval gate as the user configured it.
    #[default]
    Usual,
    /// No questions, except at steps marked `ask`. The task is then
    /// confined to its own apps and sites and the user's lists.
    None,
}

/// One step of a saved task.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SavedStep {
    /// What to do, as a sentence.
    pub text: String,
    /// Every action of this step is put to the user, on every run.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ask: bool,
}

/// A task kept to be carried out again.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SavedTask {
    /// What the user calls it. Also how it is started.
    pub name: String,
    /// What it does, in a sentence.
    pub about: String,
    /// How its actions are approved.
    pub approval: Approval,
    /// Web sites it uses, written as in `[sites] allow`.
    pub sites: Vec<String>,
    /// Apps it uses, by name.
    pub apps: Vec<String>,
    /// Stored credentials it may have filled in without a question, by
    /// name. Any other credential is asked about, each time.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub credentials: Vec<String>,
    /// Where it came from: "recording", "written". For the record only.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// When it was saved. For the record only.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub made: String,
    /// When it starts by itself, if it does. Set by the user only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<crate::schedule::Schedule>,
    /// The steps, in order.
    pub steps: Vec<SavedStep>,
}

/// One stretch of a saved task's run: some of its steps, carried out
/// under one mode of the approval gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// The task for the agent: the whole saved task, and which of its
    /// steps to do now.
    pub text: String,
    /// The gate's mode for this stretch. `None` leaves it as configured.
    pub confirm: Option<ConfirmMode>,
    /// A line for the user before the stretch begins, if there is
    /// something to say.
    pub announce: Option<String>,
    /// The first and the last of the task's steps in this stretch,
    /// counted from 1.
    pub steps: (usize, usize),
    /// What those steps say.
    pub about: String,
}

/// A name as it is compared: lower case, with runs of blanks as one.
fn plain(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// The file name for a task: its name in lower case, with everything but
/// letters and digits as dashes.
fn slug(name: &str) -> String {
    let mut slug = String::new();
    for character in plain(name).chars() {
        if character.is_alphanumeric() {
            slug.push(character);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_matches('-').to_string()
}

impl SavedTask {
    /// Checks that the task can be kept and run. The error says what is
    /// wrong with it.
    pub fn validate(&self) -> Result<()> {
        let name = self.name.trim();
        if name.is_empty() || slug(name).is_empty() {
            bail!("a saved task needs a name with a letter or a digit in it");
        }
        if name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
            bail!("the name of a saved task is one line of at most {MAX_NAME} characters");
        }
        if self.steps.is_empty() {
            bail!("the saved task {name:?} has no steps");
        }
        if self.steps.len() > MAX_STEPS {
            bail!("the saved task {name:?} has {} steps; {MAX_STEPS} are the most", self.steps.len());
        }
        if let Some(empty) = self.steps.iter().position(|step| step.text.trim().is_empty()) {
            bail!("step {} of the saved task {name:?} is empty", empty + 1);
        }
        clawdive_core::sites::Rules::new(&self.sites, &[])
            .map_err(|problem| anyhow!("the sites of the saved task {name:?}: {problem}"))?;
        if self.apps.iter().any(|app| app.trim().is_empty()) {
            bail!("the saved task {name:?} lists an app without a name");
        }
        if let Some(schedule) = &self.schedule {
            schedule.validate().with_context(|| format!("the schedule of the saved task {name:?}"))?;
        }
        if let Some(wrong) =
            self.credentials.iter().find(|credential| !clawdive_core::action::is_credential_name(credential))
        {
            bail!("the saved task {name:?} names a credential that cannot be one: {wrong:?}");
        }
        Ok(())
    }

    /// Whether the task runs without questions outside its marked steps.
    pub fn unasked(&self) -> bool {
        self.approval == Approval::None
    }

    /// The task as it is put to the model for one stretch of steps,
    /// `from` to `to`, counted from 1 and inclusive.
    fn text_for(&self, from: usize, to: usize) -> String {
        let mut text = format!("Carry out the saved task \"{}\"", self.name.trim());
        if !self.about.trim().is_empty() {
            text.push_str(&format!(": {}", self.about.trim()));
        }
        text.push_str("\n\nIts steps, as the user recorded and confirmed them:\n");
        for (number, step) in self.steps.iter().enumerate() {
            text.push_str(&format!("{}. {}\n", number + 1, step.text.trim()));
        }
        text.push('\n');
        let last = self.steps.len();
        if from > 1 {
            text.push_str(&if from == 2 {
                "Step 1 has been carried out already in this run. ".to_string()
            } else {
                format!("Steps 1 to {} have been carried out already in this run. ", from - 1)
            });
        }
        let these = if from == to { format!("step {from}") } else { format!("steps {from} to {to}") };
        if from == 1 && to == last {
            text.push_str("Do all of them, in order, then send \"done\".");
        } else if to == last {
            text.push_str(&format!("Do {these} now, which ends the task, then send \"done\"."));
        } else {
            text.push_str(&format!(
                "Do {these} now and nothing beyond, then send \"done\": the later steps are done after \
                 that, in a turn of their own."
            ));
        }
        text.push_str(
            "\n\nThe steps describe what was done when the task was recorded. The screen may look \
             different now: other dates, other names, things in other places. Do what a step means \
             where that differs from what it says word for word, and do nothing the steps do not call \
             for. If a step cannot be done, send \"done\" with \"achieved\": false and say which step \
             and why.",
        );
        text
    }

    /// The stretches a run of this task is made of. Steps marked `ask` are
    /// stretches of their own, in the gate's strictest mode; the steps
    /// between them run as the task's `approval` says.
    pub fn segments(&self) -> Vec<Segment> {
        let between = match self.approval {
            Approval::Usual => None,
            Approval::None => Some(ConfirmMode::Never),
        };
        let mut segments = Vec::new();
        let mut from = 0;
        while from < self.steps.len() {
            let ask = self.steps[from].ask;
            let mut to = from;
            while to + 1 < self.steps.len() && self.steps[to + 1].ask == ask {
                to += 1;
            }
            let announce = ask.then(|| {
                let which = if from == to {
                    format!("step {} of \"{}\" is", from + 1, self.name.trim())
                } else {
                    format!("steps {} to {} of \"{}\" are", from + 1, to + 1, self.name.trim())
                };
                format!(
                    "{which} marked to be asked about on every run, so each action is put to you: {}",
                    self.steps[from..=to].iter().map(|step| step.text.trim()).collect::<Vec<_>>().join("; ")
                )
            });
            segments.push(Segment {
                text: self.text_for(from + 1, to + 1),
                confirm: if ask { Some(ConfirmMode::Always) } else { between },
                announce,
                steps: (from + 1, to + 1),
                about: self.steps[from..=to]
                    .iter()
                    .map(|step| step.text.trim())
                    .collect::<Vec<_>>()
                    .join("; "),
            });
            from = to + 1;
        }
        segments
    }
}

/// Where saved tasks are kept: one file per task.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// The store in `dir`.
    pub fn at(dir: impl Into<PathBuf>) -> Store {
        Store { dir: dir.into() }
    }

    /// The user's store: the folder `tasks` next to the config file, or
    /// the folder `CLAWDIVE_TASKS` names.
    pub fn of_the_user() -> Result<Store> {
        if let Some(dir) = std::env::var_os("CLAWDIVE_TASKS").filter(|dir| !dir.is_empty()) {
            return Ok(Store::at(PathBuf::from(dir)));
        }
        let config = crate::config::default_path()
            .context("cannot tell where saved tasks are kept: HOME is not set")?;
        Ok(Store::at(config.with_file_name("tasks")))
    }

    /// The folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{}.toml", slug(name)))
    }

    fn read(file: &Path) -> Result<SavedTask> {
        let text = std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
        let task: SavedTask =
            toml::from_str(&text).with_context(|| format!("{} is not a saved task", file.display()))?;
        task.validate().with_context(|| format!("in {}", file.display()))?;
        Ok(task)
    }

    /// Every saved task, by name, and the files that could not be read
    /// with what is wrong with each. No folder yet is no tasks.
    pub fn list(&self) -> Result<(Vec<SavedTask>, Vec<String>)> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Vec::new(), Vec::new()))
            }
            Err(error) => return Err(error).with_context(|| format!("reading {}", self.dir.display())),
        };
        let (mut tasks, mut broken) = (Vec::new(), Vec::new());
        for entry in entries.flatten() {
            let file = entry.path();
            if file.extension().and_then(|extension| extension.to_str()) != Some("toml") {
                continue;
            }
            match Store::read(&file) {
                Ok(task) => tasks.push(task),
                Err(error) => broken.push(format!("{error:#}")),
            }
        }
        tasks.sort_by_key(|task| plain(&task.name));
        broken.sort();
        Ok((tasks, broken))
    }

    /// The saved task with this name, without regard to case. `None` if
    /// there is none.
    pub fn find(&self, name: &str) -> Result<Option<SavedTask>> {
        // What is too long to be a name is a task in words, not a name.
        if slug(name).is_empty() || name.trim().chars().count() > MAX_NAME {
            return Ok(None);
        }
        let file = self.file(name);
        if !file.exists() {
            return Ok(None);
        }
        let task = Store::read(&file)?;
        // Two names can share a file name ("a b" and "a-b"). Only the one
        // that was saved is found.
        Ok((plain(&task.name) == plain(name)).then_some(task))
    }

    /// Keeps `task`. A task of the same name is replaced only if `replace`
    /// says so. Returns the file it was written to.
    pub fn save(&self, task: &SavedTask, replace: bool) -> Result<PathBuf> {
        task.validate()?;
        let file = self.file(&task.name);
        if file.exists() && !replace {
            bail!(
                "there is a saved task named {:?} already (in {}). Give this one another name, or replace it",
                task.name.trim(),
                file.display()
            );
        }
        let mut kept = task.clone();
        kept.name = kept.name.trim().to_string();
        let text = toml::to_string(&kept).context("writing the saved task")?;
        std::fs::create_dir_all(&self.dir).with_context(|| format!("creating {}", self.dir.display()))?;
        std::fs::write(&file, format!("{HEADER}{text}"))
            .with_context(|| format!("writing {}", file.display()))?;
        Ok(file)
    }

    /// Removes the saved task with this name. `false` if there was none.
    pub fn remove(&self, name: &str) -> Result<bool> {
        if self.find(name)?.is_none() {
            return Ok(false);
        }
        let file = self.file(name);
        std::fs::remove_file(&file).with_context(|| format!("removing {}", file.display()))?;
        Ok(true)
    }
}

/// What a task file starts with, for whoever opens it.
const HEADER: &str = "\
# A saved ClawDive task. Start it with `clawdive task run \"its name\"`, or
# by giving its name as the task.
#
# approval = \"usual\": the approval gate as you configured it.
# approval = \"none\":  no questions, and then only the apps and sites listed
#                     here and on your own lists are used.
# A step with `ask = true` has every one of its actions put to you, on
# every run, whatever else is set.

";

#[cfg(test)]
mod tests {
    use super::*;

    fn step(text: &str, ask: bool) -> SavedStep {
        SavedStep { text: text.into(), ask }
    }

    fn task() -> SavedTask {
        SavedTask {
            name: "Weekly Report".into(),
            about: "Sends the week's numbers to Sam.".into(),
            approval: Approval::None,
            sites: vec!["dashboard.example".into()],
            apps: vec!["Safari".into(), "Mail".into()],
            credentials: Vec::new(),
            source: "recording".into(),
            made: "2026-12-21".into(),
            schedule: None,
            steps: vec![
                step("Open dashboard.example/week in Safari", false),
                step("Copy the total", false),
                step("Write a mail to Sam with the total in it", false),
                step("Send the mail", true),
                step("Close the tab", false),
            ],
        }
    }

    #[test]
    fn a_task_is_kept_found_by_its_name_listed_and_removed() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::at(folder.path().join("tasks"));
        assert_eq!(store.list().unwrap(), (Vec::new(), Vec::new()));
        assert_eq!(store.find("Weekly Report").unwrap(), None);

        let file = store.save(&task(), false).unwrap();
        assert_eq!(file.file_name().unwrap(), "weekly-report.toml");
        // The file says what it is, and reads back as what was saved.
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("# A saved ClawDive task."), "{text}");
        assert!(text.contains("ask = true"), "{text}");
        // Only the marked step says so; the others leave it out.
        assert_eq!(text.lines().filter(|line| line.starts_with("ask = ")).count(), 1, "{text}");
        assert_eq!(store.find("  weekly   REPORT ").unwrap(), Some(task()));
        // Another name that would land in the same file is not this task.
        assert_eq!(store.find("weekly-report").unwrap(), None);

        // A second one of the same name is refused unless it replaces.
        let mut changed = task();
        changed.about = "Another.".into();
        assert!(store.save(&changed, false).is_err());
        store.save(&changed, true).unwrap();
        assert_eq!(store.find("Weekly Report").unwrap().unwrap().about, "Another.");

        let mut other = task();
        other.name = "A first thing".into();
        store.save(&other, false).unwrap();
        std::fs::write(store.dir().join("broken.toml"), "name = 3").unwrap();
        std::fs::write(store.dir().join("notes.txt"), "not a task").unwrap();
        let (tasks, broken) = store.list().unwrap();
        let names: Vec<&str> = tasks.iter().map(|task| task.name.as_str()).collect();
        assert_eq!(names, ["A first thing", "Weekly Report"]);
        assert_eq!(broken.len(), 1);
        assert!(broken[0].contains("broken.toml"), "{broken:?}");

        assert!(store.remove("weekly report").unwrap());
        assert!(!store.remove("weekly report").unwrap());
        assert_eq!(store.find("Weekly Report").unwrap(), None);
    }

    #[test]
    fn a_task_that_cannot_be_run_is_not_kept() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::at(folder.path());
        let broken = |change: fn(&mut SavedTask)| {
            let mut task = task();
            change(&mut task);
            store.save(&task, false).is_err()
        };
        assert!(broken(|task| task.name = "  ".into()));
        assert!(broken(|task| task.name = "???".into()));
        assert!(broken(|task| task.name = "two\nlines".into()));
        assert!(broken(|task| task.name = "x".repeat(MAX_NAME + 1)));
        assert!(broken(|task| task.steps.clear()));
        assert!(broken(|task| task.steps[1].text = " ".into()));
        assert!(broken(|task| task.steps = vec![step("again", false); MAX_STEPS + 1]));
        assert!(broken(|task| task.sites = vec!["two words".into()]));
        assert!(broken(|task| task.apps = vec!["".into()]));
        assert!(store.list().unwrap().0.is_empty());
        // A file with a setting it does not know is not read as a task.
        std::fs::write(folder.path().join("odd.toml"), "name = \"x\"\nsteps = []\nautomatic = true\n")
            .unwrap();
        assert_eq!(store.list().unwrap().1.len(), 1);
    }

    #[test]
    fn a_marked_step_is_a_stretch_of_its_own_in_the_strictest_mode() {
        let segments = task().segments();
        let modes: Vec<Option<ConfirmMode>> = segments.iter().map(|segment| segment.confirm).collect();
        assert_eq!(
            modes,
            vec![Some(ConfirmMode::Never), Some(ConfirmMode::Always), Some(ConfirmMode::Never)]
        );

        // Every stretch carries the whole task and says which part is its own.
        for segment in &segments {
            assert!(segment.text.starts_with("Carry out the saved task \"Weekly Report\": Sends the week's"));
            assert!(segment.text.contains("4. Send the mail\n"), "{}", segment.text);
        }
        assert!(segments[0].text.contains("Do steps 1 to 3 now and nothing beyond"), "{}", segments[0].text);
        assert!(!segments[0].text.contains("carried out already"));
        assert!(segments[1]
            .text
            .contains("Steps 1 to 3 have been carried out already in this run. Do step 4 now and"));
        assert!(segments[2]
            .text
            .contains("Steps 1 to 4 have been carried out already in this run. Do step 5 now, which ends"));
        assert_eq!(segments[0].announce, None);
        let said = segments[1].announce.as_deref().unwrap();
        assert!(
            said.starts_with("step 4 of \"Weekly Report\" is marked") && said.ends_with(": Send the mail"),
            "{said}"
        );

        // With the usual approval, the stretches between are left as configured.
        let mut usual = task();
        usual.approval = Approval::Usual;
        let modes: Vec<Option<ConfirmMode>> =
            usual.segments().iter().map(|segment| segment.confirm).collect();
        assert_eq!(modes, vec![None, Some(ConfirmMode::Always), None]);

        // No marked step: one stretch, all of it.
        usual.steps.iter_mut().for_each(|step| step.ask = false);
        let whole = usual.segments();
        assert_eq!(whole.len(), 1);
        assert!(whole[0].text.contains("Do all of them, in order, then send \"done\"."));

        // Marked steps next to each other are one stretch; a marked first step.
        let mut marked = task();
        marked.steps[0].ask = true;
        marked.steps[1].ask = true;
        let segments = marked.segments();
        assert_eq!(segments.len(), 4);
        assert!(segments[0].text.contains("Do steps 1 to 2 now and nothing beyond"));
        assert!(segments[0].announce.as_deref().unwrap().starts_with("steps 1 to 2 of"));
        assert!(segments[1]
            .text
            .contains("Steps 1 to 2 have been carried out already in this run. Do step 3 now and"));
        let mut one = task();
        one.steps.truncate(2);
        one.steps[1].ask = true;
        assert!(one.segments()[1]
            .text
            .contains("Step 1 has been carried out already in this run. Do step 2 now, which ends"));
    }
}
