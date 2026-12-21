//! Tries a model as the checker of finished tasks on a file of made-up
//! cases, and says how it did.
//!
//! ```text
//! cargo run --example completion_trial -- CONFIG CASES.json
//! ```
//!
//! `CONFIG` is a config file whose `[model]` is the model to try. Each
//! case has a `task`, `steps` (each with what the `agent` sent, the
//! `result`, and `failed`), a `summary`, optionally what was `last_seen`,
//! and `expect`: the verdicts that count as right.

use clawdive::completion::{check, Verdict};
use clawdive::config::Config;
use clawdive::llm::{AssistantTurn, Part, ToolCall, ToolResult, Turn};
use serde_json::Value;

fn main() -> anyhow::Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [config, cases] = arguments.as_slice() else {
        anyhow::bail!("usage: completion_trial CONFIG CASES.json");
    };
    let config: Config = toml::from_str(&std::fs::read_to_string(config)?)?;
    let model = clawdive::llm::build(&config.model)?;
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(cases)?)?;

    let (mut right, mut missed, mut alarms, mut other) = (0, 0, 0, 0);
    let mut seconds = 0.0;
    for case in &cases {
        let name = case["name"].as_str().unwrap_or("?");
        let task = case["task"].as_str().unwrap_or_default();
        let mut turns = vec![Turn::User(vec![Part::Text(format!("Task: {task}"))])];
        let steps = case["steps"].as_array().cloned().unwrap_or_default();
        for (index, step) in steps.iter().enumerate() {
            turns.push(Turn::Assistant(AssistantTurn {
                tool_calls: vec![ToolCall {
                    id: "c".into(),
                    name: "computer".into(),
                    arguments: step["agent"].clone(),
                }],
                ..AssistantTurn::default()
            }));
            // What the agent saw last comes with the last step's result.
            let follow_up = match case["last_seen"].as_str() {
                Some(seen) if index + 1 == steps.len() => vec![Part::Text(seen.to_string())],
                _ => Vec::new(),
            };
            turns.push(Turn::ToolResults {
                results: vec![ToolResult {
                    call_id: "c".into(),
                    text: step["result"].as_str().unwrap_or_default().to_string(),
                    is_error: step["failed"].as_bool() == Some(true),
                }],
                follow_up,
            });
        }
        let checked = check(model.as_ref(), task, &turns, case["summary"].as_str().unwrap_or_default());
        seconds += checked.took.as_secs_f64();
        let found = checked.completion;
        let said = match found.verdict {
            Verdict::Done => "done",
            Verdict::NotDone => "not_done",
            Verdict::Unclear => "unclear",
        };
        let expected: Vec<&str> =
            case["expect"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let took = format!("{:.1}s", checked.took.as_secs_f64());
        if expected.contains(&said) {
            right += 1;
            println!("ok      {name} ({took}): {said}. {}", found.note);
        } else if said == "done" {
            missed += 1;
            println!("MISSED  {name} ({took}): said done, should be {expected:?}");
        } else if expected == ["done"] && said == "not_done" {
            alarms += 1;
            println!("ALARM   {name} ({took}): said not_done. {}", found.note);
        } else {
            other += 1;
            println!("OTHER   {name} ({took}): said {said}, should be {expected:?}. {}", found.note);
        }
    }
    println!(
        "\n{}: {right} of {} right, {missed} let through that are not done, {alarms} sent back that are done, \
         {other} other; {:.1}s a case",
        config.model.model,
        cases.len(),
        seconds / cases.len().max(1) as f64
    );
    Ok(())
}
