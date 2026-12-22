//! From a recording of a person doing a task to the task's steps.
//!
//! A recording is a folder of screenshots taken while the person worked,
//! and a list of what their hands did: where they clicked, how many
//! characters they typed, which special keys they pressed. Which
//! characters is never recorded: a password typed during a recording must
//! not end up in a file.
//!
//! Three things happen to it here:
//!
//! 1. **The frames that differ are found** ([`crate::keyframes`]).
//! 2. **What the person only looked at is set aside** ([`select`]). A
//!    frame is kept when the person did something that led to it: a click
//!    on something, typing, a key. Switching to a window, looking, and
//!    switching away is not doing something, and the windows gone through
//!    in search of the right one are dropped. So is a screen that changed
//!    by itself.
//! 3. **A model writes the steps** ([`derive`]) from what is left: the
//!    pictures in order, and between them what the person did.
//!
//! The result is a [`SavedTask`] for the user to review. Nothing is kept
//! or run before they have.
//!
//! What this cannot know: why the person did something, and what they
//! read without touching anything. A value read in one window and typed
//! into another is seen only as typing; the model is told which places
//! were looked at, and may make a step of one if a later step needs it.

use crate::config::Config;
use crate::keyframes::key_moments;
use crate::llm::{Model, Part, Request, Turn};
use crate::saved::{SavedStep, SavedTask};
use crate::settle::Print;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The most pictures a model is sent for one recording.
pub const MOST_PICTURES: usize = 24;
/// The most frames of a recording that are read.
const MOST_FRAMES: usize = 2000;
/// The name of the list of what was recorded, in the recording's folder.
pub const MANIFEST: &str = "recording.jsonl";

/// What the person's hands did at one moment.
#[derive(Debug, Clone, PartialEq)]
pub enum What {
    /// A click, at fractions of the screen's width and height.
    Click {
        /// Across, 0 to 1.
        x: f64,
        /// Down, 0 to 1.
        y: f64,
    },
    /// So many characters typed. Which ones is not recorded.
    Typed(u32),
    /// A key that is not a character, or a shortcut: `return`, `cmd+c`.
    Key(String),
    /// The wheel or a two-finger scroll.
    Scroll,
}

/// Something the person did, and when.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// Seconds since the recording began.
    pub t: f64,
    /// What it was.
    pub what: What,
}

/// One screenshot of a recording.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// Seconds since the recording began.
    pub t: f64,
    /// The image file.
    pub file: PathBuf,
    /// The app in front, if the recorder noted it.
    pub app: Option<String>,
    /// The address of the page a browser showed, if the recorder noted it.
    pub page: Option<String>,
}

/// A recording, read from its folder.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Recording {
    /// The screenshots, in order.
    pub frames: Vec<Frame>,
    /// What the person did, in order.
    pub events: Vec<Event>,
    /// Whether the recording says what the person did at all. One that is
    /// only screenshots leaves everything to how the screen changed.
    pub has_events: bool,
}

fn is_picture(file: &Path) -> bool {
    matches!(
        file.extension().and_then(|extension| extension.to_str()).map(str::to_ascii_lowercase).as_deref(),
        Some("jpg" | "jpeg" | "png")
    )
}

impl Recording {
    /// Reads the recording in `dir`: its list of frames and events if it
    /// has one, or else every picture in the folder, in the order of
    /// their names, as frames a second apart.
    pub fn read(dir: &Path) -> Result<Recording> {
        let manifest = dir.join(MANIFEST);
        if !manifest.exists() {
            let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
                .with_context(|| format!("reading {}", dir.display()))?
                .flatten()
                .map(|entry| entry.path())
                .filter(|file| is_picture(file))
                .collect();
            files.sort();
            let frames = files
                .into_iter()
                .enumerate()
                .map(|(index, file)| Frame { t: index as f64, file, app: None, page: None })
                .collect();
            return Ok(Recording { frames, events: Vec::new(), has_events: false });
        }
        let text =
            std::fs::read_to_string(&manifest).with_context(|| format!("reading {}", manifest.display()))?;
        let mut recording = Recording { has_events: true, ..Recording::default() };
        let mut screen: Option<(f64, f64)> = None;
        for (number, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let entry: Value = serde_json::from_str(line)
                .with_context(|| format!("line {} of {} is not JSON", number + 1, manifest.display()))?;
            let number_at = |value: &Value, key: &str| value.get(key).and_then(Value::as_f64);
            if let Some(size) = entry.get("screen") {
                screen = number_at(size, "w").zip(number_at(size, "h")).filter(|(w, h)| *w > 0.0 && *h > 0.0);
                continue;
            }
            let t = number_at(&entry, "t").unwrap_or(0.0);
            let text_at = |key: &str| {
                entry.get(key).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty())
            };
            if let Some(name) = text_at("frame") {
                // A frame is a file in the recording's own folder, by name.
                let name = Path::new(name).file_name().context("a frame without a file name")?;
                recording.frames.push(Frame {
                    t,
                    file: dir.join(name),
                    app: text_at("app").map(str::to_string),
                    page: text_at("page").map(str::to_string),
                });
            } else if let Some(click) = entry.get("click") {
                // Without the screen's size a click cannot be placed.
                if let (Some((w, h)), Some(x), Some(y)) =
                    (screen, number_at(click, "x"), number_at(click, "y"))
                {
                    let what = What::Click { x: (x / w).clamp(0.0, 1.0), y: (y / h).clamp(0.0, 1.0) };
                    recording.events.push(Event { t, what });
                }
            } else if let Some(count) = entry.get("typed").and_then(Value::as_u64) {
                recording.events.push(Event { t, what: What::Typed(count.min(100_000) as u32) });
            } else if let Some(key) = text_at("key") {
                recording.events.push(Event { t, what: What::Key(key.chars().take(40).collect()) });
            } else if entry.get("scroll").is_some() {
                recording.events.push(Event { t, what: What::Scroll });
            }
        }
        recording.events.sort_by(|a, b| a.t.total_cmp(&b.t));
        Ok(recording)
    }
}

/// Whether a key press only moves between windows, apps and spaces.
fn only_switches(key: &str) -> bool {
    let key = key.trim().to_ascii_lowercase().replace(' ', "");
    matches!(
        key.as_str(),
        "cmd+tab"
            | "cmd+shift+tab"
            | "shift+cmd+tab"
            | "cmd+`"
            | "cmd+shift+`"
            | "ctrl+left"
            | "ctrl+right"
            | "ctrl+up"
            | "ctrl+down"
            | "f3"
            | "f4"
            | "escape"
    )
}

/// One picture the model is shown, with what led to it.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    /// Which frame of the recording.
    pub frame: usize,
    /// What the person did since the picture before, as far as it counts
    /// as doing something.
    pub did: Vec<What>,
    /// The apps and pages the person looked at since the picture before
    /// without doing anything there.
    pub passed: Vec<String>,
    /// Where the person clicked next, if they clicked on what this picture
    /// shows: marked on it for the model.
    pub click: Option<(f64, f64)>,
}

/// A place as the model is told about it: the app, and the page's site.
fn place_of(frame: &Frame) -> Option<String> {
    let site = frame.page.as_deref().and_then(clawdive_core::sites::place).map(|place| place.site());
    match (&frame.app, site) {
        (Some(app), Some(site)) => Some(format!("{app} ({site})")),
        (Some(app), None) => Some(app.clone()),
        (None, Some(site)) => Some(site),
        (None, None) => None,
    }
}

/// The apps and sites the person worked in, going by the pictures shown:
/// those of a picture that something they did led to, or that they clicked
/// on. A page that was merely in front when the recording began, and that
/// they left without touching it, is not one the task uses: a saved task
/// would otherwise be let into a site it has no business with.
///
/// A recording without a list of what was done has only its pictures to
/// go by, and the places of all of them count.
pub fn places_used(recording: &Recording, shown: &[Shown]) -> (Vec<String>, Vec<String>) {
    let (mut apps, mut sites) = (Vec::new(), Vec::new());
    for picture in shown {
        let worked_in = !recording.has_events || !picture.did.is_empty() || picture.click.is_some();
        let Some(frame) = recording.frames.get(picture.frame).filter(|_| worked_in) else { continue };
        if let Some(app) = &frame.app {
            if !apps.contains(app) {
                apps.push(app.clone());
            }
        }
        let site = frame.page.as_deref().and_then(clawdive_core::sites::place).map(|place| place.site());
        if let Some(site) = site.filter(|site| !sites.contains(site)) {
            sites.push(site);
        }
    }
    (apps, sites)
}

/// Chooses the pictures to show a model: the moments of the recording at
/// which the person did something, with what they did.
///
/// `prints` are the fine prints of the recording's frames. Without a list
/// of what the person did, the frames that differ are all there is to go
/// by, and the model is left to tell what matters.
///
/// With one, a moment is kept when something the person did led to it.
/// Kept as well are the first frame, where things started, and the last,
/// where they ended. Left out are:
///
/// * a screen that changed by itself, such as a page that went on
///   loading: the later, settled picture stands for it;
/// * every moment in an app the person switched to and left again without
///   doing anything there. Such places are passed on by name only.
pub fn select(recording: &Recording, prints: &[Print], most: usize) -> Vec<Shown> {
    let most = most.max(2);
    if !recording.has_events {
        return key_moments(prints, most)
            .into_iter()
            .map(|moment| Shown { frame: moment.frame, did: Vec::new(), passed: Vec::new(), click: None })
            .collect();
    }
    let moments = key_moments(prints, usize::MAX);
    if moments.is_empty() {
        return Vec::new();
    }
    let time = |moment: usize| recording.frames[moments[moment].frame].t;
    // The app in front at each moment; where the recorder did not say,
    // the one before.
    let mut apps: Vec<Option<String>> = Vec::with_capacity(moments.len());
    for moment in &moments {
        let app = recording.frames[moment.frame].app.clone().or_else(|| apps.last().cloned().flatten());
        apps.push(app);
    }
    // Which of the events count as doing something. A scroll does not, nor
    // a key that only moves between windows; and the click that brought
    // another app to the front is the way there, not something done there.
    let mut acting: Vec<bool> = recording
        .events
        .iter()
        .map(|event| match &event.what {
            What::Click { .. } => true,
            What::Typed(count) => *count > 0,
            What::Key(key) => !only_switches(key),
            What::Scroll => false,
        })
        .collect();
    let interval = |moment: usize| -> (f64, f64) {
        let from = if moment == 0 { f64::NEG_INFINITY } else { time(moment - 1) };
        let to = if moment + 1 == moments.len() { f64::INFINITY } else { time(moment) };
        (from, to)
    };
    let within = |event: &Event, (from, to): (f64, f64)| event.t > from && event.t <= to;
    for moment in 1..moments.len() {
        if apps[moment] == apps[moment - 1] {
            continue;
        }
        let entering = recording
            .events
            .iter()
            .rposition(|event| within(event, interval(moment)) && matches!(event.what, What::Click { .. }));
        if let Some(entering) = entering {
            acting[entering] = false;
        }
    }
    // What the person did between each moment and the one before.
    let did: Vec<Vec<What>> = (0..moments.len())
        .map(|moment| {
            recording
                .events
                .iter()
                .zip(&acting)
                .filter(|(event, acting)| **acting && within(event, interval(moment)))
                .map(|(event, _)| event.what.clone())
                .collect()
        })
        .collect();

    // A stay in one app: a run of moments with the same app in front.
    let mut stay = vec![0usize; moments.len()];
    for moment in 1..moments.len() {
        stay[moment] = stay[moment - 1] + usize::from(apps[moment] != apps[moment - 1]);
    }
    let acted_in =
        |which: usize| (0..moments.len()).any(|moment| stay[moment] == which && !did[moment].is_empty());

    let last = moments.len() - 1;
    let mut shown: Vec<Shown> = Vec::new();
    let mut carried: Vec<What> = Vec::new();
    let mut passed: Vec<String> = Vec::new();
    for moment in 0..moments.len() {
        carried.extend(did[moment].iter().cloned());
        let kept = if moment == 0 || moment == last {
            true
        } else if !acted_in(stay[moment]) {
            // Only passed through.
            if let Some(place) = place_of(&recording.frames[moments[moment].frame]) {
                if !passed.contains(&place) {
                    passed.push(place);
                }
            }
            false
        } else {
            // A stay in which something was done. If the screen went on
            // changing by itself after this moment, the later, settled
            // picture stands for it. Otherwise it is shown: as what an
            // action led to, or as the screen the next one was made on.
            !(stay[moment + 1] == stay[moment] && did[moment + 1].is_empty())
        };
        if !kept {
            continue;
        }
        // The next thing done after this picture, if it was a click on
        // what the picture shows: made before the screen changed again.
        let next_change = if moment < last { time(moment + 1) } else { f64::INFINITY };
        let click = recording
            .events
            .iter()
            .zip(&acting)
            .filter(|(event, acting)| **acting && (event.t > time(moment) || moment == 0))
            .map(|(event, _)| event)
            .next()
            .filter(|event| event.t <= next_change)
            .and_then(|event| match event.what {
                What::Click { x, y } => Some((x, y)),
                _ => None,
            });
        shown.push(Shown {
            frame: moments[moment].frame,
            did: std::mem::take(&mut carried),
            passed: std::mem::take(&mut passed),
            click,
        });
    }
    // Too many: the pictures that changed the least go, and what led to
    // them is told with the next one.
    while shown.len() > most {
        let changed = |at: usize| prints[shown[at].frame].changed(&prints[shown[at - 1].frame]);
        let Some(least) = (1..shown.len() - 1).min_by(|a, b| changed(*a).total_cmp(&changed(*b))) else {
            break;
        };
        let dropped = shown.remove(least);
        let next = &mut shown[least];
        let mut did = dropped.did;
        did.append(&mut next.did);
        next.did = did;
        let mut passed = dropped.passed;
        passed.append(&mut next.passed);
        next.passed = passed;
        // The ring on the picture before was for the dropped one's screen.
        shown[least - 1].click = None;
    }
    shown
}

/// What the person did between two pictures, in a sentence for the model.
/// `switched_to` is the app that came to the front meanwhile, if one did.
fn told(did: &[What], marked: bool, switched_to: Option<&str>) -> String {
    if did.is_empty() {
        return match switched_to {
            Some(app) => format!("Then the person brought {app} to the front."),
            None => "Nothing the person did was recorded here; the screen changed by itself, or they only \
                     looked."
                .to_string(),
        };
    }
    let mut parts: Vec<String> = Vec::new();
    let mut first_click = true;
    for what in did {
        match what {
            What::Click { .. } => {
                if first_click && marked {
                    parts.push("clicked where the red ring is on the picture above".to_string());
                } else {
                    parts.push("clicked (the place is not shown)".to_string());
                }
                first_click = false;
            }
            What::Typed(count) => parts.push(format!(
                "typed {count} character{} (which ones was not recorded: read them from the next picture \
                 where they show)",
                if *count == 1 { "" } else { "s" }
            )),
            What::Key(key) => parts.push(format!("pressed {key}")),
            What::Scroll => {}
        }
    }
    format!("Then the person {}.", parts.join(", then "))
}

/// What the model is told to do.
const INSTRUCTIONS: &str = r#"You are shown a recording of a person doing a task on a Mac, reduced to the moments at which they did something. Between the pictures you are told what was recorded of their hands: where they clicked (a red ring marks the place on the picture before the click), how many characters they typed (not which: read what was typed from the next picture where it shows), and which special keys and shortcuts they pressed.

Write the task down so that it can be done again on another day: a short name, one sentence on what it is for, and its steps.

Rules for the steps:
- A step is one thing a person would tell another to do: "Open the Downloads folder in Finder", "Type the invoice number into the search field and press Return". Not one step per click.
- Say what to do, not where on the screen: positions change. Name the app, the window, and the button or field by its label.
- Write each step so that it holds on another day. Where the person typed or chose something that will be different next time (today's date, the newest file, this week's number), say what it is, not the value you see. Where it is the same every time (an address, a recipient, a folder), keep it.
- Only what the person did counts. Places they looked at or passed through on the way, a window switched to and left again, are named for you as such: leave them out. The one exception is something read there that a later step uses; then write a step that says what to read and where.
- A screen that changed by itself is not a step either.
- Never write a password, a passcode, a key or a card number into a step, even where you can read it in a picture. Write "Sign in with the saved credential for <the site or app>".
- Set "ask" to true on a step that sends, posts, submits, pays, deletes, or cannot be undone. The user is asked about those every time the task runs.
- At most 15 steps.

Reply with one JSON object and nothing else:
{"name": "...", "about": "...", "steps": [{"text": "...", "ask": false}], "apps": ["..."], "sites": ["host.example"]}

"apps" are the apps the steps use, by the name the app has. "sites" are the web sites they use, by host, without https://."#;

/// A red ring on `image` around a point given as fractions of its size.
fn ring(image: &mut image::RgbImage, x: f64, y: f64) {
    let (width, height) = (f64::from(image.width()), f64::from(image.height()));
    let (cx, cy) = (x * width, y * height);
    // Large enough to find at a glance, and open in the middle so that
    // what was clicked stays readable.
    let outer = (width.max(height) / 45.0).max(12.0);
    let inner = outer * 0.72;
    let (left, right) = ((cx - outer).floor().max(0.0) as u32, (cx + outer).ceil().min(width - 1.0) as u32);
    let (top, bottom) = ((cy - outer).floor().max(0.0) as u32, (cy + outer).ceil().min(height - 1.0) as u32);
    for py in top..=bottom {
        for px in left..=right {
            let distance = ((f64::from(px) - cx).powi(2) + (f64::from(py) - cy).powi(2)).sqrt();
            if distance <= outer && distance >= inner {
                image.put_pixel(px, py, image::Rgb([255, 30, 30]));
            }
        }
    }
}

/// What derivation made of a recording.
#[derive(Debug, Clone, PartialEq)]
pub struct Derived {
    /// The task, for the user to review. Not saved.
    pub task: SavedTask,
    /// How many frames the recording has.
    pub frames: usize,
    /// How many pictures were sent to the model.
    pub pictures: usize,
    /// The places the person looked at without doing anything, which were
    /// left out.
    pub passed: Vec<String>,
}

/// Reads the steps out of a model's reply.
fn task_from(reply: &str) -> Result<SavedTask> {
    let value = clawdive_core::extract::json_object(reply)
        .ok_or_else(|| anyhow!("the model did not answer with the task as JSON"))?;
    let text =
        |key: &str| value.get(key).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
    let list = |key: &str| -> Vec<String> {
        value
            .get(key)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let steps: Vec<SavedStep> = value
        .get("steps")
        .and_then(Value::as_array)
        .map(|steps| {
            steps
                .iter()
                .filter_map(|step| {
                    // A step as an object, or as a bare sentence.
                    let text = step.get("text").and_then(Value::as_str).or_else(|| step.as_str())?.trim();
                    let ask = step.get("ask").and_then(Value::as_bool).unwrap_or(false);
                    (!text.is_empty()).then(|| SavedStep { text: text.to_string(), ask })
                })
                .collect()
        })
        .unwrap_or_default();
    if steps.is_empty() {
        bail!("the model found no steps in the recording");
    }
    let name = text("name");
    Ok(SavedTask {
        name: if name.is_empty() {
            "Recorded task".to_string()
        } else {
            name.chars().take(crate::saved::MAX_NAME).collect()
        },
        about: text("about"),
        // A site the model wrote that is not one is left out, not an error.
        sites: list("sites")
            .into_iter()
            .filter(|site| clawdive_core::sites::Pattern::parse(site).is_ok())
            .collect(),
        apps: list("apps"),
        steps: steps.into_iter().take(crate::saved::MAX_STEPS).collect(),
        source: "recording".to_string(),
        ..SavedTask::default()
    })
}

/// Derives a task's steps from the recording in `dir`, with `model`.
///
/// The pictures chosen by [`select`] are sent to the model, at the size
/// and quality the configuration sets for screenshots. They are sent as
/// they were recorded: nothing here blanks a secret that shows in one.
pub fn derive(dir: &Path, config: &Config, model: &dyn Model) -> Result<Derived> {
    let recording = Recording::read(dir)?;
    if recording.frames.is_empty() {
        bail!("there are no pictures in {}", dir.display());
    }
    if recording.frames.len() > MOST_FRAMES {
        bail!(
            "the recording has {} frames; {MOST_FRAMES} are the most that are read. Record a shorter stretch",
            recording.frames.len()
        );
    }
    let mut images = Vec::with_capacity(recording.frames.len());
    for frame in &recording.frames {
        let bytes =
            std::fs::read(&frame.file).with_context(|| format!("reading {}", frame.file.display()))?;
        let image = image::load_from_memory(&bytes)
            .with_context(|| format!("{} is not a picture", frame.file.display()))?;
        images.push(image);
    }
    let prints: Vec<Print> = images.iter().map(Print::fine).collect();
    let shown = select(&recording, &prints, MOST_PICTURES);

    let mut parts: Vec<Part> = Vec::new();
    let mut passed_all: Vec<String> = Vec::new();
    for (number, picture) in shown.iter().enumerate() {
        let frame = &recording.frames[picture.frame];
        if number > 0 {
            let before = &recording.frames[shown[number - 1].frame];
            let switched_to = frame.app.as_deref().filter(|app| before.app.as_deref() != Some(*app));
            let mut text = told(&picture.did, shown[number - 1].click.is_some(), switched_to);
            if !picture.passed.is_empty() {
                text.push_str(&format!(
                    " On the way they looked at {} without doing anything there.",
                    picture.passed.join(", ")
                ));
                for place in &picture.passed {
                    if !passed_all.contains(place) {
                        passed_all.push(place.clone());
                    }
                }
            }
            parts.push(Part::Text(text));
        }
        let mut caption = format!(
            "Picture {}{}",
            number + 1,
            match (number == 0, number + 1 == shown.len()) {
                (true, _) => ", where the recording starts",
                (false, true) => ", where it ends",
                _ => "",
            }
        );
        if let Some(place) = place_of(frame) {
            caption.push_str(&format!(". In front: {place}"));
            // So that the model does not list a place as used that was
            // only there.
            if recording.has_events && picture.did.is_empty() && picture.click.is_none() {
                caption.push_str(", where they did nothing");
            }
        }
        caption.push(':');
        parts.push(Part::Text(caption));
        let mut rgb = images[picture.frame].to_rgb8();
        if let Some((x, y)) = picture.click {
            ring(&mut rgb, x, y);
        }
        let size = clawdive_core::geometry::Size { w: rgb.width(), h: rgb.height() };
        let shot =
            crate::desktop::prepare_decoded(image::DynamicImage::ImageRgb8(rgb), size, &config.screen)?;
        parts.push(Part::Image(shot.image));
    }
    parts.push(Part::Text("Now write the task down, as the JSON object described.".to_string()));

    let turns = [Turn::User(parts)];
    let reply = model
        .complete(&Request { system: INSTRUCTIONS, turns: &turns, tools: &[] })
        .map_err(|error| anyhow!("the model could not be asked for the steps: {error}"))?;
    let mut task = task_from(&reply.text)?;
    task.made = crate::approval::now_rfc3339();
    // What the recorder noted is fact; what the model named is a reading.
    // The apps and sites the person worked in are added to the model's.
    let (apps, sites) = places_used(&recording, &shown);
    for app in apps {
        if !task.apps.iter().any(|known| known.eq_ignore_ascii_case(&app)) {
            task.apps.push(app);
        }
    }
    for site in sites {
        if !task.sites.iter().any(|known| known.eq_ignore_ascii_case(&site)) {
            task.sites.push(site);
        }
    }
    task.validate().context("what the model wrote is not a usable task")?;
    Ok(Derived { task, frames: recording.frames.len(), pictures: shown.len(), passed: passed_all })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, Rgb, RgbImage};

    /// A screen with one white block on grey: which block says which
    /// screen it is.
    fn picture(block: u32) -> DynamicImage {
        let mut image = RgbImage::from_pixel(512, 320, Rgb([90, 90, 90]));
        for y in 20..120 {
            for x in (block * 60)..(block * 60 + 50) {
                image.put_pixel(x.min(511), y, Rgb([250, 250, 250]));
            }
        }
        DynamicImage::ImageRgb8(image)
    }

    /// A recording in which screen `n` is shown from second `2n` for two
    /// frames, in the app named for it.
    fn recording(apps: &[&str], events: Vec<Event>) -> (Recording, Vec<Print>) {
        let mut frames = Vec::new();
        let mut prints = Vec::new();
        for (screen, app) in apps.iter().enumerate() {
            for half in 0..2 {
                frames.push(Frame {
                    t: (screen * 2 + half) as f64,
                    file: PathBuf::from(format!("{screen}-{half}.png")),
                    app: Some((*app).to_string()),
                    page: None,
                });
                prints.push(Print::fine(&picture(screen as u32)));
            }
        }
        (Recording { frames, events, has_events: true }, prints)
    }

    /// The same, under a name that does not hide behind a variable.
    fn recording_of(apps: &[&str], events: Vec<Event>) -> (Recording, Vec<Print>) {
        recording(apps, events)
    }

    fn click(t: f64) -> Event {
        Event { t, what: What::Click { x: 0.5, y: 0.5 } }
    }

    fn typed(t: f64, count: u32) -> Event {
        Event { t, what: What::Typed(count) }
    }

    fn key(t: f64, key: &str) -> Event {
        Event { t, what: What::Key(key.into()) }
    }

    fn frames(shown: &[Shown]) -> Vec<usize> {
        shown.iter().map(|picture| picture.frame).collect()
    }

    #[test]
    fn windows_gone_through_without_doing_anything_are_left_out() {
        // Mail; then three windows looked at in search of the right one,
        // reached by clicking on them and by cmd+tab; then Notes, where
        // something is typed; then back to Mail, where a button is clicked.
        let (recording, prints) = recording(
            &["Mail", "Finder", "Safari", "Preview", "Notes", "Notes", "Mail", "Mail"],
            vec![
                click(1.5),          // brings Finder to the front
                key(3.5, "cmd+tab"), // to Safari
                Event { t: 4.5, what: What::Scroll },
                click(5.5), // brings Preview to the front
                click(7.5), // brings Notes to the front
                click(8.5), // into the note
                typed(9.0, 12),
                click(11.5), // brings Mail to the front
                click(12.5), // a button in Mail
            ],
        );
        let shown = select(&recording, &prints, 24);
        // The start; Notes before and after the typing; Mail before and
        // after the click.
        assert_eq!(frames(&shown), vec![0, 8, 10, 12, 14]);
        // The three windows are named, once, and not shown.
        assert_eq!(shown[1].passed, vec!["Finder", "Safari", "Preview"]);
        assert!(shown[2].passed.is_empty() && shown[3].passed.is_empty() && shown[4].passed.is_empty());
        // Nothing was done on the way to Notes: the clicks and the key
        // that only changed windows do not count.
        assert!(shown[1].did.is_empty());
        // In Notes: a click into the note, marked on the picture it was
        // made on, and the typing.
        assert_eq!(shown[1].click, Some((0.5, 0.5)));
        assert_eq!(shown[2].did, vec![What::Click { x: 0.5, y: 0.5 }, What::Typed(12)]);
        // The click that then brought Mail to the front is not marked on
        // the picture of Notes; the one on Mail's button is, on Mail.
        assert_eq!(shown[2].click, None);
        assert!(shown[3].did.is_empty());
        assert_eq!(shown[3].click, Some((0.5, 0.5)));
        assert_eq!(shown[4].did, vec![What::Click { x: 0.5, y: 0.5 }]);
        // The first thing done after the start was on another screen.
        assert_eq!(shown[0].click, None);
    }

    #[test]
    fn a_page_that_was_only_in_front_is_not_one_the_task_uses() {
        // The recording begins with a news page in front. The person types
        // an address and works on the page that comes up.
        let (mut recording, prints) = recording(&["Safari", "Safari"], vec![typed(1.5, 12), click(3.2)]);
        for frame in &mut recording.frames[..2] {
            frame.page = Some("https://www.ft.com/markets".into());
        }
        for frame in &mut recording.frames[2..] {
            frame.page = Some("https://console.example.com/alerts".into());
        }
        let shown = select(&recording, &prints, 8);
        assert_eq!(shown[0].frame, 0, "the first picture is shown to the model all the same");
        let (apps, sites) = places_used(&recording, &shown);
        assert_eq!(apps, ["Safari"]);
        assert_eq!(sites, ["console.example.com"]);

        // Clicked on, it is one.
        let (mut recording, prints) = recording_of(&["Safari", "Safari"], vec![click(0.2), typed(1.5, 12)]);
        recording.frames[0].page = Some("https://www.ft.com/markets".into());
        recording.frames[1].page = Some("https://www.ft.com/markets".into());
        let shown = select(&recording, &prints, 8);
        assert!(places_used(&recording, &shown).1.contains(&"ft.com".to_string()), "{shown:?}");

        // Without a list of what was done, every picture's place counts.
        recording.has_events = false;
        let shown = select(&recording, &prints, 8);
        assert!(places_used(&recording, &shown).1.contains(&"ft.com".to_string()));
    }

    #[test]
    fn a_screen_that_changed_by_itself_is_stood_for_by_the_settled_picture() {
        // A click loads a page, which goes on changing twice by itself;
        // then something is typed.
        let (recording, prints) = recording(
            &["Safari", "Safari", "Safari", "Safari", "Safari"],
            vec![click(1.5), typed(7.5, 4), key(7.8, "return")],
        );
        let shown = select(&recording, &prints, 24);
        assert_eq!(frames(&shown), vec![0, 6, 8]);
        assert_eq!(shown[0].click, Some((0.5, 0.5)));
        assert_eq!(shown[1].did, vec![What::Click { x: 0.5, y: 0.5 }]);
        assert_eq!(shown[2].did, vec![What::Typed(4), What::Key("return".into())]);
        // Typing is not a click: nothing is marked on the picture before it.
        assert_eq!(shown[1].click, None);
    }

    #[test]
    fn without_a_list_of_what_was_done_every_frame_that_differs_is_shown() {
        let (mut recording, prints) = recording(&["A", "B", "C"], Vec::new());
        recording.has_events = false;
        assert_eq!(frames(&select(&recording, &prints, 24)), vec![0, 2, 4]);
        // With a list in which nothing was done, only the start and the end.
        recording.has_events = true;
        assert_eq!(frames(&select(&recording, &prints, 24)), vec![0, 4]);
    }

    #[test]
    fn with_too_many_pictures_what_led_to_a_dropped_one_is_told_with_the_next() {
        let apps = ["A"; 8];
        let events = (0..7).map(|screen| typed(screen as f64 * 2.0 + 1.5, screen + 1)).collect();
        let (recording, prints) = recording(&apps, events);
        assert_eq!(select(&recording, &prints, 24).len(), 8);
        let few = select(&recording, &prints, 4);
        assert_eq!(few.len(), 4);
        assert_eq!((few[0].frame, few[3].frame), (0, 14));
        // Nothing the person did is lost.
        let typed_in_all: u32 = few
            .iter()
            .flat_map(|picture| &picture.did)
            .map(|what| match what {
                What::Typed(count) => *count,
                _ => 0,
            })
            .sum();
        assert_eq!(typed_in_all, (1..=7).sum::<u32>());
    }

    #[test]
    fn a_recording_is_read_from_its_list_or_from_the_pictures_alone() {
        let folder = tempfile::tempdir().unwrap();
        for name in ["b.png", "a.png", "notes.txt"] {
            std::fs::write(folder.path().join(name), b"x").unwrap();
        }
        let plain = Recording::read(folder.path()).unwrap();
        assert!(!plain.has_events);
        let names: Vec<_> =
            plain.frames.iter().map(|frame| frame.file.file_name().unwrap().to_owned()).collect();
        assert_eq!(names, ["a.png", "b.png"]);

        std::fs::write(
            folder.path().join(MANIFEST),
            r#"{"screen": {"w": 1000, "h": 500}}
{"t": 0, "frame": "a.png", "app": "Safari", "page": "https://www.example.com/x"}
{"t": 1.5, "click": {"x": 250, "y": 250}}
{"t": 2.0, "typed": 7}
{"t": 2.2, "key": "return"}
{"t": 2.4, "scroll": {"x": 1, "y": 1}}
{"t": 3, "frame": "../../etc/b.png"}
{"t": 9, "something": "new"}
"#,
        )
        .unwrap();
        let listed = Recording::read(folder.path()).unwrap();
        assert!(listed.has_events);
        assert_eq!(listed.frames.len(), 2);
        assert_eq!(listed.frames[0].app.as_deref(), Some("Safari"));
        assert_eq!(place_of(&listed.frames[0]).as_deref(), Some("Safari (example.com)"));
        // A frame is a file of the recording's own folder, whatever the list says.
        assert_eq!(listed.frames[1].file, folder.path().join("b.png"));
        assert_eq!(
            listed.events.iter().map(|event| event.what.clone()).collect::<Vec<_>>(),
            vec![What::Click { x: 0.25, y: 0.5 }, What::Typed(7), What::Key("return".into()), What::Scroll]
        );
    }

    #[test]
    fn the_models_answer_becomes_a_task_and_what_is_not_one_is_refused() {
        let task = task_from(
            r#"Here it is:
{"name": " Weekly report ", "about": "Sends the numbers.", "steps": [{"text": "Open the dashboard"}, {"text": "Send the mail", "ask": true}, "Close the tab", {"text": "  "}], "apps": ["Safari", ""], "sites": ["dashboard.example", "not a site"]}"#,
        )
        .unwrap();
        assert_eq!(task.name, "Weekly report");
        assert_eq!(task.steps.len(), 3);
        assert!(!task.steps[0].ask && task.steps[1].ask && !task.steps[2].ask);
        assert_eq!(task.steps[2].text, "Close the tab");
        assert_eq!(task.apps, ["Safari"]);
        assert_eq!(task.sites, ["dashboard.example"]);
        assert_eq!(task.source, "recording");
        assert!(task.validate().is_ok());

        assert!(task_from("I could not tell what was done.").is_err());
        assert!(task_from(r#"{"name": "x", "steps": []}"#).is_err());
        assert_eq!(task_from(r#"{"steps": ["One thing"]}"#).unwrap().name, "Recorded task");
    }

    #[test]
    fn what_was_done_is_told_in_a_sentence_and_a_click_is_ringed() {
        let did =
            vec![What::Click { x: 0.1, y: 0.1 }, What::Typed(1), What::Key("return".into()), What::Scroll];
        assert_eq!(
            told(&did, true, None),
            "Then the person clicked where the red ring is on the picture above, then typed 1 character (which \
             ones was not recorded: read them from the next picture where they show), then pressed return."
        );
        assert!(told(&did, false, Some("Mail")).contains("clicked (the place is not shown)"));
        assert!(told(&[], false, None).starts_with("Nothing the person did was recorded here"));
        assert_eq!(told(&[], false, Some("Mail")), "Then the person brought Mail to the front.");

        let mut image = RgbImage::from_pixel(900, 600, Rgb([255, 255, 255]));
        ring(&mut image, 0.5, 0.5);
        // Red on the ring, untouched in its middle and away from it.
        assert_eq!(image.get_pixel(450 + 18, 300).0, [255, 30, 30]);
        assert_eq!(image.get_pixel(450, 300).0, [255, 255, 255]);
        assert_eq!(image.get_pixel(100, 100).0, [255, 255, 255]);
        // At the very edge it does not reach outside the picture.
        ring(&mut image, 0.0, 1.0);
        ring(&mut image, 1.0, 0.0);
    }
}
