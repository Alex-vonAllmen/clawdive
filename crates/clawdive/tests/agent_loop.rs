//! The agent loop against a scripted model, a recording desktop and a
//! scripted user. No network, no real screen.

use clawdive::agent::{Agent, Outcome, RunOptions};
use clawdive::config::{Config, Confirm, Coordinates, Preset, ToolMode};
use clawdive::desktop::mock::{Event, MockDesktop};
use clawdive::llm::{AssistantTurn, LlmError, Model, Part, Request, ToolCall, Turn};
use clawdive::ui::{Report, Ui};
use clawdive_core::action::{Action, Button, ModelPoint, Step};
use clawdive_core::geometry::ScreenPoint;
use clawdive_core::policy::Reason;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::VecDeque;

/// Replays canned replies and records every request it was sent.
struct ScriptedModel {
    replies: RefCell<VecDeque<Result<AssistantTurn, LlmError>>>,
    requests: RefCell<Vec<Vec<Turn>>>,
    systems: RefCell<Vec<String>>,
    tool_counts: RefCell<Vec<usize>>,
}

impl ScriptedModel {
    fn new(replies: Vec<Result<AssistantTurn, LlmError>>) -> ScriptedModel {
        ScriptedModel {
            replies: RefCell::new(replies.into()),
            requests: RefCell::new(Vec::new()),
            systems: RefCell::new(Vec::new()),
            tool_counts: RefCell::new(Vec::new()),
        }
    }

    fn calls(&self) -> usize {
        self.requests.borrow().len()
    }

    /// Turn `index` of the conversation sent with request `request`.
    fn turn(&self, request: usize, index: usize) -> Turn {
        self.requests.borrow()[request][index].clone()
    }
}

impl Model for ScriptedModel {
    fn complete(&self, request: &Request<'_>) -> Result<AssistantTurn, LlmError> {
        self.requests.borrow_mut().push(request.turns.to_vec());
        self.systems.borrow_mut().push(request.system.to_string());
        self.tool_counts.borrow_mut().push(request.tools.len());
        self.replies
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| Err(LlmError::Protocol("script exhausted".into())))
    }

    fn describe(&self) -> String {
        "scripted".into()
    }
}

/// Answers confirmations and questions from a script and records them.
#[derive(Default)]
struct ScriptedUi {
    confirm_answers: VecDeque<bool>,
    ask_answers: VecDeque<Option<String>>,
    confirmations: Vec<(String, Reason)>,
    questions: Vec<String>,
    reports: Vec<Report>,
}

impl Ui for ScriptedUi {
    fn confirm(&mut self, step: &Step, reason: Reason) -> bool {
        self.confirmations.push((step.action.describe(), reason));
        self.confirm_answers.pop_front().expect("unexpected confirmation prompt")
    }

    fn ask(&mut self, question: &str) -> Option<String> {
        self.questions.push(question.to_string());
        self.ask_answers.pop_front().expect("unexpected question")
    }

    fn report(&mut self, report: &Report) {
        self.reports.push(report.clone());
    }
}

fn call(arguments: Value) -> Result<AssistantTurn, LlmError> {
    calls(vec![arguments])
}

fn calls(arguments: Vec<Value>) -> Result<AssistantTurn, LlmError> {
    Ok(AssistantTurn {
        text: String::new(),
        tool_calls: arguments
            .into_iter()
            .enumerate()
            .map(|(index, arguments)| ToolCall {
                id: format!("call_{index}"),
                name: "computer".into(),
                arguments,
            })
            .collect(),
        raw: None,
    })
}

fn text(text: &str) -> Result<AssistantTurn, LlmError> {
    Ok(AssistantTurn { text: text.into(), tool_calls: Vec::new(), raw: None })
}

fn config() -> Config {
    let mut config = Config { model: Preset::Anthropic.model_config(), ..Config::default() };
    config.screen.settle_ms = 0;
    config
}

fn run(
    config: &Config,
    model: &ScriptedModel,
    desktop: &mut MockDesktop,
    ui: &mut ScriptedUi,
    options: RunOptions,
) -> Outcome {
    let mut agent = Agent { model, desktop, ui, config, options };
    agent.run("do the thing")
}

fn image_count(turns: &[Turn]) -> usize {
    turns
        .iter()
        .map(|turn| match turn {
            Turn::User(parts) | Turn::ToolResults { follow_up: parts, .. } => {
                parts.iter().filter(|part| matches!(part, Part::Image(_))).count()
            }
            Turn::Assistant(_) => 0,
        })
        .sum()
}

#[test]
fn clicks_types_and_finishes() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "open_app", "app": "Notes", "note": "Bring Notes forward"})),
        call(json!({"action": "click", "x": 728, "y": 409})),
        call(json!({"action": "type", "text": "hello"})),
        call(json!({"action": "done", "summary": "Typed hello in Notes."})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());

    assert_eq!(outcome, Outcome::Done { summary: "Typed hello in Notes.".into(), steps: 4 });
    assert_eq!(
        desktop.performed(),
        vec![
            &Action::OpenApp { app: "Notes".into() },
            &Action::Click { at: ModelPoint { x: 728, y: 409 }, button: Button::Left, count: 1 },
            &Action::Type { text: "hello".into() },
        ]
    );
    // One screenshot up front and one after each of the three actions.
    assert_eq!(desktop.captures(), 4);
    assert!(ui.confirmations.is_empty());

    // The click landed where the model pointed: the image is 1552x1008 for
    // this 3024x1964 mock screen, mapped to 1512x982 points.
    let click_point = desktop.events.iter().find_map(|event| match event {
        Event::Perform { action: Action::Click { .. }, points } => Some(points[0]),
        _ => None,
    });
    let frame_image = match &model.turn(0, 0) {
        Turn::User(parts) => match &parts[1] {
            Part::Image(image) => image.size,
            other => panic!("expected an image, got {other:?}"),
        },
        other => panic!("expected a user turn, got {other:?}"),
    };
    let expected_x = ((2 * 728 + 1) as u64 * 1512 / (2 * frame_image.w as u64)) as u32;
    let expected_y = ((2 * 409 + 1) as u64 * 982 / (2 * frame_image.h as u64)) as u32;
    assert_eq!(click_point, Some(ScreenPoint { x: expected_x, y: expected_y }));

    // History grows by exactly two turns per step and never rewrites.
    let requests = model.requests.borrow();
    assert_eq!(requests.iter().map(Vec::len).collect::<Vec<_>>(), vec![1, 3, 5, 7]);
    for pair in requests.windows(2) {
        assert_eq!(pair[0][..], pair[1][..pair[0].len()], "earlier turns changed");
    }
    assert_eq!(image_count(&requests[3]), 4);
    // The system prompt and tool list are fixed for the run.
    assert!(model.systems.borrow().windows(2).all(|pair| pair[0] == pair[1]));
    assert_eq!(*model.tool_counts.borrow(), vec![1, 1, 1, 1]);
}

#[test]
fn consequential_action_runs_only_after_approval() {
    let script = || {
        ScriptedModel::new(vec![
            call(json!({"action": "key", "keys": "cmd+return", "note": "Send the email"})),
            call(json!({"action": "done", "summary": "finished"})),
        ])
    };

    // Approved: the key press happens.
    let model = script();
    let mut desktop = MockDesktop::new();
    desktop.front = Some("com.apple.mail".into());
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Done { .. }));
    assert_eq!(desktop.performed(), vec![&Action::Key { keys: "cmd+return".into() }]);
    assert_eq!(ui.confirmations, vec![("press cmd+return".to_string(), Reason::SendShortcut)]);
    // Focus goes back to the app that was in front before the prompt, and
    // only then does the key press happen.
    let activate = desktop.events.iter().position(|e| *e == Event::Activate("com.apple.mail".into()));
    let perform = desktop.events.iter().position(|e| matches!(e, Event::Perform { .. }));
    assert!(activate.is_some() && activate < perform);

    // Declined: nothing reaches the desktop and the model is told.
    let model = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Done { .. }));
    assert!(desktop.performed().is_empty());
    let requests = model.requests.borrow();
    match &requests[1][2] {
        Turn::ToolResults { results, follow_up } => {
            assert!(results[0].is_error);
            assert!(results[0].text.contains("declined"));
            assert!(follow_up.is_empty());
        }
        other => panic!("expected tool results, got {other:?}"),
    }
}

#[test]
fn model_declared_actions_and_shell_commands_are_gated() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": 5, "y": 5, "consequential": true})),
        call(json!({"action": "type", "text": "sudo rm -rf /tmp/x"})),
        call(json!({"action": "type", "text": "harmless"})),
        call(json!({"action": "done"})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: [false, false].into(), ..ScriptedUi::default() };
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Done { steps: 4, .. }));
    assert_eq!(desktop.performed(), vec![&Action::Type { text: "harmless".into() }]);
    let reasons: Vec<Reason> = ui.confirmations.iter().map(|(_, reason)| *reason).collect();
    assert_eq!(reasons, vec![Reason::DeclaredByModel, Reason::ShellCommand]);
}

#[test]
fn confirm_modes() {
    let script = || {
        ScriptedModel::new(vec![
            call(json!({"action": "click", "x": 1, "y": 1})),
            call(json!({"action": "key", "keys": "cmd+delete"})),
            call(json!({"action": "wait", "ms": 1})),
            call(json!({"action": "done"})),
        ])
    };

    // always: both desktop actions prompt, wait does not.
    let mut config_always = config();
    config_always.agent.confirm = Confirm::Always;
    let model = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: [true, false].into(), ..ScriptedUi::default() };
    run(&config_always, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(ui.confirmations.len(), 2);
    assert_eq!(ui.confirmations[0].1, Reason::EveryAction);
    assert_eq!(ui.confirmations[1].1, Reason::DeleteShortcut);
    assert_eq!(desktop.performed().len(), 1);

    // never: nothing prompts, everything runs.
    let mut config_never = config();
    config_never.agent.confirm = Confirm::Never;
    let model = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    run(&config_never, &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(ui.confirmations.is_empty());
    assert_eq!(desktop.performed().len(), 2);
}

#[test]
fn dry_run_executes_nothing() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": 1, "y": 1})),
        call(json!({"action": "type", "text": "x"})),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let options = RunOptions { dry_run: true, trace_dir: None };
    let outcome = run(&config(), &model, &mut desktop, &mut ui, options);
    assert!(matches!(outcome, Outcome::Done { .. }));
    assert!(desktop.performed().is_empty());
    let requests = model.requests.borrow();
    match &requests[1][2] {
        Turn::ToolResults { results, .. } => assert!(results[0].text.contains("Dry run")),
        other => panic!("expected tool results, got {other:?}"),
    }
}

#[test]
fn step_limit_stops_the_run() {
    let mut config = config();
    config.agent.max_steps = 3;
    let model =
        ScriptedModel::new((0..10).map(|_| call(json!({"action": "click", "x": 1, "y": 1}))).collect());
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(outcome, Outcome::StepLimit { steps: 3 });
    assert_eq!(model.calls(), 3);
    assert_eq!(desktop.performed().len(), 3);
}

#[test]
fn pointer_in_the_corner_stops_before_acting() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": 700, "y": 400})),
        call(json!({"action": "type", "text": "never typed"})),
    ]);
    let mut desktop = MockDesktop::new();
    // Before step 1 the pointer is mid-screen; before step 2 the user has
    // pushed it into the corner.
    desktop.pointer_script = [(600, 300), (0, 1)].into();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Stopped { steps: 1, .. }), "{outcome:?}");
    assert_eq!(desktop.performed().len(), 1);
}

#[test]
fn a_click_in_the_corner_by_the_agent_is_not_a_stop() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": 0, "y": 0})),
        call(json!({"action": "type", "text": "still typed"})),
        call(json!({"action": "done"})),
    ]);
    let mut desktop = MockDesktop::new();
    desktop.pointer_script = [(600, 300), (0, 0)].into();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Done { .. }), "{outcome:?}");
    assert_eq!(desktop.performed().len(), 2);
}

#[test]
fn stop_corner_can_be_disabled() {
    let mut config = config();
    config.agent.stop_corner = false;
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": 9, "y": 9})),
        call(json!({"action": "done"})),
    ]);
    let mut desktop = MockDesktop::new();
    desktop.pointer_script = [(0, 0)].into();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Done { .. }));
    assert_eq!(desktop.performed().len(), 1);
}

#[test]
fn invalid_actions_get_feedback_then_fail_after_three() {
    // One bad action followed by a good one recovers.
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": 1})),
        call(json!({"action": "done", "summary": "recovered"})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(outcome, Outcome::Done { summary: "recovered".into(), steps: 2 });
    match &model.turn(1, 2) {
        Turn::ToolResults { results, .. } => {
            assert!(results[0].is_error);
            assert!(results[0].text.contains("\"x\" and \"y\""));
        }
        other => panic!("expected tool results, got {other:?}"),
    }

    // Three in a row fail the run.
    let model = ScriptedModel::new((0..5).map(|_| call(json!({"action": "teleport"}))).collect());
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Failed { steps: 3, .. }), "{outcome:?}");
    assert!(desktop.performed().is_empty());
}

#[test]
fn only_the_first_of_several_tool_calls_runs_and_all_get_results() {
    let model = ScriptedModel::new(vec![
        calls(vec![json!({"action": "click", "x": 3, "y": 3}), json!({"action": "type", "text": "second"})]),
        call(json!({"action": "done"})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 1);
    match &model.turn(1, 2) {
        Turn::ToolResults { results, .. } => {
            assert_eq!(results.len(), 2);
            assert_eq!(results[0].call_id, "call_0");
            assert!(!results[0].is_error);
            assert_eq!(results[1].call_id, "call_1");
            assert!(results[1].is_error && results[1].text.contains("Skipped"));
        }
        other => panic!("expected tool results, got {other:?}"),
    }
}

#[test]
fn plain_text_is_nudged_once_then_taken_as_the_answer() {
    let model = ScriptedModel::new(vec![text("The screen shows a browser."), text("It shows a browser.")]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(outcome, Outcome::Done { summary: "It shows a browser.".into(), steps: 2 });
    match &model.turn(1, 2) {
        Turn::User(parts) => assert!(matches!(&parts[0], Part::Text(t) if t.contains("No action was taken"))),
        other => panic!("expected a user turn, got {other:?}"),
    }
}

#[test]
fn ask_relays_the_answer() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "ask", "question": "Which folder?"})),
        call(json!({"action": "ask", "question": "Sure?"})),
        call(json!({"action": "done"})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui =
        ScriptedUi { ask_answers: [Some("Downloads".to_string()), None].into(), ..ScriptedUi::default() };
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(ui.questions, vec!["Which folder?", "Sure?"]);
    let requests = model.requests.borrow();
    match (&requests[2][2], &requests[2][4]) {
        (Turn::ToolResults { results: first, .. }, Turn::ToolResults { results: second, .. }) => {
            assert_eq!(first[0].text, "The user answered: Downloads");
            assert_eq!(second[0].text, "The user did not answer.");
        }
        other => panic!("unexpected turns: {other:?}"),
    }
    assert!(desktop.performed().is_empty());
}

#[test]
fn a_failing_action_is_reported_to_the_model() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "open_app", "app": "Nonexistent"})),
        call(json!({"action": "done"})),
    ]);
    let mut desktop = MockDesktop::new();
    desktop.missing_apps = vec!["Nonexistent".into()];
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Done { .. }));
    match &model.turn(1, 2) {
        Turn::ToolResults { results, follow_up } => {
            assert!(results[0].is_error);
            assert!(results[0].text.contains("no application named"));
            // A fresh screenshot still follows, so the model can re-orient.
            assert!(follow_up.iter().any(|part| matches!(part, Part::Image(_))));
        }
        other => panic!("expected tool results, got {other:?}"),
    }
}

#[test]
fn model_errors_end_the_run() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": 1, "y": 1})),
        Err(LlmError::Refused("cyber: declined".into())),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    match outcome {
        Outcome::Failed { error, steps } => {
            assert!(error.contains("declined"));
            assert_eq!(steps, 1);
        }
        other => panic!("unexpected: {other:?}"),
    }
}

#[test]
fn json_mode_reads_actions_from_text_and_sends_no_tools() {
    let mut config = config();
    config.model.tool_mode = ToolMode::Json;
    config.model.coordinates = Coordinates::Normalized1000;
    let model = ScriptedModel::new(vec![
        text("I'll click the middle.\n```json\n{\"action\": \"click\", \"x\": 500, \"y\": 500}\n```"),
        text("{\"action\": \"done\", \"summary\": \"clicked\"}"),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(outcome, Outcome::Done { summary: "clicked".into(), steps: 2 });
    assert_eq!(*model.tool_counts.borrow(), vec![0, 0]);
    assert!(model.systems.borrow()[0].contains("exactly one JSON object"));

    // 500 on the 0-1000 grid is the middle of the 1512x982 screen.
    let point = desktop.events.iter().find_map(|event| match event {
        Event::Perform { points, .. } => points.first().copied(),
        _ => None,
    });
    let point = point.expect("a click was performed");
    assert!((754..=757).contains(&point.x) && (489..=492).contains(&point.y), "{point:?}");

    // Feedback arrives as a user turn with the new screenshot.
    match &model.turn(1, 2) {
        Turn::User(parts) => {
            assert!(matches!(&parts[0], Part::Text(t) if t == "Done."));
            assert!(parts.iter().any(|part| matches!(part, Part::Image(_))));
        }
        other => panic!("expected a user turn, got {other:?}"),
    }
}

#[test]
fn trace_dir_gets_screenshots_and_a_step_log() {
    let directory = tempfile::tempdir().unwrap();
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": 1, "y": 1})),
        call(json!({"action": "done"})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let options = RunOptions { dry_run: false, trace_dir: Some(directory.path().to_path_buf()) };
    run(&config(), &model, &mut desktop, &mut ui, options);
    assert!(directory.path().join("step-000.jpg").exists());
    assert!(directory.path().join("step-001.jpg").exists());
    let log = std::fs::read_to_string(directory.path().join("steps.log")).unwrap();
    assert!(log.contains("1\tclick at (1, 1)"));
    assert!(log.contains("2\tdone"));
}
