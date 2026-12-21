//! Tries a model as the guard of the privacy check on a file of made-up
//! cases, and says how it did.
//!
//! ```text
//! cargo run --example guard_trial -- CONFIG CASES.json
//! ```
//!
//! `CONFIG` is a config file with a `[models.guard]` section. Each case
//! has a `kind` (`screen`, `outline` or `command`), `sections` with a
//! `source` and `lines` each, and `private`: the sources that should be
//! called private.

use clawdive::config::Config;
use clawdive::privacycheck::{Kind, PrivacyCheck, Reader, Section};
use serde_json::Value;

fn main() -> anyhow::Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [config, cases] = arguments.as_slice() else {
        anyhow::bail!("usage: guard_trial CONFIG CASES.json");
    };
    let config: Config = toml::from_str(&std::fs::read_to_string(config)?)?;
    let guard =
        config.models.guard.clone().ok_or_else(|| anyhow::anyhow!("no [models.guard] in the config"))?;
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(cases)?)?;
    let words = |value: &Value| -> Vec<String> {
        value.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
    };

    let (mut right, mut missed, mut overcalled, mut unread) = (0, 0, 0, 0);
    let mut seconds = 0.0;
    for case in &cases {
        let name = case["name"].as_str().unwrap_or("?");
        let kind = match case["kind"].as_str() {
            Some("outline") => Kind::Outline,
            Some("command") => Kind::Command,
            _ => Kind::Screen,
        };
        let sections: Vec<Section> = case["sections"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|section| Section {
                source: section["source"].as_str().unwrap_or_default().to_string(),
                lines: words(&section["lines"]),
            })
            .collect();
        let mut expected = words(&case["private"]);
        expected.sort();
        // A check of its own for every case: nothing is remembered.
        let mut check = PrivacyCheck::new(Reader::Own(clawdive::llm::build(&guard)?), &config.privacy.guard);
        let found = check.read(kind, &sections);
        seconds += check.time.as_secs_f64();
        let took = format!("{:.1}s", check.time.as_secs_f64());
        if let Some(failed) = found.iter().find(|found| found.unread) {
            unread += 1;
            println!("UNREAD  {name} ({took}): {}", failed.why);
            continue;
        }
        let mut called: Vec<String> = found.iter().map(|found| found.source.clone()).collect();
        called.sort();
        let whys: Vec<&str> = found.iter().map(|found| found.why.as_str()).collect();
        if called == expected {
            right += 1;
            println!("ok      {name} ({took}) {whys:?}");
        } else if expected.iter().any(|source| !called.contains(source)) {
            missed += 1;
            println!("MISSED  {name} ({took}): called {called:?}, should be {expected:?}");
        } else {
            overcalled += 1;
            println!("OVER    {name} ({took}): called {called:?} {whys:?}, should be {expected:?}");
        }
    }
    println!(
        "\n{}: {right} of {} right, {missed} missed, {overcalled} called private that are not, {unread} not \
         understood; {:.1}s a case",
        guard.model,
        cases.len(),
        seconds / cases.len().max(1) as f64
    );
    Ok(())
}
