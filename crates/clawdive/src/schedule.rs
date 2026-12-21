//! Saved tasks that start by themselves: times of day, days of the week.
//!
//! A schedule belongs to a saved task and is set by the user, in the task's
//! file, in the app or with `clawdive task schedule`. Nothing a model says
//! and nothing in a recording puts one there.
//!
//! What starts a task is whoever asks what is due: the Mac app, which asks
//! while it runs, or `clawdive task due --run` from a timer of the user's
//! own. This module answers that question and keeps the answer honest:
//!
//! * **A start happens once.** Whoever is going to run a task claims the
//!   start first, under a lock, and a claimed start is not handed out
//!   again, to the same asker or to another.
//! * **A start that could not happen in time is missed, not made up for
//!   later.** A task planned for 08:30 on a Mac that was asleep until noon
//!   does not run at noon, unless its schedule allows that much lateness.
//!   The miss is reported, once.
//! * **A new schedule looks forward only.** Giving a task the time 08:30
//!   in the afternoon does not make it late for this morning.
//!
//! Times are local times as the clock on the wall shows them. On the two
//! days a year the clock is changed, a time in the skipped hour is taken
//! as written and one in the repeated hour happens once.

use crate::saved::{SavedTask, Store};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{Datelike, Duration, NaiveDateTime, NaiveTime, Weekday};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Seek, Write};
use std::path::PathBuf;

/// How late a start may be unless the schedule says otherwise, in minutes.
pub const DEFAULT_LATE_MINUTES: u32 = 60;
/// The most a schedule may allow, in minutes: a day.
pub const MAX_LATE_MINUTES: u32 = 24 * 60;
/// The most times of day one schedule may name.
pub const MAX_TIMES: usize = 24;

/// When a saved task starts by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Schedule {
    /// The times of day, as `HH:MM` on a 24-hour clock.
    pub at: Vec<String>,
    /// The days of the week, as `mon` to `sun`. Empty means every day.
    pub days: Vec<String>,
    /// How many minutes after its time a start may still happen: when the
    /// Mac was asleep or locked, or another task was running.
    pub late_minutes: u32,
    /// Kept, but not started.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
}

impl Default for Schedule {
    fn default() -> Self {
        Schedule { at: Vec::new(), days: Vec::new(), late_minutes: DEFAULT_LATE_MINUTES, paused: false }
    }
}

const DAY_NAMES: [(&str, Weekday); 7] = [
    ("mon", Weekday::Mon),
    ("tue", Weekday::Tue),
    ("wed", Weekday::Wed),
    ("thu", Weekday::Thu),
    ("fri", Weekday::Fri),
    ("sat", Weekday::Sat),
    ("sun", Weekday::Sun),
];

fn weekday(name: &str) -> Option<Weekday> {
    const FULL: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
    let name = name.trim().to_ascii_lowercase();
    // "mon" and "monday" both, and nothing shorter than three letters.
    let found = FULL.iter().position(|full| name.len() >= 3 && full.starts_with(name.as_str()))?;
    Some(DAY_NAMES[found].1)
}

/// Reads days as a person writes them: `mon, wed`, `mon-fri`, `weekdays`,
/// `weekend`, `every day`. Returns them as `mon` to `sun`, in the order of
/// the week; none for every day.
pub fn parse_days(text: &str) -> Result<Vec<String>> {
    let text = text.trim().to_ascii_lowercase();
    if matches!(text.as_str(), "" | "every day" | "everyday" | "daily" | "all") {
        return Ok(Vec::new());
    }
    let mut chosen = [false; 7];
    let position = |day: Weekday| day.num_days_from_monday() as usize;
    for part in text.split([',', ' ']).filter(|part| !part.is_empty()) {
        match part {
            "weekdays" | "workdays" => chosen[..5].fill(true),
            "weekend" | "weekends" => chosen[5..].fill(true),
            _ => match part.split_once('-') {
                Some((from, to)) => {
                    let (from, to) = (
                        weekday(from).with_context(|| format!("{from:?} is not a day of the week"))?,
                        weekday(to).with_context(|| format!("{to:?} is not a day of the week"))?,
                    );
                    // A range may run over the end of the week: fri-mon.
                    let mut at = position(from);
                    loop {
                        chosen[at] = true;
                        if at == position(to) {
                            break;
                        }
                        at = (at + 1) % 7;
                    }
                }
                None => {
                    let day = weekday(part).with_context(|| format!("{part:?} is not a day of the week"))?;
                    chosen[position(day)] = true;
                }
            },
        }
    }
    if chosen.iter().all(|chosen| *chosen) {
        return Ok(Vec::new());
    }
    Ok(DAY_NAMES
        .iter()
        .zip(chosen)
        .filter(|(_, chosen)| *chosen)
        .map(|((name, _), _)| (*name).to_string())
        .collect())
}

/// Reads a time of day, `8:30` or `08:30`, and returns it as `HH:MM`.
pub fn parse_time(text: &str) -> Result<String> {
    let text = text.trim();
    let time = text
        .split_once(':')
        .filter(|(hour, minute)| (1..=2).contains(&hour.len()) && minute.len() == 2)
        .and_then(|(hour, minute)| NaiveTime::from_hms_opt(hour.parse().ok()?, minute.parse().ok()?, 0))
        .with_context(|| format!("{text:?} is not a time of day; write it as 08:30"))?;
    Ok(time.format("%H:%M").to_string())
}

impl Schedule {
    /// The times of day, earliest first.
    fn times(&self) -> Result<Vec<NaiveTime>> {
        let mut times = Vec::new();
        for at in &self.at {
            let written = parse_time(at)?;
            times.push(
                NaiveTime::parse_from_str(&written, "%H:%M").map_err(|error| anyhow!("{at:?}: {error}"))?,
            );
        }
        times.sort();
        times.dedup();
        Ok(times)
    }

    /// The days of the week it runs on. Every day if none are named.
    fn weekdays(&self) -> Result<Vec<Weekday>> {
        if self.days.is_empty() {
            return Ok(DAY_NAMES.iter().map(|(_, day)| *day).collect());
        }
        self.days
            .iter()
            .map(|day| weekday(day).with_context(|| format!("{day:?} is not a day of the week")))
            .collect()
    }

    /// Checks that the schedule can be kept and followed.
    pub fn validate(&self) -> Result<()> {
        if self.at.is_empty() {
            bail!("a schedule needs at least one time of day, such as 08:30");
        }
        if self.at.len() > MAX_TIMES {
            bail!("a schedule names at most {MAX_TIMES} times of day");
        }
        self.times()?;
        self.weekdays()?;
        if self.late_minutes > MAX_LATE_MINUTES {
            bail!("a start may be at most {MAX_LATE_MINUTES} minutes late; {} is more", self.late_minutes);
        }
        Ok(())
    }

    /// Every planned start within a week of `around`, on either side.
    fn starts_near(&self, around: NaiveDateTime) -> Vec<NaiveDateTime> {
        let (Ok(times), Ok(days)) = (self.times(), self.weekdays()) else { return Vec::new() };
        let mut starts = Vec::new();
        for offset in -8..=8 {
            let date = around.date() + Duration::days(offset);
            if days.contains(&date.weekday()) {
                starts.extend(times.iter().map(|time| date.and_time(*time)));
            }
        }
        starts.sort();
        starts
    }

    /// The latest planned start at or before `now`.
    pub fn latest(&self, now: NaiveDateTime) -> Option<NaiveDateTime> {
        self.starts_near(now).into_iter().rfind(|start| *start <= now)
    }

    /// The next planned start after `now`.
    pub fn next(&self, now: NaiveDateTime) -> Option<NaiveDateTime> {
        self.starts_near(now).into_iter().find(|start| *start > now)
    }

    /// The schedule in words: "weekdays at 08:30", "every day at 08:30 and
    /// 17:00".
    pub fn describe(&self) -> String {
        let days = match self.days.join(",").as_str() {
            "" => "every day".to_string(),
            "mon,tue,wed,thu,fri" => "weekdays".to_string(),
            "sat,sun" => "at the weekend".to_string(),
            _ => {
                let names: Vec<String> = self
                    .days
                    .iter()
                    .map(|day| {
                        let mut name = day.clone();
                        if let Some(first) = name.get_mut(..1) {
                            first.make_ascii_uppercase();
                        }
                        name
                    })
                    .collect();
                format!("on {}", names.join(", "))
            }
        };
        let times: Vec<String> =
            self.times().unwrap_or_default().iter().map(|time| time.format("%H:%M").to_string()).collect();
        let times = match times.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            Some((only, _)) => only.clone(),
            None => "no time".to_string(),
        };
        format!("{days} at {times}{}", if self.paused { " (paused)" } else { "" })
    }

    /// What tells one schedule from another, for noticing a change.
    fn fingerprint(&self) -> String {
        format!("{}|{}", self.at.join(","), self.days.join(","))
    }
}

/// The time on this machine's clock, to the second.
pub fn now() -> NaiveDateTime {
    use chrono::Timelike;
    let now = chrono::Local::now().naive_local();
    now.with_nanosecond(0).unwrap_or(now)
}

/// A time as it is written in the state file and in JSON.
pub fn written(time: NaiveDateTime) -> String {
    time.format("%Y-%m-%dT%H:%M:%S").to_string()
}

fn read_time(text: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S").ok()
}

/// What is remembered about one task's schedule.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Remembered {
    /// The latest planned start that was claimed or reported as missed.
    handled: String,
    /// When this schedule was first seen. Starts planned before that are
    /// not its concern.
    since: String,
    /// The schedule this is about. Another one starts afresh.
    fingerprint: String,
}

/// A start that is due now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    /// The task to start.
    pub task: SavedTask,
    /// When it was planned to start.
    pub planned: NaiveDateTime,
    /// The latest it may still be started.
    pub start_by: NaiveDateTime,
}

/// What the schedules say at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Outlook {
    /// The starts that are due, earliest first.
    pub due: Vec<Due>,
    /// Starts that were planned and can no longer happen in time: the
    /// task's name and when it was planned.
    pub missed: Vec<(String, NaiveDateTime)>,
    /// The next start after now, of any task.
    pub next: Option<(String, NaiveDateTime)>,
}

/// Where the starts that were handed out are remembered.
fn state_file(store: &Store) -> PathBuf {
    store.dir().join("schedule-state.json")
}

/// Says what is due at `now` among the saved tasks of `store`.
///
/// With `claim`, the due and the missed starts are marked as handled
/// before this returns, under a lock on the state file: whoever gets a
/// start back is the only one to get it, and is expected to run the task
/// or to let the start go. Without `claim` nothing is written and the
/// answer is only for looking at.
pub fn look(store: &Store, now: NaiveDateTime, claim: bool) -> Result<Outlook> {
    let (tasks, _) = store.list()?;
    let scheduled: Vec<(SavedTask, Schedule)> = tasks
        .into_iter()
        .filter_map(|task| task.schedule.clone().map(|schedule| (task, schedule)))
        .filter(|(_, schedule)| !schedule.paused && schedule.validate().is_ok())
        .collect();
    let mut outlook = Outlook::default();
    if scheduled.is_empty() && !state_file(store).exists() {
        return Ok(outlook);
    }

    // The state is read, and with a claim rewritten, under one lock.
    let path = state_file(store);
    let mut file = if claim {
        std::fs::create_dir_all(store.dir())
            .with_context(|| format!("creating {}", store.dir().display()))?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        file.lock().with_context(|| format!("locking {}", path.display()))?;
        Some(file)
    } else {
        std::fs::File::open(&path).ok()
    };
    let mut text = String::new();
    if let Some(file) = &mut file {
        file.read_to_string(&mut text).with_context(|| format!("reading {}", path.display()))?;
    }
    // A state file that cannot be read is started afresh: every schedule
    // then counts as new, and nothing from the past is started.
    let mut state: BTreeMap<String, Remembered> = serde_json::from_str(&text).unwrap_or_default();

    let mut kept: BTreeMap<String, Remembered> = BTreeMap::new();
    for (task, schedule) in scheduled {
        let key = task.name.trim().to_lowercase();
        let mut remembered = state.remove(&key).unwrap_or_default();
        if remembered.fingerprint != schedule.fingerprint() || read_time(&remembered.since).is_none() {
            remembered = Remembered {
                handled: String::new(),
                since: written(now),
                fingerprint: schedule.fingerprint(),
            };
        }
        let since = read_time(&remembered.since).unwrap_or(now);
        let handled = read_time(&remembered.handled);
        if let Some(planned) = schedule.latest(now) {
            let open = planned > since && handled.is_none_or(|handled| planned > handled);
            if open {
                let start_by = planned + Duration::minutes(i64::from(schedule.late_minutes));
                if now <= start_by {
                    outlook.due.push(Due { task: task.clone(), planned, start_by });
                } else {
                    outlook.missed.push((task.name.trim().to_string(), planned));
                }
                remembered.handled = written(planned);
            }
        }
        if let Some(next) = schedule.next(now) {
            if outlook.next.as_ref().is_none_or(|(_, known)| next < *known) {
                outlook.next = Some((task.name.trim().to_string(), next));
            }
        }
        kept.insert(key, remembered);
    }
    outlook.due.sort_by_key(|due| due.planned);

    if claim {
        if let Some(file) = &mut file {
            let text = serde_json::to_string_pretty(&kept).context("writing the schedule's state")?;
            file.set_len(0)
                .and_then(|()| file.rewind())
                .with_context(|| format!("rewriting {}", path.display()))?;
            file.write_all(text.as_bytes()).with_context(|| format!("writing {}", path.display()))?;
        }
    }
    Ok(outlook)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved::SavedStep;
    use chrono::NaiveDate;

    /// A moment in the week of Monday, 21 December 2026.
    fn at(day: u32, hour: u32, minute: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap().and_hms_opt(hour, minute, 0).unwrap()
    }

    fn schedule(at: &[&str], days: &[&str]) -> Schedule {
        Schedule {
            at: at.iter().map(|time| (*time).to_string()).collect(),
            days: days.iter().map(|day| (*day).to_string()).collect(),
            ..Schedule::default()
        }
    }

    fn task(name: &str, schedule: Schedule) -> SavedTask {
        SavedTask {
            name: name.into(),
            steps: vec![SavedStep { text: "Do it".into(), ask: false }],
            schedule: Some(schedule),
            ..SavedTask::default()
        }
    }

    #[test]
    fn days_and_times_are_read_as_people_write_them() {
        let days = |text: &str| parse_days(text).unwrap().join(",");
        assert_eq!(days("mon-fri"), "mon,tue,wed,thu,fri");
        assert_eq!(days("weekdays"), "mon,tue,wed,thu,fri");
        assert_eq!(days("Monday, wed Fri"), "mon,wed,fri");
        assert_eq!(days("weekend"), "sat,sun");
        assert_eq!(days("fri-mon"), "mon,fri,sat,sun");
        assert_eq!(days("sun,mon"), "mon,sun");
        // Every day is written as no days at all.
        for all in ["", "every day", "daily", "mon-sun", "weekdays weekend"] {
            assert_eq!(days(all), "", "{all}");
        }
        for wrong in ["someday", "mo", "mon-", "8"] {
            assert!(parse_days(wrong).is_err(), "{wrong}");
        }
        assert_eq!(parse_time("8:30").unwrap(), "08:30");
        assert_eq!(parse_time(" 17:05 ").unwrap(), "17:05");
        assert_eq!(parse_time("0:00").unwrap(), "00:00");
        for wrong in ["8", "25:00", "08:60", "8:3", "half past eight", "08:30:00", ""] {
            assert!(parse_time(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_schedule_knows_its_latest_and_its_next_start() {
        // 21 December 2026 is a Monday.
        let weekdays = schedule(&["08:30", "17:00"], &["mon", "tue", "wed", "thu", "fri"]);
        assert_eq!(weekdays.latest(at(21, 9, 0)), Some(at(21, 8, 30)));
        assert_eq!(weekdays.next(at(21, 9, 0)), Some(at(21, 17, 0)));
        assert_eq!(weekdays.latest(at(21, 8, 30)), Some(at(21, 8, 30)));
        assert_eq!(weekdays.next(at(21, 8, 30)), Some(at(21, 17, 0)));
        // Over the weekend: Friday evening was the latest, Monday is next.
        assert_eq!(weekdays.latest(at(27, 12, 0)), Some(at(25, 17, 0)));
        assert_eq!(weekdays.next(at(26, 12, 0)), Some(at(28, 8, 30)));
        let weekly = schedule(&["07:00"], &["sun"]);
        assert_eq!(weekly.latest(at(23, 0, 0)), Some(at(20, 7, 0)));
        assert_eq!(weekly.next(at(23, 0, 0)), Some(at(27, 7, 0)));

        assert_eq!(weekdays.describe(), "weekdays at 08:30 and 17:00");
        assert_eq!(schedule(&["9:05"], &[]).describe(), "every day at 09:05");
        assert_eq!(
            schedule(&["12:00", "06:00", "18:00"], &["mon", "thu"]).describe(),
            "on Mon, Thu at 06:00, 12:00 and 18:00"
        );
        assert_eq!(Schedule { paused: true, ..weekly.clone() }.describe(), "on Sun at 07:00 (paused)");

        assert!(weekdays.validate().is_ok());
        assert!(schedule(&[], &[]).validate().is_err());
        assert!(schedule(&["25:00"], &[]).validate().is_err());
        assert!(schedule(&["08:00"], &["someday"]).validate().is_err());
        assert!(Schedule { late_minutes: MAX_LATE_MINUTES + 1, ..weekly }.validate().is_err());
    }

    #[test]
    fn a_start_is_handed_out_once_and_a_new_schedule_looks_forward_only() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::at(folder.path());
        // Nothing saved, nothing due, and no state is written for nothing.
        assert_eq!(look(&store, at(21, 9, 0), true).unwrap(), Outlook::default());
        assert!(!state_file(&store).exists());

        store.save(&task("Morning report", schedule(&["08:30"], &[])), false).unwrap();
        // First seen at nine: this morning's start is not this schedule's.
        let first = look(&store, at(21, 9, 0), true).unwrap();
        assert!(first.due.is_empty() && first.missed.is_empty());
        assert_eq!(first.next, Some(("Morning report".to_string(), at(22, 8, 30))));

        // Only looking, the next morning: it is due, and stays due.
        let looking = look(&store, at(22, 8, 31), false).unwrap();
        assert_eq!(looking.due.len(), 1);
        assert_eq!(look(&store, at(22, 8, 32), false).unwrap().due.len(), 1);
        // Claimed, it is handed out with the time it may still start by.
        let claimed = look(&store, at(22, 8, 33), true).unwrap();
        assert_eq!(claimed.due.len(), 1);
        assert_eq!(claimed.due[0].task.name, "Morning report");
        assert_eq!((claimed.due[0].planned, claimed.due[0].start_by), (at(22, 8, 30), at(22, 9, 30)));
        // And not a second time, to anyone.
        assert!(look(&store, at(22, 8, 34), true).unwrap().due.is_empty());
        assert!(look(&store, at(22, 8, 35), false).unwrap().due.is_empty());
        // The day after it is due again.
        assert_eq!(look(&store, at(23, 8, 30), true).unwrap().due.len(), 1);
    }

    #[test]
    fn a_start_that_comes_too_late_is_missed_once_and_not_made_up_for() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::at(folder.path());
        store.save(&task("Morning report", schedule(&["08:30"], &[])), false).unwrap();
        look(&store, at(21, 9, 0), true).unwrap();

        // The Mac wakes at noon: an hour's lateness is long past.
        let noon = look(&store, at(22, 12, 0), true).unwrap();
        assert!(noon.due.is_empty());
        assert_eq!(noon.missed, vec![("Morning report".to_string(), at(22, 8, 30))]);
        // Reported once.
        assert!(look(&store, at(22, 12, 1), true).unwrap().missed.is_empty());
        // Several days asleep: only the latest start counts as missed.
        let later = look(&store, at(27, 12, 0), true).unwrap();
        assert_eq!(later.missed, vec![("Morning report".to_string(), at(27, 8, 30))]);

        // A schedule that allows the lateness still starts.
        let patient = Schedule { late_minutes: 300, ..schedule(&["08:30"], &[]) };
        store.save(&task("Patient", patient), false).unwrap();
        look(&store, at(27, 13, 0), true).unwrap();
        let noon = look(&store, at(28, 12, 0), true).unwrap();
        assert_eq!(noon.due.iter().map(|due| due.task.name.as_str()).collect::<Vec<_>>(), ["Patient"]);
        assert_eq!(noon.missed.len(), 1);
    }

    #[test]
    fn a_changed_a_paused_and_a_removed_schedule_start_nothing_from_before() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::at(folder.path());
        store.save(&task("Report", schedule(&["08:30"], &[])), false).unwrap();
        look(&store, at(21, 7, 0), true).unwrap();

        // Changed at nine to a time that has passed today: not late, new.
        store.save(&task("Report", schedule(&["08:45"], &[])), true).unwrap();
        let changed = look(&store, at(21, 9, 0), true).unwrap();
        assert!(changed.due.is_empty() && changed.missed.is_empty());
        assert_eq!(changed.next, Some(("Report".to_string(), at(22, 8, 45))));

        // Paused: nothing is due and nothing is next.
        store.save(&task("Report", Schedule { paused: true, ..schedule(&["08:45"], &[]) }), true).unwrap();
        assert_eq!(look(&store, at(22, 8, 46), true).unwrap(), Outlook::default());
        // Resumed after its time: the time that passed while it was paused
        // is not made up for.
        store.save(&task("Report", schedule(&["08:45"], &[])), true).unwrap();
        assert!(look(&store, at(22, 9, 0), true).unwrap().due.is_empty());
        assert_eq!(look(&store, at(23, 8, 45), true).unwrap().due.len(), 1);

        // Two tasks due at once come out earliest first.
        store.save(&task("Early", schedule(&["08:00"], &[])), false).unwrap();
        look(&store, at(23, 9, 0), true).unwrap();
        let both = look(&store, at(24, 8, 50), true).unwrap();
        assert_eq!(
            both.due.iter().map(|due| due.task.name.as_str()).collect::<Vec<_>>(),
            ["Early", "Report"]
        );

        // A state file that is damaged starts everything afresh, quietly.
        std::fs::write(state_file(&store), "not json").unwrap();
        let fresh = look(&store, at(25, 8, 50), true).unwrap();
        assert!(fresh.due.is_empty() && fresh.missed.is_empty());
        assert_eq!(look(&store, at(26, 8, 1), true).unwrap().due.len(), 1);
    }
}
