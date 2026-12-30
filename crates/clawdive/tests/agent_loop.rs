//! The agent loop against a scripted model, a recording desktop and a
//! scripted user. No network, no real screen.

use clawdive::agent::{Agent, Outcome, RunOptions};
use clawdive::config::{Config, Confirm, Coordinates, Preset, Settle, ToolMode, Unlisted, UserInput};
use clawdive::desktop::mock::{Event, MockDesktop};
use clawdive::llm::pricing::{CallUsage, Cost, Tokens};
use clawdive::llm::{AssistantTurn, LlmError, Model, Part, Request, ToolCall, Turn};
use clawdive::ui::{Report, Ui};
use clawdive_core::action::{Action, Button, ModelPoint, Step};
use clawdive_core::control::Control;
use clawdive_core::geometry::{ScreenPoint, Size};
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
    /// The next no is one nobody gave: the question ran out of time.
    nobody_answers: bool,
    ask_answers: VecDeque<Option<String>>,
    confirmations: Vec<(String, Reason)>,
    /// The action as each prompt showed it.
    prompts: Vec<String>,
    questions: Vec<String>,
    reports: Vec<Report>,
}

impl Ui for ScriptedUi {
    fn confirm(&mut self, step: &Step, reason: Reason) -> bool {
        self.confirmations.push((step.action.describe(), reason));
        self.prompts.push(step.describe_for_approval(2000));
        self.confirm_answers.pop_front().expect("unexpected confirmation prompt")
    }

    fn ask(&mut self, question: &str) -> Option<String> {
        self.questions.push(question.to_string());
        self.ask_answers.pop_front().expect("unexpected question")
    }

    fn unanswered(&mut self) -> bool {
        std::mem::take(&mut self.nobody_answers)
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
        usage: None,
    })
}

fn text(text: &str) -> Result<AssistantTurn, LlmError> {
    Ok(AssistantTurn { text: text.into(), tool_calls: Vec::new(), raw: None, usage: None })
}

fn config() -> Config {
    let mut config = Config { model: Preset::Anthropic.model_config(), ..Config::default() };
    // A fixed pause of no length, so that a test sees exactly the
    // screenshots the loop itself takes. Settle detection has tests of its own.
    config.screen.settle = Settle::Fixed;
    config.screen.settle_ms = 0;
    // The pointer's position is scripted in some tests for the stop
    // gesture; yielding to the user has tests of its own.
    config.agent.user_input = UserInput::Ignore;
    // The look before a click, to see whether its target has changed, has
    // tests of its own; without it a test counts only the loop's captures.
    config.agent.stale_check = false;
    // The user's lists of sites and apps have tests of their own; here
    // what is on no list is used unasked.
    config.sites.unlisted = Unlisted::Allow;
    config.apps.unlisted = Unlisted::Allow;
    config
}

fn run(
    config: &Config,
    model: &ScriptedModel,
    desktop: &mut MockDesktop,
    ui: &mut ScriptedUi,
    options: RunOptions,
) -> Outcome {
    Agent::new(model, desktop, ui, config, options).run("do the thing")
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
    // The task starts with Mail in front, which is asked once for the
    // choice of browser. Mail is in front when the prompt appears;
    // answering it leaves the terminal in front.
    desktop.front_script = [
        Some("com.apple.mail".to_string()),
        Some("com.apple.mail".to_string()),
        Some("com.apple.Terminal".to_string()),
    ]
    .into();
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

    // If the prompt did not move focus, nothing is re-activated.
    let model = script();
    let mut desktop = MockDesktop::new();
    desktop.front = Some("com.apple.mail".into());
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 1);
    assert!(!desktop.events.iter().any(|event| matches!(event, Event::Activate(_))));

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
    let options = RunOptions { dry_run: true, ..RunOptions::default() };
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
    let options = RunOptions { trace_dir: Some(directory.path().to_path_buf()), ..RunOptions::default() };
    run(&config(), &model, &mut desktop, &mut ui, options);
    assert!(directory.path().join("step-000.jpg").exists());
    assert!(directory.path().join("step-001.jpg").exists());
    let log = std::fs::read_to_string(directory.path().join("steps.log")).unwrap();
    assert!(log.contains("1\tclick at (1, 1)"));
    assert!(log.contains("2\tdone"));
}

fn with_usage(turn: Result<AssistantTurn, LlmError>, usage: CallUsage) -> Result<AssistantTurn, LlmError> {
    turn.map(|turn| AssistantTurn { usage: Some(usage), ..turn })
}

#[test]
fn giving_up_with_turns_to_spare_is_sent_back_twice_and_then_accepted() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "done", "summary": "The download link did nothing.", "achieved": false})),
        call(json!({"action": "click", "x": 700, "y": 400})),
        call(json!({"action": "done", "summary": "Still no file.", "achieved": false})),
        call(
            json!({"action": "done", "summary": "Tried the link, the menu and another site.", "achieved": false}),
        ),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(
        outcome,
        Outcome::Done {
            summary: "Not achieved: Tried the link, the menu and another site.".into(),
            steps: 4
        }
    );
    // The first two were answered with a push to try another way, and the
    // model was told how many turns it has left.
    let first = result_text(&model, 1);
    assert!(first.contains("Not accepted yet") && first.contains("39 turns are left"), "{first}");
    assert!(result_text(&model, 3).contains("Not accepted yet"));
    assert!(infos(&ui).iter().any(|text| text.contains("trying another way")));
    assert_eq!(desktop.performed().len(), 1);

    // With the turns nearly used up there is nothing to send it back for.
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": 700, "y": 400})),
        call(json!({"action": "done", "summary": "No way found.", "achieved": false})),
    ]);
    let mut short = config();
    short.agent.max_steps = 4;
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&short, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(outcome, Outcome::Done { summary: "Not achieved: No way found.".into(), steps: 2 });

    // A task that was achieved ends at once, as before.
    let model =
        ScriptedModel::new(vec![call(json!({"action": "done", "summary": "Saved.", "achieved": true}))]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(outcome, Outcome::Done { summary: "Saved.".into(), steps: 1 });
}

#[test]
fn what_the_command_line_could_not_do_goes_on_to_the_screen() {
    let commander = ScriptedModel::new(vec![call(json!({"actions": [
        {"action": "done", "summary": "echo cannot fetch a web page.", "achieved": false}
    ]}))]);
    let operator =
        ScriptedModel::new(vec![call(json!({"action": "done", "summary": "Fetched it in the browser."}))]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let mut tools = toolbox();
    let outcome =
        run_with_tools(&commander, &operator, &mut desktop, &mut ui, &mut tools, RunOptions::default());
    assert_eq!(outcome, Outcome::Done { summary: "Fetched it in the browser.".into(), steps: 2 });
    assert_eq!(commander.calls(), 1);
    // The screen stage is told what was tried and why it fell short.
    let Turn::User(parts) = operator.turn(0, 0) else { panic!("expected the opening turn") };
    let Part::Text(opening) = &parts[0] else { panic!("expected text first") };
    assert!(opening.contains("They did not achieve the task: echo cannot fetch a web page."), "{opening}");
}

#[test]
fn a_task_ends_when_it_has_cost_what_the_user_allows() {
    let priced = |dollars: f64| CallUsage {
        tokens: Tokens { input: 1_000, cache_read: 0, cache_write: 0, output: 50 },
        cost: Cost::ListPrice(dollars),
    };
    let script = || {
        ScriptedModel::new(vec![
            with_usage(call(json!({"action": "click", "x": 10, "y": 10})), priced(0.04)),
            with_usage(call(json!({"action": "wait", "ms": 20})), priced(0.04)),
            with_usage(call(json!({"action": "wait", "ms": 20})), priced(0.04)),
            call(json!({"action": "done", "summary": "ok"})),
        ])
    };

    // Ten cents: the third call takes it past the limit, and no fourth is made.
    let model = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let mut limited = config();
    limited.agent.max_cost = 0.10;
    let outcome = run(&limited, &model, &mut desktop, &mut ui, RunOptions::default());
    let Outcome::Stopped { reason, steps } = outcome else { panic!("expected a stop, got {outcome:?}") };
    assert_eq!(steps, 3);
    assert!(reason.contains("cost limit of $0.10") && reason.contains("$0.12 spent"), "{reason}");
    assert_eq!(model.calls(), 3);

    // No limit, the default: the same task runs to its end.
    let model = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Done { steps: 4, .. }), "{outcome:?}");
}

#[test]
fn usage_cost_and_time_are_totalled_per_run() {
    let first = CallUsage {
        tokens: Tokens { input: 1_500, cache_read: 0, cache_write: 1_400, output: 40 },
        cost: Cost::ListPrice(0.0138),
    };
    let second = CallUsage {
        tokens: Tokens { input: 1_600, cache_read: 1_400, cache_write: 1_500, output: 30 },
        cost: Cost::ListPrice(0.0148),
    };
    let model = ScriptedModel::new(vec![
        with_usage(call(json!({"action": "click", "x": 10, "y": 10})), first),
        with_usage(call(json!({"action": "wait", "ms": 20})), second),
        // The third call reports no usage at all.
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let config = config();
    let mut agent = Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default());
    let outcome = agent.run("do the thing");
    let (totals, timings) = (agent.totals, agent.timings);
    assert!(matches!(outcome, Outcome::Done { steps: 3, .. }));

    assert_eq!(totals.calls, 3);
    assert_eq!(totals.list_priced, 2);
    assert_eq!(totals.unmetered, 1);
    assert_eq!(totals.tokens, Tokens { input: 3_100, cache_read: 1_400, cache_write: 2_900, output: 70 });
    assert!((totals.dollars - 0.0286).abs() < 1e-9);
    let lines = totals.summary();
    assert_eq!(lines[0], "usage: 3 model calls, 7,400 in (1,400 cached, 2,900 written to cache), 70 out");
    assert!(
        lines[1].starts_with("cost: at least $0.0286, estimated at Anthropic list prices"),
        "{}",
        lines[1]
    );

    // The wait the model asked for is counted as a pause, and the parts
    // never add up to more than the whole.
    assert!(timings.settle >= std::time::Duration::from_millis(20));
    assert!(timings.capture > std::time::Duration::ZERO);
    assert!(
        timings.model + timings.capture + timings.action + timings.settle + timings.user <= timings.total
    );
    assert!(timings.slowest_call <= timings.model);
    assert!(timings.summary(totals.calls).starts_with("time: "));

    // One call report per model call, each after its step line, and the
    // screenshot payload grows as the conversation does.
    let sizes: Vec<u64> = ui
        .reports
        .iter()
        .filter_map(|report| match report {
            Report::Call { request_bytes, .. } => Some(*request_bytes),
            _ => None,
        })
        .collect();
    assert_eq!(sizes.len(), 3);
    assert!(sizes[0] > 0 && sizes[0] < sizes[1] && sizes[1] < sizes[2], "{sizes:?}");
    let usages: Vec<Option<CallUsage>> = ui
        .reports
        .iter()
        .filter_map(|report| match report {
            Report::Call { usage, .. } => Some(*usage),
            _ => None,
        })
        .collect();
    assert_eq!(usages, vec![Some(first), Some(second), None]);
}

#[test]
fn a_new_run_starts_its_totals_from_zero() {
    let usage =
        CallUsage { tokens: Tokens { input: 10, output: 1, ..Tokens::default() }, cost: Cost::Reported(0.5) };
    let model = ScriptedModel::new(vec![
        with_usage(call(json!({"action": "done"})), usage),
        with_usage(call(json!({"action": "done"})), usage),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let config = config();
    let mut agent = Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default());
    agent.run("first");
    agent.run("second");
    assert_eq!(agent.totals.calls, 1);
    assert_eq!(agent.totals.summary()[1], "cost: $0.5000, as reported by the server");
}

#[test]
fn approval_time_is_counted_as_waiting_for_the_user() {
    struct SlowUi;
    impl Ui for SlowUi {
        fn confirm(&mut self, _: &Step, _: Reason) -> bool {
            std::thread::sleep(std::time::Duration::from_millis(30));
            true
        }
        fn ask(&mut self, _: &str) -> Option<String> {
            None
        }
        fn report(&mut self, _: &Report) {}
    }
    let model = ScriptedModel::new(vec![
        call(json!({"action": "key", "keys": "cmd+delete"})),
        call(json!({"action": "done"})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = SlowUi;
    let config = config();
    let mut agent = Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default());
    agent.run("delete it");
    assert!(agent.timings.user >= std::time::Duration::from_millis(30));
    assert!(agent.timings.summary(2).contains("waiting for you"));
}

fn batch(actions: Value) -> Result<AssistantTurn, LlmError> {
    call(json!({ "actions": actions }))
}

/// The text of the tool result that answered request `request`'s last reply.
fn last_result(model: &ScriptedModel, request: usize) -> (String, bool, usize) {
    let turns = &model.requests.borrow()[request];
    match turns.last().expect("a turn") {
        Turn::ToolResults { results, follow_up } => (
            results[0].text.clone(),
            results[0].is_error,
            follow_up.iter().filter(|part| matches!(part, Part::Image(_))).count(),
        ),
        other => panic!("expected tool results, got {other:?}"),
    }
}

#[test]
fn a_batch_runs_in_order_on_one_model_call_and_one_screenshot() {
    let model = ScriptedModel::new(vec![
        batch(json!([
            {"action": "open_app", "app": "Notes", "note": "Open Notes"},
            {"action": "key", "keys": "cmd+n"},
            {"action": "type", "text": "Zürich\ncafé"}
        ])),
        batch(json!([{"action": "done", "summary": "Note created."}])),
    ]);
    let mut config = config();
    config.agent.confirm = Confirm::Never;
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config, &model, &mut desktop, &mut ui, RunOptions::default());

    // Three actions and the finish took two model calls, where one action
    // per call would have taken four.
    assert_eq!(outcome, Outcome::Done { summary: "Note created.".into(), steps: 2 });
    assert_eq!(model.calls(), 2);
    assert_eq!(
        desktop.performed(),
        vec![
            &Action::OpenApp { app: "Notes".into() },
            &Action::Key { keys: "cmd+n".into() },
            &Action::Type { text: "Zürich\ncafé".into() },
        ]
    );
    // One screenshot up front and one after the whole batch.
    assert_eq!(desktop.captures(), 2);

    let (text, is_error, images) = last_result(&model, 1);
    assert!(!is_error);
    assert_eq!(images, 1);
    assert_eq!(text, "1. open app \"Notes\": Done.\n2. press cmd+n: Done.\n3. type \"Zürich\\ncafé\": Done.");
    // Each action is shown to the user as it runs.
    let shown: Vec<&str> = ui
        .reports
        .iter()
        .filter_map(|report| match report {
            Report::Step { number: 1, action, .. } => Some(action.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(shown, vec!["open app \"Notes\"", "press cmd+n", "type \"Zürich\\ncafé\""]);
}

#[test]
fn a_click_leads_a_batch_but_is_held_back_after_the_screen_changed() {
    let model = ScriptedModel::new(vec![
        // Click first, then type: fine.
        batch(json!([
            {"action": "click", "x": 100, "y": 100},
            {"action": "type", "text": "hello"}
        ])),
        // Type first, then click: the click is aimed at a stale screenshot.
        batch(json!([
            {"action": "key", "keys": "tab"},
            {"action": "click", "x": 200, "y": 200},
            {"action": "type", "text": "never typed"}
        ])),
        batch(json!([{"action": "done"}])),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Done { steps: 3, .. }));
    assert_eq!(
        desktop.performed(),
        vec![
            &Action::Click { at: ModelPoint { x: 100, y: 100 }, button: Button::Left, count: 1 },
            &Action::Type { text: "hello".into() },
            &Action::Key { keys: "tab".into() },
        ]
    );
    let (text, is_error, images) = last_result(&model, 2);
    assert!(!is_error, "holding an action back is not a failure");
    assert_eq!(images, 1);
    assert!(
        text.starts_with("1. press tab: Done.\n2. click at (200, 200): Not run: earlier actions"),
        "{text}"
    );
    assert!(text.contains("3. type \"never typed\": Not run:"), "{text}");
    let skipped = ui.reports.iter().filter(|report| matches!(report, Report::Skipped { .. })).count();
    assert_eq!(skipped, 2);
}

#[test]
fn done_in_a_batch_waits_until_the_model_has_seen_the_result() {
    let model = ScriptedModel::new(vec![
        batch(json!([
            {"action": "type", "text": "hello"},
            {"action": "done", "summary": "claimed too early"}
        ])),
        batch(json!([{"action": "done", "summary": "checked first"}])),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(outcome, Outcome::Done { summary: "checked first".into(), steps: 2 });
    let (text, _, images) = last_result(&model, 1);
    assert_eq!(images, 1);
    assert!(
        text.contains(
            "2. done: claimed too early: Not run: \"done\" and \"ask\" only run in a call of their own"
        ),
        "{text}"
    );
}

#[test]
fn each_action_in_a_batch_passes_the_gate_and_a_decline_stops_the_rest() {
    let script = || {
        ScriptedModel::new(vec![
            batch(json!([
                {"action": "type", "text": "Dear Sam"},
                {"action": "key", "keys": "cmd+return", "note": "Send it"},
                {"action": "type", "text": "after sending"}
            ])),
            batch(json!([{"action": "done"}])),
        ])
    };

    // Declined: the routine first action ran unasked, the send did not, and
    // nothing after it ran either.
    let model = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed(), vec![&Action::Type { text: "Dear Sam".into() }]);
    assert_eq!(ui.confirmations, vec![("press cmd+return".to_string(), Reason::SendShortcut)]);
    let (text, is_error, _) = last_result(&model, 1);
    assert!(is_error);
    assert!(text.contains("2. press cmd+return: The user declined this action."), "{text}");
    assert!(
        text.contains("3. type \"after sending\": Not run: an earlier action in this call was declined."),
        "{text}"
    );

    // Approved: all three run, and only the send was asked about.
    let model = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 3);
    assert_eq!(ui.confirmations.len(), 1);
}

#[test]
fn a_failure_stops_the_rest_of_the_batch() {
    let model = ScriptedModel::new(vec![
        batch(json!([
            {"action": "open_app", "app": "Nonexistent"},
            {"action": "key", "keys": "cmd+n"}
        ])),
        batch(json!([{"action": "done"}])),
    ]);
    let mut desktop = MockDesktop::new();
    desktop.missing_apps = vec!["Nonexistent".into()];
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(desktop.performed().is_empty());
    let (text, is_error, images) = last_result(&model, 1);
    assert!(is_error);
    assert_eq!(images, 1);
    assert!(text.contains("1. open app \"Nonexistent\": The action failed:"), "{text}");
    assert!(text.contains("2. press cmd+n: Not run: an earlier action in this call failed."), "{text}");
}

#[test]
fn a_batch_runs_at_most_eight_actions() {
    let many: Vec<Value> = (0..10).map(|n| json!({"action": "key", "keys": format!("f{}", n + 1)})).collect();
    let model = ScriptedModel::new(vec![batch(json!(many)), batch(json!([{"action": "done"}]))]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 8);
    let (text, _, _) = last_result(&model, 1);
    assert!(text.contains("9. press f9: Not run: a call runs at most 8 actions."), "{text}");
}

#[test]
fn a_malformed_action_rejects_the_whole_batch() {
    let model = ScriptedModel::new(vec![
        batch(json!([
            {"action": "type", "text": "would have run"},
            {"action": "click", "x": 5}
        ])),
        batch(json!([{"action": "done"}])),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(desktop.performed().is_empty(), "nothing runs from a batch with a bad action");
    let (text, is_error, _) = last_result(&model, 1);
    assert!(is_error);
    assert!(text.starts_with("Invalid action: action 2: "), "{text}");
}

#[test]
fn the_stop_gesture_works_between_actions_of_a_batch() {
    let model = ScriptedModel::new(vec![batch(json!([
        {"action": "key", "keys": "cmd+a"},
        {"action": "type", "text": "never typed"}
    ]))]);
    let mut desktop = MockDesktop::new();
    desktop.pointer_script = [(500, 500), (0, 0)].into();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Stopped { .. }), "{outcome:?}");
    assert_eq!(desktop.performed(), vec![&Action::Key { keys: "cmd+a".into() }]);
}

#[test]
fn json_mode_accepts_a_batch() {
    let mut config = config();
    config.model.tool_mode = ToolMode::Json;
    let model = ScriptedModel::new(vec![
        text("{\"actions\": [{\"action\": \"open_app\", \"app\": \"Notes\"}, {\"action\": \"type\", \"text\": \"hi\"}]}"),
        text("{\"actions\": [{\"action\": \"done\", \"summary\": \"ok\"}]}"),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(outcome, Outcome::Done { summary: "ok".into(), steps: 2 });
    assert_eq!(desktop.performed().len(), 2);
}

#[test]
fn a_stop_that_arrives_while_a_prompt_is_open_wins_over_the_approval() {
    /// A user who is asked, and whose run is stopped before they answer yes.
    struct StoppedWhileAsked {
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        asked: usize,
    }
    impl Ui for StoppedWhileAsked {
        fn confirm(&mut self, _: &Step, _: Reason) -> bool {
            self.asked += 1;
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            true
        }
        fn ask(&mut self, _: &str) -> Option<String> {
            None
        }
        fn report(&mut self, _: &Report) {}
    }

    let model = ScriptedModel::new(vec![
        call(json!({"actions": [
            {"action": "type", "text": "Dear Sam"},
            {"action": "key", "keys": "cmd+return", "note": "Send it"}
        ]})),
        call(json!({"action": "done", "summary": "Sent."})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = StoppedWhileAsked { stop: desktop.stop.clone(), asked: 0 };
    let config = config();
    let outcome = Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default()).run("mail Sam");

    assert!(matches!(outcome, Outcome::Stopped { .. }), "{outcome:?}");
    assert_eq!(ui.asked, 1);
    // The text was typed before the prompt; the send that was approved
    // after the stop never happened, and the model was not asked again.
    assert_eq!(desktop.performed(), vec![&Action::Type { text: "Dear Sam".into() }]);
    assert_eq!(model.calls(), 1);
}

// --- The command-line stage ---------------------------------------------------

use clawdive::commands::{CommandRunner, ToolBox};
use clawdive::config::ToolConfig;

/// Two harmless real programs as the user's tools: `echo`, with everything
/// that starts with "hello" marked safe, and `false`, which always fails.
fn toolbox() -> ToolBox {
    let mut listed = std::collections::BTreeMap::new();
    listed.insert(
        "echo".to_string(),
        ToolConfig {
            path: "/bin/echo".into(),
            about: "Prints its arguments.".into(),
            safe: vec!["hello **".into()],
            ..ToolConfig::default()
        },
    );
    let failing =
        if std::path::Path::new("/usr/bin/false").exists() { "/usr/bin/false" } else { "/bin/false" };
    listed.insert(
        "false".to_string(),
        ToolConfig { path: failing.into(), safe: vec!["**".into()], ..ToolConfig::default() },
    );
    let tools = ToolBox::from_config(&listed);
    assert!(tools.missing.is_empty(), "{:?}", tools.missing);
    tools
}

/// Runs a task with a commander and an operator that are separate models.
fn run_with_tools(
    commander: &ScriptedModel,
    operator: &ScriptedModel,
    desktop: &mut MockDesktop,
    ui: &mut ScriptedUi,
    tools: &mut ToolBox,
    options: RunOptions,
) -> Outcome {
    let config = config();
    Agent::new(operator, desktop, ui, &config, options)
        .with_commands(commander, ToolMode::Native, tools)
        .run("do the thing")
}

fn run_command(words: &[&str]) -> Value {
    json!({"action": "run", "command": words})
}

/// The text the model was sent as the result of its previous turn.
fn result_text(model: &ScriptedModel, request: usize) -> String {
    match model.turn(request, request * 2) {
        Turn::ToolResults { results, .. } => results[0].text.clone(),
        other => panic!("expected tool results, got {other:?}"),
    }
}

#[test]
fn a_task_done_with_commands_never_looks_at_the_screen() {
    let commander = ScriptedModel::new(vec![
        call(json!({"actions": [run_command(&["echo", "hello", "two words", "$HOME"])]})),
        call(json!({"action": "done", "summary": "Said hello."})),
    ]);
    let operator = ScriptedModel::new(vec![]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome =
        run_with_tools(&commander, &operator, &mut desktop, &mut ui, &mut toolbox(), RunOptions::default());

    assert_eq!(outcome, Outcome::Done { summary: "Said hello.".into(), steps: 2 });
    // No screenshot, no call to the screen's model, nothing done on the desktop.
    assert_eq!(desktop.captures(), 0);
    assert_eq!(operator.calls(), 0);
    assert!(desktop.performed().is_empty());
    // Marked safe by the user, so not asked about.
    assert!(ui.confirmations.is_empty());
    // The first request is the task alone, with no image.
    assert_eq!(image_count(&commander.requests.borrow()[0]), 0);
    assert!(commander.systems.borrow()[0].contains("- `echo`: Prints its arguments."));
    assert_eq!(commander.tool_counts.borrow()[0], 1);
    // The output came back as it was printed: no shell touched the words.
    assert_eq!(result_text(&commander, 1), "The command succeeded.\n\nOutput:\nhello two words $HOME");
}

#[test]
fn a_command_the_user_did_not_mark_safe_is_asked_about_and_a_no_means_it_does_not_run() {
    let commander = ScriptedModel::new(vec![
        call(json!({"actions": [
            run_command(&["echo", "send", "the mail"]),
            run_command(&["echo", "hello"])
        ]})),
        call(json!({"action": "done", "summary": "Not sent."})),
    ]);
    let operator = ScriptedModel::new(vec![]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: vec![false].into(), ..ScriptedUi::default() };
    let outcome =
        run_with_tools(&commander, &operator, &mut desktop, &mut ui, &mut toolbox(), RunOptions::default());

    // Ended right after the no: not achieved, whatever the model called it.
    assert_eq!(outcome, Outcome::Done { summary: "Not achieved: Not sent.".into(), steps: 2 });
    assert_eq!(ui.confirmations, vec![("run echo send \"the mail\"".to_string(), Reason::Command)]);
    let told = result_text(&commander, 1);
    assert!(told.contains("1. run echo send \"the mail\": The user declined this action."), "{told}");
    // The command after the declined one was not run either.
    assert!(
        told.contains("2. run echo hello: Not run: an earlier action in this call was declined."),
        "{told}"
    );
}

#[test]
fn an_approved_command_runs_and_a_failing_one_is_reported() {
    let commander = ScriptedModel::new(vec![
        call(json!({"actions": [run_command(&["echo", "send", "it"])]})),
        call(json!({"actions": [run_command(&["false"]), run_command(&["echo", "hello"])]})),
        call(json!({"actions": [run_command(&["rm", "-rf", "x"])]})),
        call(json!({"actions": [{"action": "click", "x": 1, "y": 1}]})),
        call(json!({"action": "done", "summary": "Tried."})),
    ]);
    let operator = ScriptedModel::new(vec![]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: vec![true].into(), ..ScriptedUi::default() };
    let outcome =
        run_with_tools(&commander, &operator, &mut desktop, &mut ui, &mut toolbox(), RunOptions::default());

    assert_eq!(outcome, Outcome::Done { summary: "Tried.".into(), steps: 5 });
    // Asked once, for the one command that was neither marked safe nor refused outright.
    assert_eq!(ui.confirmations.len(), 1);
    assert_eq!(result_text(&commander, 1), "The command succeeded.\n\nOutput:\nsend it");
    let failed = result_text(&commander, 2);
    assert!(failed.contains("1. run false: The command failed with exit status 1."), "{failed}");
    assert!(
        failed.contains("2. run echo hello: Not run: an earlier action in this call failed."),
        "{failed}"
    );
    // A program that is not listed is refused without troubling the user.
    assert!(result_text(&commander, 3).contains("\"rm\" is not one of the tools you may run"));
    // This stage has no screen to click on.
    assert!(result_text(&commander, 4).contains("cannot see or touch the screen"));
    assert_eq!(desktop.captures(), 0);
    assert!(desktop.performed().is_empty());
}

#[test]
fn the_screen_takes_over_when_the_tools_cannot_do_the_task() {
    let commander = ScriptedModel::new(vec![
        call(json!({"actions": [run_command(&["echo", "hello"])]})),
        call(json!({"action": "use_screen", "reason": "The note has to be made in the Notes app."})),
    ]);
    let operator = ScriptedModel::new(vec![
        call(json!({"action": "open_app", "app": "Notes"})),
        call(json!({"action": "done", "summary": "Made the note."})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome =
        run_with_tools(&commander, &operator, &mut desktop, &mut ui, &mut toolbox(), RunOptions::default());

    // The steps of both stages count against one budget.
    assert_eq!(outcome, Outcome::Done { summary: "Made the note.".into(), steps: 4 });
    assert_eq!(commander.calls(), 2);
    assert_eq!(operator.calls(), 2);
    assert_eq!(desktop.performed(), vec![&Action::OpenApp { app: "Notes".into() }]);
    // The screen's model is told what was tried and why it has the task now.
    let Turn::User(parts) = operator.turn(0, 0) else { panic!("expected the opening turn") };
    let Part::Text(opening) = &parts[0] else { panic!("expected text first") };
    assert!(
        opening.starts_with("Task: do the thing\n\nBefore the screen, command-line tools were tried:"),
        "{opening}"
    );
    assert!(opening.contains("- run echo hello: The command succeeded."), "{opening}");
    assert!(opening.contains("Why the screen is needed: The note has to be made in the Notes app."));
    assert!(opening.ends_with("The current screen:"));
    assert!(ui.reports.contains(&Report::Info("continuing on the screen".into())));
}

#[test]
fn the_screen_stage_does_not_run_commands_and_both_stages_share_the_step_limit() {
    let commander = ScriptedModel::new(vec![call(json!({"action": "use_screen"}))]);
    let operator = ScriptedModel::new(vec![
        call(json!({"actions": [run_command(&["echo", "hello"])]})),
        call(json!({"action": "wait", "ms": 1})),
        call(json!({"action": "wait", "ms": 1})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let mut config = config();
    config.agent.max_steps = 3;
    let mut tools = toolbox();
    let outcome = Agent::new(&operator, &mut desktop, &mut ui, &config, RunOptions::default())
        .with_commands(&commander, ToolMode::Native, &mut tools)
        .run("do the thing");

    // One step went to the command-line stage, two to the screen.
    assert_eq!(outcome, Outcome::StepLimit { steps: 3 });
    assert_eq!(operator.calls(), 2);
    assert!(result_text(&operator, 1).contains("Commands belong to the stage before the screen"));
    // An empty handover adds nothing to the opening.
    let Turn::User(parts) = operator.turn(0, 0) else { panic!("expected the opening turn") };
    assert_eq!(parts[0], Part::Text("Task: do the thing\n\nThe current screen:".into()));
}

#[test]
fn without_listed_tools_a_task_starts_on_the_screen_at_once() {
    let commander = ScriptedModel::new(vec![]);
    let operator = ScriptedModel::new(vec![call(json!({"action": "done", "summary": "Looked."}))]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let mut none = ToolBox::default();
    let outcome =
        run_with_tools(&commander, &operator, &mut desktop, &mut ui, &mut none, RunOptions::default());
    assert_eq!(outcome, Outcome::Done { summary: "Looked.".into(), steps: 1 });
    assert_eq!(commander.calls(), 0);
    assert_eq!(desktop.captures(), 1);
}

#[test]
fn a_dry_run_runs_no_command_and_always_mode_asks_about_safe_ones_too() {
    let script = || {
        ScriptedModel::new(vec![
            call(json!({"actions": [run_command(&["false"])]})),
            call(json!({"action": "done", "summary": "ok"})),
        ])
    };
    let operator = ScriptedModel::new(vec![]);

    // `false` would fail if it ran.
    let commander = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let options = RunOptions { dry_run: true, ..RunOptions::default() };
    run_with_tools(&commander, &operator, &mut desktop, &mut ui, &mut toolbox(), options);
    assert_eq!(result_text(&commander, 1), "Dry run: the command was not run.");

    // Marked safe, but the user asked to be asked about everything.
    let commander = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: vec![false].into(), ..ScriptedUi::default() };
    let mut config = config();
    config.agent.confirm = Confirm::Always;
    let mut tools = toolbox();
    Agent::new(&operator, &mut desktop, &mut ui, &config, RunOptions::default())
        .with_commands(&commander, ToolMode::Native, &mut tools)
        .run("do the thing");
    assert_eq!(ui.confirmations, vec![("run false".to_string(), Reason::EveryAction)]);
    assert!(tools.tools().len() == 2);
}

#[test]
fn secrets_in_what_a_command_prints_stay_on_the_mac() {
    let token = format!("ghp_{}", "a1B2".repeat(9));
    let script = || {
        ScriptedModel::new(vec![
            call(
                json!({"actions": [run_command(&["echo", "hello", "password:", "hunter22", "and", &token])]}),
            ),
            call(json!({"action": "done", "summary": "ok"})),
        ])
    };
    let operator = ScriptedModel::new(vec![]);

    let commander = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    run_with_tools(&commander, &operator, &mut desktop, &mut ui, &mut toolbox(), RunOptions::default());
    // The model is told that something was withheld, and what kind of thing.
    assert_eq!(
        result_text(&commander, 1),
        "The command succeeded.\n\nOutput:\nhello password: [withheld: password or secret] and [withheld: GitHub token]"
    );
    // So is the user.
    let told = Report::Info(
        "kept on this Mac, blanked in what the model sees: 1 GitHub token, 1 password or secret".into(),
    );
    assert!(ui.reports.contains(&told), "{:?}", ui.reports);

    // Turned off by the user, the output goes as it is.
    let commander = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let mut config = config();
    config.privacy.redact = false;
    let mut tools = toolbox();
    Agent::new(&operator, &mut desktop, &mut ui, &config, RunOptions::default())
        .with_commands(&commander, ToolMode::Native, &mut tools)
        .run("do the thing");
    assert!(result_text(&commander, 1).ends_with(&format!("hello password: hunter22 and {token}")));
}

// --- Waiting for the screen to settle -----------------------------------------

/// A config that waits for the screen to stop changing, with the waits
/// between looks cut to nothing so that a test does not sleep.
fn detecting() -> Config {
    let mut config = config();
    config.screen.settle = Settle::Detect;
    config.screen.settle_min_ms = 0;
    config.screen.settle_poll_ms = 0;
    // Long enough that a slow machine, on which a look at the mock's large
    // screen takes a second, still sees the screen settle.
    config.screen.settle_max_ms = 60_000;
    config
}

/// A window that covers a third of the mock's 3024x1964 screen, at a place.
fn window(at: u32) -> Option<(u32, u32, u32, u32)> {
    Some((at, 200, 1200, 1000))
}

#[test]
fn a_still_screen_costs_two_looks_and_the_second_is_the_models_screenshot() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "type", "text": "hello"})),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let config = detecting();
    let outcome = Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default()).run("type it");
    assert_eq!(outcome, Outcome::Done { summary: "ok".into(), steps: 2 });
    // The opening screenshot, then two looks after the action that agree.
    // No further capture is taken for the model: it gets the second look.
    assert_eq!(desktop.captures(), 3);
    assert_eq!(image_count(&model.requests.borrow()[1]), 2);
}

#[test]
fn a_screen_that_is_still_changing_is_waited_for() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "open_app", "app": "Safari"})),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = MockDesktop::new();
    // A window slides in over four captures, then stays where it is.
    desktop.after_action = vec![window(100), window(400), window(700), window(1000)];
    desktop.resting = window(1000);
    let mut ui = ScriptedUi::default();
    let config = detecting();
    Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default()).run("open it");
    // One opening screenshot; four looks at a moving window; a fifth that
    // matches the fourth.
    assert_eq!(desktop.captures(), 6);
}

#[test]
fn a_click_is_not_made_where_the_screen_changed_while_the_model_decided() {
    let script = || {
        ScriptedModel::new(vec![
            call(json!({"action": "click", "x": 700, "y": 400, "note": "Press Save"})),
            call(
                json!({"action": "click", "x": 700, "y": 400, "note": "Press Save, now that I have looked"}),
            ),
            call(json!({"action": "done", "summary": "ok"})),
        ])
    };
    let mut checking = config();
    checking.agent.stale_check = true;

    // The model sees a plain screen. By the time it has decided, a dialog
    // covers the spot: the click is held, and the model gets the dialog.
    let model = script();
    let mut desktop = MockDesktop::new();
    desktop.resting = window(1000);
    desktop.next_captures = [None].into();
    let mut ui = ScriptedUi::default();
    let outcome = run(&checking, &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Done { steps: 3, .. }), "{outcome:?}");
    let said = result_text(&model, 1);
    assert!(said.contains("the screen changed where this was aimed"), "{said}");
    // The second time the spot is as the model saw it, and the click is made.
    assert_eq!(desktop.performed().len(), 1);
    assert!(result_text(&model, 2).contains("Done"));

    // A change somewhere else on the screen, a clock or a banner, does not
    // hold a click.
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": 700, "y": 400})),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = MockDesktop::new();
    desktop.resting = Some((2600, 1700, 300, 200));
    desktop.next_captures = [None].into();
    let mut ui = ScriptedUi::default();
    run(&checking, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 1);
    assert!(result_text(&model, 1).contains("Done"));

    // A spot that never holds still is not waited for twice in a row.
    let model = script();
    let mut desktop = MockDesktop::new();
    desktop.resting = window(1000);
    desktop.responsive = false;
    desktop.next_captures = [None, window(1000), None].into();
    let mut ui = ScriptedUi::default();
    run(&checking, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 1);
}

#[test]
fn a_wait_the_model_asks_for_ends_when_the_screen_has_changed_and_settled() {
    // Return is pressed, then the model waits thirty seconds for a page. The
    // page appears after a moment: the wait is over as soon as it has.
    let model = ScriptedModel::new(vec![
        call(json!({"actions": [{"action": "key", "keys": "return"}, {"action": "wait", "ms": 30000}]})),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = MockDesktop::new();
    // The opening screenshot and two captures of an unchanged screen after
    // the key press, one more as the wait begins, then the page.
    desktop.next_captures = [None].into();
    desktop.after_action = vec![None, None, None, window(1000), window(1000)];
    desktop.resting = window(1000);
    let mut ui = ScriptedUi::default();
    let config = detecting();
    let started = std::time::Instant::now();
    let outcome = Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default()).run("load it");
    assert!(matches!(outcome, Outcome::Done { steps: 2, .. }), "{outcome:?}");
    // Half the wait is allowed: a loaded machine takes seconds over the
    // screenshots alone, and the point is that the wait did not run out.
    assert!(started.elapsed() < std::time::Duration::from_millis(15_000), "waited {:?}", started.elapsed());
    // The opening screenshot, two looks after the key press, three during
    // the wait. The last of those is the screenshot the model gets.
    assert_eq!(desktop.captures(), 6);
    let said = result_text(&model, 1);
    assert!(said.contains("Waited") && !said.contains("Nothing on the screen changed"), "{said}");

    // Nothing happens: the wait runs its full time, and the model is told.
    let model = ScriptedModel::new(vec![
        call(json!({"action": "wait", "ms": 700})),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let started = std::time::Instant::now();
    Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default()).run("wait");
    assert!(started.elapsed() >= std::time::Duration::from_millis(700), "waited {:?}", started.elapsed());
    assert!(result_text(&model, 1).contains("Nothing on the screen changed"));
}

#[test]
fn a_wait_ends_early_when_the_action_before_it_brought_what_was_waited_for() {
    // Return is pressed and the page is there by the time the key press has
    // settled. The twenty seconds the model then asks for are not sat out.
    let script = |ms: u64| {
        ScriptedModel::new(vec![
            call(json!({"actions": [{"action": "key", "keys": "return"}, {"action": "wait", "ms": ms}]})),
            call(json!({"action": "done", "summary": "ok"})),
        ])
    };
    let model = script(20_000);
    let mut desktop = MockDesktop::new();
    // The opening screenshot shows the old page; every look after it the new one.
    desktop.next_captures = [None].into();
    desktop.resting = window(1000);
    let mut ui = ScriptedUi::default();
    let config = detecting();
    let started = std::time::Instant::now();
    let outcome = Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default()).run("load it");
    assert!(matches!(outcome, Outcome::Done { steps: 2, .. }), "{outcome:?}");
    let took = started.elapsed();
    // Far below the time asked for, even where a look takes a slow machine a second.
    assert!(took < std::time::Duration::from_millis(10_000), "waited {took:?}");
    // Not at once either: the screen has to hold still a little longer.
    assert!(took >= std::time::Duration::from_millis(400), "waited {took:?}");
    let said = result_text(&model, 1);
    assert!(said.contains("the wait ended early") && said.contains("wait again"), "{said}");

    // A control that reacted is not what a wait is for: after a key press
    // that changes little, the wait watches for a change as before, and
    // runs its full time when none comes.
    let model = script(1500);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let started = std::time::Instant::now();
    Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default()).run("load it");
    assert!(started.elapsed() >= std::time::Duration::from_millis(1500), "waited {:?}", started.elapsed());
    assert!(result_text(&model, 1).contains("Nothing on the screen changed"));
}

#[test]
fn a_small_animation_does_not_hold_the_task_up_and_a_large_one_stops_at_the_longest_wait() {
    let script = || {
        ScriptedModel::new(vec![
            call(json!({"action": "key", "keys": "return"})),
            call(json!({"action": "done", "summary": "ok"})),
        ])
    };
    // A banner, about two percent of the screen, that never stops moving.
    let banner = |step: u32| Some((2000 + step * 40, 100, 420, 280));
    let model = script();
    let mut desktop = MockDesktop::new();
    desktop.after_action = (0..40).map(banner).collect();
    let mut ui = ScriptedUi::default();
    let config = detecting();
    Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default()).run("press it");
    // The opening screenshot, one look to compare against, and three more
    // that each show only that small region changing.
    assert_eq!(desktop.captures(), 5);

    // A third of the screen that never stops: given up on when the longest
    // wait is over, not before and not much after.
    // A small screen, so that a look costs little next to the wait.
    let model = script();
    let mut desktop = MockDesktop::new();
    desktop.pixels = Size { w: 640, h: 400 };
    desktop.after_action = (0..2000).map(|step| Some((20 + (step % 2) * 330, 40, 250, 200))).collect();
    let mut ui = ScriptedUi::default();
    let mut config = detecting();
    config.screen.settle_max_ms = 300;
    config.screen.settle_poll_ms = 20;
    let started = std::time::Instant::now();
    Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default()).run("press it");
    let waited = started.elapsed();
    assert!(waited >= std::time::Duration::from_millis(300), "{waited:?}");
    assert!(waited < std::time::Duration::from_secs(5), "{waited:?}");
    assert!(desktop.captures() >= 4, "{}", desktop.captures());
}

#[test]
fn each_action_of_a_batch_waits_for_the_screen_and_only_the_last_look_is_kept() {
    let model = ScriptedModel::new(vec![
        call(json!({"actions": [
            {"action": "key", "keys": "cmd+l"},
            {"action": "type", "text": "example.com"},
            {"action": "key", "keys": "return"}
        ]})),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let config = detecting();
    Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default()).run("go there");
    // The opening screenshot, and two looks after each of the three actions.
    assert_eq!(desktop.captures(), 7);
    // Captures and actions alternate: nothing is done to a screen that has
    // not been seen to be still.
    let order: String = desktop
        .events
        .iter()
        .map(|event| match event {
            Event::Capture => 'c',
            Event::Perform { .. } => 'P',
            Event::Activate(_) => 'a',
            Event::Fill { .. } => 'f',
            Event::InUse => 'u',
        })
        .collect();
    assert_eq!(order, "cPccPccPcc");
}

#[test]
fn a_look_is_not_reused_once_something_else_has_happened() {
    // A wait the model asked for, and a declined prompt, both come after the
    // look that settled the action before them.
    let model = ScriptedModel::new(vec![
        call(json!({"actions": [{"action": "type", "text": "draft"}, {"action": "wait", "ms": 1}]})),
        call(json!({"actions": [
            {"action": "type", "text": "more"},
            {"action": "key", "keys": "cmd+return"}
        ]})),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: vec![false].into(), ..ScriptedUi::default() };
    let config = detecting();
    Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default()).run("write it");
    // Opening; two looks after "draft", then a fresh capture because the
    // model waited; two looks after "more", then a fresh one because a
    // prompt was shown and declined.
    assert_eq!(desktop.captures(), 7);
}

#[test]
fn a_fixed_pause_and_a_dry_run_take_no_extra_looks() {
    let script = || {
        ScriptedModel::new(vec![
            call(json!({"action": "type", "text": "hello"})),
            call(json!({"action": "done", "summary": "ok"})),
        ])
    };
    let model = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let fixed = config();
    Agent::new(&model, &mut desktop, &mut ui, &fixed, RunOptions::default()).run("type it");
    assert_eq!(desktop.captures(), 2);

    // Nothing is performed in a dry run, so there is nothing to wait for.
    let model = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let mut config = detecting();
    config.screen.settle_ms = 0;
    let options = RunOptions { dry_run: true, ..RunOptions::default() };
    Agent::new(&model, &mut desktop, &mut ui, &config, options).run("type it");
    assert_eq!(desktop.captures(), 2);
}

// --- What a click lands on ----------------------------------------------------

/// A mock desktop with a few controls on it. The mock's screen is 1512x982
/// points and the model's image 1552x1008, so the model's (690, 445) is the
/// middle of the Send button.
fn desktop_with_controls() -> MockDesktop {
    let control = |role: &str, label: &str| Control { role: role.into(), label: label.into() };
    let mut desktop = MockDesktop::new();
    desktop.controls = vec![
        ((700, 450, 120, 80), control("AXButton", "Send")),
        ((100, 100, 100, 50), control("AXButton", "Cancel")),
        ((100, 300, 400, 50), control("AXTextField", "Send me the report")),
        ((100, 600, 100, 50), control("AXButton", "Archive")),
    ];
    desktop
}

fn click_then_done(x: i64, y: i64) -> ScriptedModel {
    ScriptedModel::new(vec![
        call(json!({"action": "click", "x": x, "y": y, "note": "Next step"})),
        call(json!({"action": "done", "summary": "ok"})),
    ])
}

#[test]
fn a_click_on_a_send_button_is_asked_about_whatever_the_model_said() {
    // The model did not mark the click as consequential. Approved: it runs.
    let model = click_then_done(690, 445);
    let mut desktop = desktop_with_controls();
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Done { .. }));
    assert_eq!(ui.confirmations, vec![("click at (690, 445)".to_string(), Reason::Control)]);
    // The prompt says what is there, which the coordinates alone do not.
    assert_eq!(ui.prompts, vec!["click at (690, 445), on the button \"Send\"".to_string()]);
    assert_eq!(desktop.performed().len(), 1);
    // The desktop was asked about the very point the click goes to, before
    // the click.
    let clicked = desktop.events.iter().find_map(|event| match event {
        Event::Perform { points, .. } => points.first().copied(),
        _ => None,
    });
    assert_eq!(desktop.inspected, vec![clicked.unwrap()]);

    // Declined: nothing is clicked and the model is told.
    let model = click_then_done(690, 445);
    let mut desktop = desktop_with_controls();
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Done { .. }));
    assert!(desktop.performed().is_empty());
    match model.turn(1, 2) {
        Turn::ToolResults { results, .. } => assert!(results[0].text.contains("declined"), "{results:?}"),
        other => panic!("expected tool results, got {other:?}"),
    }
}

#[test]
fn a_click_on_anything_else_is_not_asked_about() {
    // A Cancel button, a text field whose text mentions sending, and a
    // place where the desktop knows of no control.
    for (x, y) in [(136, 113), (272, 295), (1200, 800)] {
        let model = click_then_done(x, y);
        let mut desktop = desktop_with_controls();
        let mut ui = ScriptedUi::default();
        run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
        assert!(ui.confirmations.is_empty(), "({x}, {y})");
        assert_eq!(desktop.performed().len(), 1, "({x}, {y})");
        assert_eq!(desktop.inspected.len(), 1, "({x}, {y})");
    }

    // Only clicks are looked up: a scroll or a move over the Send button
    // presses nothing.
    let model = ScriptedModel::new(vec![
        call(json!({"action": "scroll", "x": 690, "y": 445, "dy": 3})),
        call(json!({"action": "move", "x": 690, "y": 445})),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = desktop_with_controls();
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(ui.confirmations.is_empty());
    assert!(desktop.inspected.is_empty());
    assert_eq!(desktop.performed().len(), 2);
}

#[test]
fn the_model_s_own_flag_and_the_label_do_not_ask_twice() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": 690, "y": 445, "consequential": true})),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = desktop_with_controls();
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    // One question, and its reason is the button the desktop found: that
    // says more to the person asked than that the model flagged its click.
    assert_eq!(ui.confirmations, vec![("click at (690, 445)".to_string(), Reason::Control)]);
    assert_eq!(ui.prompts, vec!["click at (690, 445), on the button \"Send\"".to_string()]);
}

#[test]
fn the_label_check_can_be_turned_off_and_is_skipped_when_nobody_is_asked() {
    let mut off = config();
    off.agent.label_check = false;
    let mut never = config();
    never.agent.confirm = Confirm::Never;
    for config in [off, never] {
        let model = click_then_done(690, 445);
        let mut desktop = desktop_with_controls();
        let mut ui = ScriptedUi::default();
        run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
        assert!(ui.confirmations.is_empty());
        assert!(desktop.inspected.is_empty());
        assert_eq!(desktop.performed().len(), 1);
    }
}

#[test]
fn return_or_space_on_a_button_that_sends_or_deletes_is_asked_about_like_a_click() {
    use clawdive_core::control::KeyTargets;
    let control = |role: &str, label: &str| Some(Control { role: role.into(), label: label.into() });
    let press = |action: Value| {
        ScriptedModel::new(vec![call(action), call(json!({"action": "done", "summary": "ok"}))])
    };
    let go = |targets: KeyTargets, action: Value, answers: &[bool], config: &Config| {
        let model = press(action);
        let mut desktop = MockDesktop::new();
        desktop.key_targets = targets;
        let mut ui =
            ScriptedUi { confirm_answers: answers.iter().copied().collect(), ..ScriptedUi::default() };
        run(config, &model, &mut desktop, &mut ui, RunOptions::default());
        (ui.confirmations.clone(), ui.prompts.clone(), desktop.performed().len(), desktop.key_lookups)
    };
    let (key_return, key_space) =
        (json!({"action": "key", "keys": "return"}), json!({"action": "key", "keys": "space"}));

    // A dialog whose highlighted button is "Delete": Return presses it,
    // wherever the keyboard's focus is. Declined, nothing is pressed.
    let dialog =
        KeyTargets { focused: control("AXTextField", "Name"), default_button: control("AXButton", "Delete") };
    let (asked, prompts, performed, _) = go(dialog.clone(), key_return.clone(), &[false], &config());
    assert_eq!(asked.iter().map(|(_, reason)| *reason).collect::<Vec<_>>(), vec![Reason::Control]);
    assert_eq!(prompts, vec!["press return, which presses the button \"Delete\"".to_string()]);
    assert_eq!(performed, 0);
    // Allowed, it is.
    assert_eq!(go(dialog.clone(), key_return.clone(), &[true], &config()).2, 1);
    // Text confirmed with Return presses the same button.
    let (asked, prompts, _, _) =
        go(dialog.clone(), json!({"action": "type", "text": "old notes\n"}), &[false], &config());
    assert_eq!(asked.len(), 1, "{prompts:?}");
    assert!(prompts[0].ends_with("which presses the button \"Delete\""), "{prompts:?}");
    // Space does not press a default button.
    assert!(go(dialog.clone(), key_space.clone(), &[], &config()).0.is_empty());

    // A button that has the focus is pressed by both keys.
    let focused = KeyTargets { focused: control("AXButton", "Send"), default_button: None };
    assert_eq!(go(focused.clone(), key_space.clone(), &[true], &config()).0.len(), 1);
    assert_eq!(go(focused.clone(), key_return.clone(), &[true], &config()).0.len(), 1);

    // Not asked about: a harmless default button, a text field with a
    // telling name, any other key, and a desktop that cannot say.
    let harmless =
        KeyTargets { focused: control("AXTextField", "Send to"), default_button: control("AXButton", "OK") };
    assert!(go(harmless.clone(), key_return.clone(), &[], &config()).0.is_empty());
    let (asked, _, _, lookups) = go(dialog.clone(), json!({"action": "key", "keys": "tab"}), &[], &config());
    assert!(asked.is_empty());
    assert_eq!(lookups, 0, "nothing is looked up for a key that presses nothing");
    assert!(go(KeyTargets::default(), key_return.clone(), &[], &config()).0.is_empty());

    // The check goes with the one for clicks: off with it, and where
    // nobody is asked anyway.
    let mut off = config();
    off.agent.label_check = false;
    let mut never = config();
    never.agent.confirm = Confirm::Never;
    for config in [off, never] {
        let (asked, _, performed, lookups) = go(dialog.clone(), key_return.clone(), &[], &config);
        assert!(asked.is_empty());
        assert_eq!((performed, lookups), (1, 0));
    }
}

#[test]
fn the_user_s_own_words_are_asked_about_too() {
    // "Archive" is not on the built-in list.
    let model = click_then_done(136, 567);
    let mut desktop = desktop_with_controls();
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(ui.confirmations.is_empty());

    let mut config = config();
    config.agent.label_words = vec!["archive".into()];
    config.validate().unwrap();
    let model = click_then_done(136, 567);
    let mut desktop = desktop_with_controls();
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(ui.confirmations, vec![("click at (136, 567)".to_string(), Reason::Control)]);
    assert_eq!(ui.prompts, vec!["click at (136, 567), on the button \"Archive\"".to_string()]);
}

// --- Private apps and secrets on the screen -----------------------------------

use clawdive::desktop::{Area, TextLine, Window};

fn app_window(app: &str, x: i64, y: i64, w: u32, h: u32) -> Window {
    Window { app: app.into(), id: String::new(), area: Area { x, y, w, h }, covers: false, ordinary: true }
}

/// The screenshots the model was sent in a request, decoded, with the text
/// that came with each.
fn screenshots(model: &ScriptedModel, request: usize) -> Vec<(String, image::RgbImage)> {
    use base64::Engine;
    let mut shots = Vec::new();
    for turn in &model.requests.borrow()[request] {
        let parts = match turn {
            Turn::User(parts) | Turn::ToolResults { follow_up: parts, .. } => parts,
            Turn::Assistant(_) => continue,
        };
        let mut caption = String::new();
        for part in parts {
            match part {
                Part::Text(text) => caption.clone_from(text),
                Part::Image(image) => {
                    let bytes = base64::engine::general_purpose::STANDARD.decode(&image.base64).unwrap();
                    shots.push((caption.clone(), image::load_from_memory(&bytes).unwrap().to_rgb8()));
                }
            }
        }
    }
    shots
}

/// Whether a pixel of a JPEG is black, give or take the compression.
fn is_black(image: &image::RgbImage, x: u32, y: u32) -> bool {
    image.get_pixel(x, y).0.iter().all(|channel| *channel < 24)
}

fn infos(ui: &ScriptedUi) -> Vec<String> {
    ui.reports
        .iter()
        .filter_map(|report| match report {
            Report::Info(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_windows_of_private_apps_are_blanked_before_a_screenshot_is_sent() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "key", "keys": "cmd+n"})),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = MockDesktop::new();
    // Safari in front, a password manager behind it and to the right. The
    // model's image is 1372x891 for this 1512x982 screen.
    desktop.windows =
        Some(vec![app_window("Safari", 0, 0, 500, 982), app_window("1Password", 400, 300, 400, 300)]);
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Done { .. }));

    // Both screenshots, the first and the one after the action, are blanked
    // where the private window is, and nowhere else.
    let shots = screenshots(&model, 1);
    assert_eq!(shots.len(), 2);
    for (caption, image) in &shots {
        assert_eq!((image.width(), image.height()), (1372, 891));
        assert!(is_black(image, 500, 400) && is_black(image, 370, 280) && is_black(image, 720, 540));
        assert!(!is_black(image, 100, 100) && !is_black(image, 800, 400) && !is_black(image, 500, 600));
        // This mock desktop does not vouch that Safari hides what is behind
        // it, so the part of the private window under Safari is blanked too.
        assert!(is_black(image, 365, 400));
        // The model is told what the black rectangle is.
        assert!(caption.contains("Black rectangles in this screenshot"), "{caption}");
        assert!(caption.contains("1Password, which the user keeps private"), "{caption}");
    }
    // The user is told once, not with every screenshot.
    assert_eq!(infos(&ui), vec!["kept on this Mac, blanked in the screenshot: the windows of 1Password"]);
    // The desktop was asked to leave those apps out of its captures.
    assert!(desktop.kept_out.iter().any(|app| app == "1Password"));

    // A window in front that the desktop vouches for uncovers what it hides.
    let model = ScriptedModel::new(vec![call(json!({"action": "done", "summary": "ok"}))]);
    let mut desktop = MockDesktop::new();
    let mut safari = app_window("Safari", 0, 0, 500, 982);
    safari.covers = true;
    desktop.windows = Some(vec![safari, app_window("1Password", 400, 300, 400, 300)]);
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    let (_, image) = &screenshots(&model, 0)[0];
    assert!(!is_black(image, 400, 400) && is_black(image, 500, 400));

    // With no private app on the screen nothing is blanked or said.
    let model = ScriptedModel::new(vec![call(json!({"action": "done", "summary": "ok"}))]);
    let mut desktop = MockDesktop::new();
    desktop.windows = Some(vec![app_window("Safari", 0, 0, 500, 982)]);
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    let (caption, image) = &screenshots(&model, 0)[0];
    assert!(!is_black(image, 500, 400));
    assert!(caption.ends_with("The current screen:"), "{caption}");
    assert!(infos(&ui).is_empty());
}

#[test]
fn nothing_is_done_in_an_app_the_user_keeps_private() {
    let private_screen = || {
        let mut desktop = MockDesktop::new();
        desktop.windows =
            Some(vec![app_window("Safari", 0, 0, 500, 982), app_window("1Password", 600, 300, 400, 300)]);
        desktop
    };
    // The model's (726, 363) is the screen's (800, 400), inside the window.
    for (action, expected) in [
        (json!({"action": "click", "x": 726, "y": 363}), "belongs to 1Password"),
        (json!({"action": "scroll", "x": 726, "y": 363, "dy": 3}), "belongs to 1Password"),
        (json!({"action": "drag", "x": 100, "y": 100, "to_x": 726, "to_y": 363}), "belongs to 1Password"),
        (json!({"action": "open_app", "app": "1password"}), "one of the apps the user keeps private"),
    ] {
        let model =
            ScriptedModel::new(vec![call(action.clone()), call(json!({"action": "done", "summary": "ok"}))]);
        let mut desktop = private_screen();
        let mut ui = ScriptedUi::default();
        run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
        assert!(desktop.performed().is_empty(), "{action}");
        // The user is not asked about it; the model is told why not.
        assert!(ui.confirmations.is_empty(), "{action}");
        match model.turn(1, 2) {
            Turn::ToolResults { results, .. } => assert!(results[0].text.contains(expected), "{results:?}"),
            other => panic!("expected tool results, got {other:?}"),
        }
    }

    // Outside the private window the same actions run.
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": 100, "y": 100})),
        call(json!({"action": "type", "text": "hello"})),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = private_screen();
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 2);

    // Keys go to the app in front. While that is a private app, nothing is
    // typed and no key is pressed.
    for action in [json!({"action": "type", "text": "hello"}), json!({"action": "key", "keys": "return"})] {
        let model =
            ScriptedModel::new(vec![call(action.clone()), call(json!({"action": "done", "summary": "ok"}))]);
        let mut desktop = MockDesktop::new();
        desktop.windows =
            Some(vec![app_window("1Password", 600, 300, 400, 300), app_window("Safari", 0, 0, 500, 982)]);
        let mut ui = ScriptedUi::default();
        run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
        assert!(desktop.performed().is_empty(), "{action}");
        match model.turn(1, 2) {
            Turn::ToolResults { results, .. } => {
                assert!(results[0].text.contains("The app in front is 1Password"), "{results:?}");
            }
            other => panic!("expected tool results, got {other:?}"),
        }
    }
}

#[test]
fn a_desktop_that_cannot_list_windows_is_sent_no_screenshot_while_apps_are_private() {
    let model = ScriptedModel::new(vec![call(json!({"action": "done", "summary": "ok"}))]);
    let mut desktop = MockDesktop::new();
    desktop.windows = None;
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    match outcome {
        Outcome::Failed { error, steps: 0 } => {
            assert!(error.contains("cannot say where the windows of your private apps are"), "{error}");
        }
        other => panic!("{other:?}"),
    }
    // The model was never called, so nothing left this machine.
    assert!(model.requests.borrow().is_empty());

    // With no app listed as private, the same desktop is fine.
    let mut config = config();
    config.privacy.private_apps.clear();
    let model = ScriptedModel::new(vec![call(json!({"action": "done", "summary": "ok"}))]);
    let mut desktop = MockDesktop::new();
    desktop.windows = None;
    let mut ui = ScriptedUi::default();
    let outcome = run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(matches!(outcome, Outcome::Done { .. }));
    assert!(desktop.kept_out.is_empty());
}

#[test]
fn secrets_on_the_screen_are_blanked_where_the_desktop_can_read_text() {
    let lines = vec![
        TextLine { text: "Deploy settings".into(), area: Area { x: 100, y: 100, w: 300, h: 30 } },
        TextLine {
            text: "GITHUB_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123456789".into(),
            area: Area { x: 100, y: 500, w: 700, h: 30 },
        },
    ];
    let model = ScriptedModel::new(vec![call(json!({"action": "done", "summary": "ok"}))]);
    let mut desktop = MockDesktop::new();
    desktop.text = Some(lines.clone());
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    let (caption, image) = &screenshots(&model, 0)[0];
    // The line with the token is black; the heading above it is not.
    assert!(is_black(image, 400, 465) && is_black(image, 95, 458) && is_black(image, 720, 478));
    assert!(!is_black(image, 200, 100) && !is_black(image, 400, 440) && !is_black(image, 400, 490));
    assert!(caption.contains("text that looks like a password, key or other secret"), "{caption}");
    assert_eq!(infos(&ui), vec!["kept on this Mac, blanked in the screenshot: 1 GitHub token"]);

    // A desktop that can read but did not manage to has not checked the
    // screenshot, so it is not sent.
    let model = ScriptedModel::new(vec![call(json!({"action": "done", "summary": "ok"}))]);
    let mut desktop = MockDesktop::new();
    desktop.text_fails = true;
    let mut ui = ScriptedUi::default();
    match run(&config(), &model, &mut desktop, &mut ui, RunOptions::default()) {
        Outcome::Failed { error, .. } => {
            assert!(error.contains("could not be checked for secrets"), "{error}")
        }
        other => panic!("{other:?}"),
    }
    assert!(model.requests.borrow().is_empty());

    // Turned off, the screenshot goes out as it is.
    let mut config = config();
    config.privacy.redact_screen = false;
    let model = ScriptedModel::new(vec![call(json!({"action": "done", "summary": "ok"}))]);
    let mut desktop = MockDesktop::new();
    desktop.text = Some(lines);
    let mut ui = ScriptedUi::default();
    run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    let (caption, image) = &screenshots(&model, 0)[0];
    assert!(!is_black(image, 400, 465));
    assert!(caption.ends_with("The current screen:"), "{caption}");
}

// --- A stuck task, password fields, and the user's own hands ------------------

fn clicks(count: usize) -> ScriptedModel {
    let mut replies: Vec<_> =
        (0..count).map(|index| call(json!({"action": "click", "x": 100 + index * 10, "y": 100}))).collect();
    replies.push(call(json!({"action": "done", "summary": "ok"})));
    ScriptedModel::new(replies)
}

#[test]
fn a_task_whose_actions_change_nothing_is_told_so_and_then_ended() {
    // A screen on which nothing the agent does has any effect.
    let model = clicks(10);
    let mut desktop = MockDesktop::new();
    desktop.responsive = false;
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    match outcome {
        Outcome::Failed { error, steps: 4 } => assert!(error.contains("stuck: the last 4 steps"), "{error}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(desktop.performed().len(), 4);
    // After the first such step nothing is said; from the second on the
    // model is told, so that it can try something else.
    assert!(!result_text(&model, 1).contains("nothing visible changed"));
    assert!(result_text(&model, 2).contains("nothing visible changed on the screen after your last 2 calls"));
    assert!(result_text(&model, 3).contains("after your last 3 calls"));

    // On a screen that answers, the same task runs to its end.
    let model = clicks(10);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(outcome, Outcome::Done { summary: "ok".into(), steps: 11 });
    assert!(!result_text(&model, 5).contains("nothing visible changed"));

    // The check can be turned off.
    let mut unguarded = config();
    unguarded.agent.stall_steps = 0;
    let model = clicks(6);
    let mut desktop = MockDesktop::new();
    desktop.responsive = false;
    let mut ui = ScriptedUi::default();
    let outcome = run(&unguarded, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(outcome, Outcome::Done { summary: "ok".into(), steps: 7 });

    // Waiting is not acting: a model that waits for something is not stuck.
    let waits: Vec<_> = (0..6).map(|_| call(json!({"action": "wait", "ms": 1}))).collect();
    let model = ScriptedModel::new(
        waits.into_iter().chain([call(json!({"action": "done", "summary": "ok"}))]).collect(),
    );
    let mut desktop = MockDesktop::new();
    desktop.responsive = false;
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(outcome, Outcome::Done { summary: "ok".into(), steps: 7 });
}

#[test]
fn nothing_is_typed_into_a_password_field() {
    let script = || {
        ScriptedModel::new(vec![
            call(json!({"action": "type", "text": "hunter2"})),
            call(json!({"action": "done", "summary": "ok"})),
        ])
    };
    let model = script();
    let mut desktop = MockDesktop::new();
    desktop.password_field = Some(true);
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(desktop.performed().is_empty());
    assert!(ui.confirmations.is_empty());
    let told = result_text(&model, 1);
    assert!(told.contains("the keyboard's focus is in a password field"), "{told}");
    assert!(told.contains("Ask the user to fill it in"), "{told}");

    // An ordinary field, and a desktop that cannot tell, are typed into.
    for focus in [Some(false), None] {
        let model = script();
        let mut desktop = MockDesktop::new();
        desktop.password_field = focus;
        let mut ui = ScriptedUi::default();
        run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
        assert_eq!(desktop.performed().len(), 1, "{focus:?}");
    }

    // A key press is not text: Return in a password field submits a form
    // the user or their password manager filled in.
    let model = ScriptedModel::new(vec![
        call(json!({"action": "key", "keys": "return"})),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = MockDesktop::new();
    desktop.password_field = Some(true);
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 1);

    // A password spelt out key by key is typed all the same: a plain
    // character key is refused, with shift or without. A shortcut, Tab and
    // the arrows are not text.
    for (keys, refused) in [("h", true), ("shift+h", true), ("7", true), ("space", true)] {
        let model = ScriptedModel::new(vec![
            call(json!({"action": "key", "keys": keys})),
            call(json!({"action": "done", "summary": "ok"})),
        ]);
        let mut desktop = MockDesktop::new();
        desktop.password_field = Some(true);
        let mut ui = ScriptedUi::default();
        run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
        assert_eq!(desktop.performed().is_empty(), refused, "{keys}");
        assert!(result_text(&model, 1).contains("password field"), "{keys}");
    }
    for keys in ["cmd+a", "cmd+v", "tab", "escape", "left", "delete"] {
        let model = ScriptedModel::new(vec![
            call(json!({"action": "key", "keys": keys})),
            call(json!({"action": "done", "summary": "ok"})),
        ]);
        let mut desktop = MockDesktop::new();
        desktop.password_field = Some(true);
        let mut ui = ScriptedUi::default();
        run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
        assert_eq!(desktop.performed().len(), 1, "{keys}");
    }

    // The user can lift the rule.
    let mut allowed = config();
    allowed.privacy.type_into_password_fields = true;
    let model = script();
    let mut desktop = MockDesktop::new();
    desktop.password_field = Some(true);
    let mut ui = ScriptedUi::default();
    run(&allowed, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 1);
}

/// A config in which the agent yields to the user and goes on as soon as
/// they are quiet, so that a test does not wait.
fn yielding() -> Config {
    let mut config = config();
    config.agent.user_input = UserInput::Pause;
    config.agent.resume_after_secs = 0;
    config.agent.stop_corner = true;
    config
}

fn two_clicks() -> ScriptedModel {
    ScriptedModel::new(vec![
        call(json!({"action": "click", "x": 690, "y": 445})),
        call(json!({"action": "click", "x": 136, "y": 113})),
        call(json!({"action": "click", "x": 136, "y": 113})),
        call(json!({"action": "done", "summary": "ok"})),
    ])
}

#[test]
fn the_agent_keeps_its_hands_off_while_the_user_uses_the_mouse() {
    // The model's (690, 445) is the screen's (760, 491): that is where the
    // agent leaves the pointer after its first click.
    let model = two_clicks();
    let mut desktop = MockDesktop::new();
    desktop.pointer_script = [
        (500, 500), // before the first click: wherever the user left it
        (900, 300), // before the second: not where the agent left it
        (900, 300), // while waiting: the user has stopped
        (900, 300), // before the second click is tried again
    ]
    .into();
    let mut ui = ScriptedUi::default();
    let outcome = run(&yielding(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(outcome, Outcome::Done { summary: "ok".into(), steps: 4 });

    // The first click ran. The second was held back, and ran when the
    // model sent it again after seeing the new screenshot.
    let points: Vec<ScreenPoint> = desktop
        .events
        .iter()
        .filter_map(|event| match event {
            Event::Perform { points, .. } => points.first().copied(),
            _ => None,
        })
        .collect();
    assert_eq!(points.len(), 2);
    assert_eq!(points[0], ScreenPoint { x: 760, y: 491 });
    let told = result_text(&model, 2);
    assert!(told.contains("the user used the mouse or keyboard themselves meanwhile"), "{told}");
    assert!(image_count(&model.requests.borrow()[2]) >= 2, "a fresh screenshot comes with it");
    let said = infos(&ui);
    assert!(
        said.iter().any(|line| line.starts_with("paused: you are using the mouse or keyboard")),
        "{said:?}"
    );
    assert!(said.iter().any(|line| line == "going on"), "{said:?}");

    // A pointer that is where the agent left it is nobody's takeover.
    let model = two_clicks();
    let mut desktop = MockDesktop::new();
    desktop.pointer_script = [(500, 500), (761, 489), (150, 125)].into();
    let mut ui = ScriptedUi::default();
    run(&yielding(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 3);
    assert!(infos(&ui).is_empty());
}

#[test]
fn what_the_user_did_before_the_first_action_or_to_answer_a_prompt_is_not_a_takeover() {
    // A desktop that reports the user's input itself, as the Mac app does.
    // The user was still moving the mouse when the task started.
    let model = two_clicks();
    let mut desktop = MockDesktop::new();
    desktop.user_input_script = [true].into();
    let mut ui = ScriptedUi::default();
    run(&yielding(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 3);
    assert!(infos(&ui).is_empty());

    // Later it counts.
    let model = two_clicks();
    let mut desktop = MockDesktop::new();
    desktop.user_input_script = [false, true].into();
    let mut ui = ScriptedUi::default();
    run(&yielding(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 2);
    assert_eq!(infos(&ui).len(), 2);

    // Clicking Allow on a prompt moves the pointer. The approved action
    // runs, and so does the next one.
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": 690, "y": 445})),
        call(json!({"action": "key", "keys": "cmd+return"})),
        call(json!({"action": "click", "x": 136, "y": 113})),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut desktop = MockDesktop::new();
    desktop.pointer_script = [(500, 500), (760, 490), (1200, 700)].into();
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run(&yielding(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 3);
    assert!(infos(&ui).is_empty());
}

#[test]
fn the_user_can_have_their_input_end_the_task_and_can_stop_it_while_it_waits() {
    // Set to stop: the task ends the moment the user takes the mouse.
    let mut stopping = yielding();
    stopping.agent.user_input = UserInput::Stop;
    let model = two_clicks();
    let mut desktop = MockDesktop::new();
    desktop.pointer_script = [(500, 500), (900, 300)].into();
    let mut ui = ScriptedUi::default();
    let outcome = run(&stopping, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(
        outcome,
        Outcome::Stopped { reason: "you used the mouse or keyboard yourself".into(), steps: 1 }
    );
    assert_eq!(desktop.performed().len(), 1);

    // While the agent waits for the user, the stop gesture still works.
    let model = two_clicks();
    let mut desktop = MockDesktop::new();
    desktop.pointer_script = [(500, 500), (900, 300), (1, 1)].into();
    let mut ui = ScriptedUi::default();
    let outcome = run(&yielding(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(
        outcome,
        Outcome::Stopped { reason: "the pointer was moved to the top-left corner".into(), steps: 1 }
    );
    assert_eq!(desktop.performed().len(), 1);

    // In a dry run nothing is performed, so there is nobody to yield to.
    let model = two_clicks();
    let mut desktop = MockDesktop::new();
    desktop.pointer_script = [(500, 500), (900, 300), (100, 100)].into();
    let mut ui = ScriptedUi::default();
    let options = RunOptions { dry_run: true, ..RunOptions::default() };
    let outcome = run(&yielding(), &model, &mut desktop, &mut ui, options);
    assert!(matches!(outcome, Outcome::Done { .. }));
    assert!(infos(&ui).is_empty());
}

// --- The user's lists of web sites and apps -------------------------------

use clawdive::config::BuiltinsConfig;

/// The configuration of these tests with what is on no list asked about,
/// as it is by default, and no app kept private.
fn asking() -> Config {
    let mut config = config();
    config.sites.unlisted = Unlisted::Ask;
    config.apps.unlisted = Unlisted::Ask;
    config
}

/// A web server on this machine. `/moved` redirects to `/page` under the
/// name `localhost`, which the lists take for another site than 127.0.0.1;
/// every other path answers with a line that names it.
fn local_site() -> u16 {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = [0u8; 2048];
            let read = stream.read(&mut request).unwrap_or(0);
            let head = String::from_utf8_lossy(&request[..read]).to_string();
            let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
            let reply = if path == "/moved" {
                format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://localhost:{port}/page\r\nContent-Length: 0\r\n\
                     Connection: close\r\n\r\n"
                )
            } else {
                let body = format!("This is {path}.");
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            };
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    port
}

/// The built-in web tools, allowed to reach the server on this machine.
fn web_tools() -> ToolBox {
    let mut tools = ToolBox::default().with_builtins(&BuiltinsConfig::default());
    tools.web_reaches_this_machine = true;
    tools
}

/// Runs a task whose commander uses `tools`, under `config`.
fn run_commands(
    config: &Config,
    commander: &ScriptedModel,
    ui: &mut ScriptedUi,
    tools: &mut ToolBox,
) -> Outcome {
    let operator = ScriptedModel::new(vec![]);
    let mut desktop = MockDesktop::new();
    Agent::new(&operator, &mut desktop, ui, config, RunOptions::default())
        .with_commands(commander, ToolMode::Native, tools)
        .run("do the thing")
}

/// A point of the mock's 1512x982 screen as the model writes it in its
/// 1372x891 image.
fn seen_at(x: i64, y: i64) -> (i64, i64) {
    (x * 1372 / 1512, y * 891 / 982)
}

fn click_at(x: i64, y: i64) -> Result<AssistantTurn, LlmError> {
    let (x, y) = seen_at(x, y);
    call(json!({"action": "click", "x": x, "y": y}))
}

fn done() -> Result<AssistantTurn, LlmError> {
    call(json!({"action": "done", "summary": "ok"}))
}

/// What the model was told about its action in call `request - 1`.
fn told(model: &ScriptedModel, request: usize) -> String {
    result_text(model, request)
}

#[test]
fn a_fetch_asks_about_a_site_once_per_task_and_a_blocked_site_is_refused_unasked() {
    let port = local_site();
    let mut config = asking();
    config.sites.block = vec!["localhost".into()];
    let commander = ScriptedModel::new(vec![
        call(run_command(&["fetch", &format!("http://127.0.0.1:{port}/a")])),
        call(run_command(&["fetch", &format!("http://127.0.0.1:{port}/b"), "--find", "This"])),
        call(run_command(&["fetch", &format!("http://localhost:{port}/a")])),
        done(),
    ]);
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    let outcome = run_commands(&config, &commander, &mut ui, &mut web_tools());
    assert!(matches!(outcome, Outcome::Done { .. }));

    // One question, for the first use of the site, and it names the site.
    assert_eq!(ui.confirmations.len(), 1, "{:?}", ui.confirmations);
    assert_eq!(ui.confirmations[0].1, Reason::Site);
    assert!(ui.prompts[0].ends_with("at 127.0.0.1, which is not on your list of sites"), "{}", ui.prompts[0]);
    assert!(told(&commander, 1).contains("This is /a."), "{}", told(&commander, 1));
    assert!(told(&commander, 2).contains("This is /b."), "{}", told(&commander, 2));
    // The blocked site was not fetched, and nobody was asked.
    let refused = told(&commander, 3);
    assert!(refused.contains("localhost is on the user's list of blocked sites"), "{refused}");
    assert!(!refused.contains("This is"), "{refused}");
}

#[test]
fn a_site_the_user_declined_is_not_asked_about_again() {
    let port = local_site();
    let commander = ScriptedModel::new(vec![
        call(run_command(&["fetch", &format!("http://127.0.0.1:{port}/a")])),
        call(run_command(&["fetch", &format!("http://127.0.0.1:{port}/b")])),
        done(),
    ]);
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    run_commands(&asking(), &commander, &mut ui, &mut web_tools());
    assert_eq!(ui.confirmations.len(), 1);
    assert!(told(&commander, 1).contains("The user declined this action"), "{}", told(&commander, 1));
    let second = told(&commander, 2);
    assert!(second.contains("The user declined the use of 127.0.0.1 for this task"), "{second}");
}

#[test]
fn a_redirect_is_followed_only_to_a_site_the_lists_leave_free() {
    let port = local_site();
    let mut config = asking();
    config.sites.allow = vec!["127.0.0.1".into()];
    let commander = ScriptedModel::new(vec![
        // Allowed, but it redirects to a site that is on no list.
        call(run_command(&["fetch", &format!("http://127.0.0.1:{port}/moved")])),
        // Fetched itself, that site is put to the user.
        call(run_command(&["fetch", &format!("http://localhost:{port}/page")])),
        // With the user's yes, the redirect is followed.
        call(run_command(&["fetch", &format!("http://127.0.0.1:{port}/moved")])),
        done(),
    ]);
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run_commands(&config, &commander, &mut ui, &mut web_tools());

    let first = told(&commander, 1);
    assert!(first.contains("redirects to localhost, which is not on the user's list of sites"), "{first}");
    assert!(first.contains(&format!("fetch that address itself: http://localhost:{port}/page")), "{first}");
    assert!(!first.contains("This is"), "{first}");
    assert_eq!(ui.confirmations.len(), 1);
    assert_eq!(ui.confirmations[0].1, Reason::Site);
    assert!(told(&commander, 2).contains("This is /page."));
    assert!(told(&commander, 3).contains("This is /page."), "{}", told(&commander, 3));

    // To a blocked site a redirect is never followed.
    let mut config = asking();
    config.sites.allow = vec!["127.0.0.1".into()];
    config.sites.block = vec!["localhost".into()];
    let commander = ScriptedModel::new(vec![
        call(run_command(&["fetch", &format!("http://127.0.0.1:{port}/moved")])),
        done(),
    ]);
    let mut ui = ScriptedUi::default();
    run_commands(&config, &commander, &mut ui, &mut web_tools());
    let refused = told(&commander, 1);
    assert!(refused.contains("list of blocked sites"), "{refused}");
    assert!(ui.confirmations.is_empty());
}

#[test]
fn with_confirmation_off_nobody_is_asked_and_the_lists_still_hold() {
    let port = local_site();
    let mut config = asking();
    config.agent.confirm = Confirm::Never;
    config.sites.block = vec!["localhost".into()];
    let commander = ScriptedModel::new(vec![
        call(run_command(&["fetch", &format!("http://127.0.0.1:{port}/a")])),
        call(run_command(&["fetch", &format!("http://localhost:{port}/a")])),
        done(),
    ]);
    let mut ui = ScriptedUi::default();
    run_commands(&config, &commander, &mut ui, &mut web_tools());
    assert!(ui.confirmations.is_empty());
    assert!(told(&commander, 1).contains("This is /a."));
    assert!(told(&commander, 2).contains("list of blocked sites"));

    // Kept to the listed sites, an unlisted one is refused with no question.
    let mut config = asking();
    config.sites.unlisted = Unlisted::Block;
    let commander = ScriptedModel::new(vec![
        call(run_command(&["fetch", &format!("http://127.0.0.1:{port}/a")])),
        done(),
    ]);
    let mut ui = ScriptedUi::default();
    run_commands(&config, &commander, &mut ui, &mut web_tools());
    assert!(ui.confirmations.is_empty());
    assert!(told(&commander, 1).contains("only listed sites may be used"), "{}", told(&commander, 1));
}

/// A desktop with Safari's window on the left 800 points of the screen.
fn browsing(page: Option<&str>) -> MockDesktop {
    let mut desktop = MockDesktop::new();
    desktop.windows = Some(vec![app_window("Safari", 0, 0, 800, 982)]);
    desktop.page = page.map(str::to_string);
    desktop
}

/// The configuration for a test of the sites alone: apps are not asked about.
fn asking_about_sites() -> Config {
    let mut config = asking();
    config.apps.unlisted = Unlisted::Allow;
    config
}

#[test]
fn an_address_the_agent_types_is_held_to_the_lists() {
    let mut config = asking_about_sites();
    config.sites.block = vec!["blocked.example".into()];
    let model = ScriptedModel::new(vec![
        call(json!({"action": "type", "text": "https://www.news.example/today\n"})),
        // The same site again, written the short way a browser accepts.
        call(json!({"action": "type", "text": "news.example/world"})),
        call(json!({"action": "type", "text": "https://blocked.example/\n"})),
        call(json!({"action": "type", "text": "m.blocked.example"})),
        done(),
    ]);
    let mut desktop = browsing(None);
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run(&config, &model, &mut desktop, &mut ui, RunOptions::default());

    assert_eq!(ui.confirmations.len(), 1, "{:?}", ui.confirmations);
    assert_eq!(ui.confirmations[0].1, Reason::Site);
    assert!(
        ui.prompts[0].ends_with("at news.example, which is not on your list of sites"),
        "{}",
        ui.prompts[0]
    );
    assert_eq!(
        desktop.performed(),
        vec![
            &Action::Type { text: "https://www.news.example/today\n".into() },
            &Action::Type { text: "news.example/world".into() },
        ]
    );
    assert!(told(&model, 3).contains("blocked.example is on the user's list of blocked sites"));
    assert!(told(&model, 4).contains("blocked.example is on the user's list of blocked sites"));

    // Outside a browser, words with a dot in them are not an address.
    let model =
        ScriptedModel::new(vec![call(json!({"action": "type", "text": "m.blocked.example"})), done()]);
    let mut desktop = MockDesktop::new();
    desktop.windows = Some(vec![app_window("Notes", 0, 0, 800, 982)]);
    let mut ui = ScriptedUi::default();
    run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 1);
}

#[test]
fn nothing_is_done_on_a_blocked_page_and_it_is_blanked_in_the_screenshot() {
    let mut config = asking_about_sites();
    config.sites.unlisted = Unlisted::Allow;
    config.sites.block = vec!["blocked.example".into()];
    let model = ScriptedModel::new(vec![
        click_at(400, 400),
        call(json!({"action": "key", "keys": "return"})),
        call(json!({"action": "type", "text": "hello"})),
        // Outside the browser's window the pointer is not on the page.
        click_at(1000, 400),
        // What leaves the page is let through.
        call(json!({"action": "key", "keys": "cmd+["})),
        call(json!({"action": "key", "keys": "cmd+l"})),
        call(json!({"action": "type", "text": "https://fine.example/\n"})),
        done(),
    ]);
    let mut desktop = browsing(Some("https://www.blocked.example/feed"));
    let mut ui = ScriptedUi::default();
    run(&config, &model, &mut desktop, &mut ui, RunOptions::default());

    assert!(ui.confirmations.is_empty());
    assert_eq!(
        desktop.performed(),
        vec![
            &Action::Click {
                at: ModelPoint { x: seen_at(1000, 400).0, y: seen_at(1000, 400).1 },
                button: Button::Left,
                count: 1
            },
            &Action::Key { keys: "cmd+[".into() },
            &Action::Key { keys: "cmd+l".into() },
            &Action::Type { text: "https://fine.example/\n".into() },
        ]
    );
    for request in 1..=3 {
        let refused = told(&model, request);
        assert!(refused.contains("shows a page of blocked.example, and nothing is done on it"), "{refused}");
        assert!(refused.contains("cmd+["), "{refused}");
    }

    // The page did not leave the machine: the browser's window is black in
    // what the model saw, the rest of the screen is not, and the model is
    // told what the black is and how to get away from it.
    let shots = screenshots(&model, 0);
    let (caption, image) = &shots[0];
    let (inside_x, inside_y) = seen_at(400, 400);
    let (outside_x, outside_y) = seen_at(1000, 400);
    assert!(is_black(image, inside_x as u32, inside_y as u32));
    assert!(!is_black(image, outside_x as u32, outside_y as u32));
    assert!(caption.contains("shows a page of blocked.example, a site you may not use"), "{caption}");
    assert!(infos(&ui)
        .iter()
        .any(|info| info.contains("blanked in the screenshot: the page of blocked.example")));

    // On another page the window is sent as it is.
    let model = ScriptedModel::new(vec![done()]);
    let mut desktop = browsing(Some("https://fine.example/"));
    let mut ui = ScriptedUi::default();
    run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    let shots = screenshots(&model, 0);
    assert!(!is_black(&shots[0].1, inside_x as u32, inside_y as u32));
}

#[test]
fn a_page_on_no_list_is_asked_about_at_the_first_action_on_it() {
    let config = asking_about_sites();
    // A yes holds for the rest of the task.
    let model = ScriptedModel::new(vec![click_at(400, 400), click_at(400, 500), done()]);
    let mut desktop = browsing(Some("https://shop.example/cart"));
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(ui.confirmations.len(), 1);
    assert_eq!(ui.confirmations[0].1, Reason::Site);
    assert!(
        ui.prompts[0].ends_with("at shop.example, which is not on your list of sites"),
        "{}",
        ui.prompts[0]
    );
    assert_eq!(desktop.performed().len(), 2);

    // After a no the page is treated as a blocked one: nothing is done on
    // it, nobody is asked again, and the next screenshot has it blanked.
    let model = ScriptedModel::new(vec![
        click_at(400, 400),
        click_at(400, 500),
        // Pressed, since it leaves the page; a new screenshot follows.
        call(json!({"action": "key", "keys": "cmd+l"})),
        done(),
    ]);
    let mut desktop = browsing(Some("https://shop.example/cart"));
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(ui.confirmations.len(), 1);
    assert_eq!(desktop.performed(), vec![&Action::Key { keys: "cmd+l".into() }]);
    assert!(told(&model, 2).contains("The user declined the use of shop.example"), "{}", told(&model, 2));
    let (x, y) = seen_at(400, 400);
    let first = screenshots(&model, 0);
    assert!(!is_black(&first[0].1, x as u32, y as u32));
    let later = screenshots(&model, 3);
    assert!(is_black(&later.last().unwrap().1, x as u32, y as u32));

    // An action the model itself flagged is asked about for that; a no to
    // it is a no to the action, not to the site.
    let (x, y) = seen_at(400, 400);
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": x, "y": y, "consequential": true})),
        click_at(400, 500),
        done(),
    ]);
    let mut desktop = browsing(Some("https://shop.example/cart"));
    let mut ui = ScriptedUi { confirm_answers: [false, true].into(), ..ScriptedUi::default() };
    run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    let reasons: Vec<Reason> = ui.confirmations.iter().map(|(_, reason)| *reason).collect();
    assert_eq!(reasons, vec![Reason::DeclaredByModel, Reason::Site]);
    assert_eq!(desktop.performed().len(), 1);
}

/// Bear in front on the left, Safari in the middle, Messages on the right.
fn three_apps() -> MockDesktop {
    let mut desktop = MockDesktop::new();
    desktop.windows = Some(vec![
        app_window("Bear", 0, 0, 500, 982),
        app_window("Safari", 500, 0, 500, 982),
        app_window("Messages", 1000, 0, 500, 982),
    ]);
    desktop
}

/// Safari for everything, Bear for reading, Messages never; the rest asks.
fn with_app_lists() -> Config {
    let mut config = asking();
    config.sites.unlisted = Unlisted::Allow;
    config.apps.full = vec!["Safari".into()];
    config.apps.read = vec!["Bear".into()];
    config.apps.never = vec!["Messages".into()];
    config
}

#[test]
fn an_app_is_used_within_its_right_asked_about_beyond_it_and_never_where_prohibited() {
    let model = ScriptedModel::new(vec![
        // Looking around in Bear is within its right.
        click_at(250, 400),
        call(json!({"action": "key", "keys": "cmd+f"})),
        // Typing there is not: the user is asked, and says no.
        call(json!({"action": "type", "text": "x"})),
        // Asked once: the same again is refused without a question.
        call(json!({"action": "key", "keys": "cmd+v"})),
        // Safari may be used for everything.
        click_at(750, 400),
        // Messages not at all, by click or by name.
        click_at(1250, 400),
        call(json!({"action": "open_app", "app": "messages"})),
        // An app on no list is put to the user, who says yes.
        call(json!({"action": "open_app", "app": "Notes"})),
        done(),
    ]);
    let mut desktop = three_apps();
    let mut ui = ScriptedUi { confirm_answers: [false, true].into(), ..ScriptedUi::default() };
    run(&with_app_lists(), &model, &mut desktop, &mut ui, RunOptions::default());

    let reasons: Vec<Reason> = ui.confirmations.iter().map(|(_, reason)| *reason).collect();
    assert_eq!(reasons, vec![Reason::App, Reason::App]);
    assert_eq!(ui.prompts[0], "type \"x\", in Bear, which your list of apps allows for reading only");
    assert_eq!(ui.prompts[1], "open app \"Notes\", which is not on your list of apps");
    let performed: Vec<String> = desktop.performed().iter().map(|action| action.describe()).collect();
    assert_eq!(performed.len(), 4, "{performed:?}");
    assert!(performed[1].contains("cmd+f") && performed[3].contains("Notes"), "{performed:?}");
    assert!(told(&model, 4).contains("The user declined this use of Bear"), "{}", told(&model, 4));
    assert!(told(&model, 6).contains("Messages is on the user's list of apps that ClawDive never uses"));
    assert!(told(&model, 7).contains("messages is on the user's list of apps that ClawDive never uses"));
}

fn app_window_of(app: &str, id: &str, x: i64, y: i64, w: u32, h: u32) -> Window {
    Window { id: id.into(), ..app_window(app, x, y, w, h) }
}

#[test]
fn an_app_listed_by_its_identifier_is_known_by_its_window_and_when_opened_by_name() {
    // The lists name the apps by identifier. This Mac shows Messages under
    // its German name, and another app calls itself Safari.
    let mut config = asking();
    config.sites.unlisted = Unlisted::Allow;
    config.apps.full = vec!["com.apple.Safari".into()];
    config.apps.never = vec!["com.apple.MobileSMS".into()];
    let model = ScriptedModel::new(vec![
        // The real Safari, whatever is listed under its name.
        click_at(750, 400),
        // Messages, under any name.
        click_at(1250, 400),
        // The other "Safari" is not the listed one: asked about, declined.
        click_at(250, 400),
        // By name, the desktop says which app that is.
        call(json!({"action": "open_app", "app": "Messages"})),
        call(json!({"action": "open_app", "app": "Safari"})),
        done(),
    ]);
    let mut desktop = MockDesktop::new();
    desktop.windows = Some(vec![
        app_window_of("Safari", "com.example.lookalike", 0, 0, 500, 982),
        app_window_of("Safari", "com.apple.Safari", 500, 0, 500, 982),
        app_window_of("Nachrichten", "com.apple.MobileSMS", 1000, 0, 500, 982),
    ]);
    desktop.installed = vec![
        ("Messages".to_string(), "com.apple.MobileSMS".to_string()),
        ("Safari".to_string(), "com.apple.Safari".to_string()),
    ];
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    run(&config, &model, &mut desktop, &mut ui, RunOptions::default());

    let reasons: Vec<Reason> = ui.confirmations.iter().map(|(_, reason)| *reason).collect();
    assert_eq!(reasons, vec![Reason::App]);
    assert!(ui.prompts[0].ends_with("in Safari, which is not on your list of apps"), "{:?}", ui.prompts);
    let performed: Vec<String> = desktop.performed().iter().map(|action| action.describe()).collect();
    assert_eq!(performed.len(), 2, "{performed:?}");
    assert!(performed[0].starts_with("click") && performed[1].contains("Safari"), "{performed:?}");
    assert!(told(&model, 2).contains("Nachrichten is on the user's list of apps that ClawDive never uses"));
    assert!(told(&model, 4).contains("Messages is on the user's list of apps that ClawDive never uses"));
}

#[test]
fn a_private_app_can_be_named_by_its_identifier() {
    let mut config = config();
    config.privacy.private_apps = vec!["com.1password.1password".into()];
    let screen = |id: &str| {
        let mut desktop = MockDesktop::new();
        desktop.windows = Some(vec![
            app_window("Safari", 0, 0, 500, 982),
            app_window_of("1Password 8", id, 600, 300, 400, 300),
        ]);
        desktop.installed = vec![("1Password".to_string(), "com.1password.1password".to_string())];
        desktop
    };
    // The model's (726, 363) is the screen's (800, 400), inside the window.
    for (action, expected) in [
        (json!({"action": "click", "x": 726, "y": 363}), "belongs to 1Password 8"),
        (json!({"action": "open_app", "app": "1Password"}), "one of the apps the user keeps private"),
    ] {
        let model = ScriptedModel::new(vec![call(action.clone()), done()]);
        let mut desktop = screen("com.1password.1password");
        let mut ui = ScriptedUi::default();
        run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
        assert!(desktop.performed().is_empty(), "{action}");
        assert!(told(&model, 1).contains(expected), "{}", told(&model, 1));
    }
    // A window with that name and another identifier is not the listed app.
    let model = ScriptedModel::new(vec![call(json!({"action": "click", "x": 726, "y": 363})), done()]);
    let mut desktop = screen("com.example.other");
    let mut ui = ScriptedUi::default();
    run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 1);
}

#[test]
fn a_menu_is_more_than_looking_and_a_drag_is_checked_at_both_ends() {
    // A menu of Bear's is open over its window.
    let menu = Window {
        app: "Bear".into(),
        id: String::new(),
        area: Area { x: 100, y: 100, w: 200, h: 300 },
        covers: false,
        ordinary: false,
    };
    let (from_x, from_y) = seen_at(750, 400);
    let (to_x, to_y) = seen_at(1250, 400);
    let model = ScriptedModel::new(vec![
        click_at(150, 150),
        // From Safari, which is allowed, into Messages, which is not.
        call(json!({"action": "drag", "x": from_x, "y": from_y, "to_x": to_x, "to_y": to_y})),
        // The Dock and the menu bar are not apps on anybody's list.
        click_at(700, 990),
        done(),
    ]);
    let mut desktop = three_apps();
    desktop.windows.as_mut().unwrap().insert(0, menu);
    desktop.windows.as_mut().unwrap().insert(
        0,
        Window {
            app: "Dock".into(),
            id: String::new(),
            area: Area { x: 400, y: 900, w: 700, h: 82 },
            covers: false,
            ordinary: false,
        },
    );
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run(&with_app_lists(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(ui.confirmations.len(), 1);
    assert_eq!(ui.confirmations[0].1, Reason::App);
    assert!(
        ui.prompts[0].contains("in Bear, which your list of apps allows for reading only"),
        "{}",
        ui.prompts[0]
    );
    assert!(told(&model, 2).contains("Messages is on the user's list of apps that ClawDive never uses"));
    // The click in the menu, after the yes, and the one on the Dock.
    assert_eq!(desktop.performed().len(), 2);
}

#[test]
fn where_the_desktop_cannot_name_the_app_a_restricting_list_refuses_and_an_empty_one_does_not() {
    let blind = || {
        let mut desktop = MockDesktop::new();
        desktop.windows = None;
        desktop
    };
    // The user named an app to keep out of: an action that cannot be
    // placed is not performed.
    let mut config = with_app_lists();
    config.privacy.private_apps = Vec::new();
    let model = ScriptedModel::new(vec![click_at(250, 400), done()]);
    let mut desktop = blind();
    let mut ui = ScriptedUi::default();
    run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(desktop.performed().is_empty());
    assert!(told(&model, 1).contains("could not check which app this goes to"), "{}", told(&model, 1));
    assert!(ui.confirmations.is_empty());

    // With nothing listed there is nothing to enforce: the action runs,
    // and the user is told once that apps are not asked about here.
    let mut config = asking();
    config.sites.unlisted = Unlisted::Allow;
    config.privacy.private_apps = Vec::new();
    let model = ScriptedModel::new(vec![click_at(250, 400), click_at(250, 500), done()]);
    let mut desktop = blind();
    let mut ui = ScriptedUi::default();
    run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed().len(), 2);
    let said: Vec<String> =
        infos(&ui).into_iter().filter(|info| info.contains("apps are not asked about")).collect();
    assert_eq!(said.len(), 1, "{said:?}");
}

#[test]
fn a_site_and_an_app_that_are_both_unlisted_are_put_in_one_prompt() {
    let model = ScriptedModel::new(vec![click_at(400, 400), click_at(400, 500), done()]);
    let mut desktop = browsing(Some("https://shop.example/cart"));
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run(&asking(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(ui.confirmations.len(), 1, "{:?}", ui.confirmations);
    assert_eq!(ui.confirmations[0].1, Reason::App);
    assert!(
        ui.prompts[0].ends_with(
            ", in Safari, which is not on your list of apps, at shop.example, which is not on your list of sites"
        ),
        "{}",
        ui.prompts[0]
    );
    // One yes covers both, for the rest of the task.
    assert_eq!(desktop.performed().len(), 2);
}

#[test]
fn a_window_that_is_not_an_apps_own_is_looked_through() {
    // An overlay of some utility covers the whole screen and shows nothing.
    let overlay = Window {
        app: "Screen Helper".into(),
        id: String::new(),
        area: Area { x: 0, y: 0, w: 1512, h: 982 },
        covers: false,
        ordinary: false,
    };
    let model = ScriptedModel::new(vec![click_at(250, 400), click_at(1250, 400), done()]);
    let mut desktop = three_apps();
    desktop.windows.as_mut().unwrap().insert(0, overlay);
    let mut ui = ScriptedUi::default();
    run(&with_app_lists(), &model, &mut desktop, &mut ui, RunOptions::default());
    // The click in Bear is within its right; the one in Messages is
    // refused all the same.
    assert!(ui.confirmations.is_empty(), "{:?}", ui.confirmations);
    assert_eq!(desktop.performed().len(), 1);
    assert!(told(&model, 2).contains("Messages is on the user's list of apps that ClawDive never uses"));
}

// --- Saved tasks -----------------------------------------------------------

use clawdive::saved::{Approval, SavedStep, SavedTask};

fn saved(approval: Approval, steps: &[(&str, bool)]) -> SavedTask {
    SavedTask {
        name: "Weekly report".into(),
        about: "Sends the week's numbers.".into(),
        approval,
        sites: vec!["dashboard.example".into()],
        apps: vec!["Safari".into()],
        steps: steps.iter().map(|(text, ask)| SavedStep { text: (*text).into(), ask: *ask }).collect(),
        ..SavedTask::default()
    }
}

fn run_saved(
    config: &Config,
    model: &ScriptedModel,
    desktop: &mut MockDesktop,
    ui: &mut ScriptedUi,
    task: &SavedTask,
) -> Outcome {
    Agent::new(model, desktop, ui, config, RunOptions::default()).run_saved(task)
}

/// The task as the model was given it at the start of a request's conversation.
fn task_given(model: &ScriptedModel, request: usize) -> String {
    match model.turn(request, 0) {
        Turn::User(parts) => parts
            .iter()
            .filter_map(|part| match part {
                Part::Text(text) => Some(text.clone()),
                Part::Image(_) => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => panic!("expected the task, got {other:?}"),
    }
}

#[test]
fn a_saved_task_runs_in_stretches_and_a_marked_step_asks_about_every_action() {
    let steps = [("Open the dashboard", false), ("Send the numbers", true), ("Close the tab", false)];
    let script = || {
        ScriptedModel::new(vec![
            // Steps before the marked one. Sending something here is not
            // asked about when the task runs without questions.
            call(json!({"action": "key", "keys": "cmd+return"})),
            done(),
            // The marked step: each action is put to the user.
            call(json!({"action": "scroll", "x": 100, "y": 100, "dy": 2})),
            call(json!({"action": "key", "keys": "cmd+return"})),
            done(),
            // The rest.
            call(json!({"action": "key", "keys": "cmd+w"})),
            call(json!({"action": "done", "summary": "Sent and closed."})),
        ])
    };

    let model = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: [true, true].into(), ..ScriptedUi::default() };
    let task = saved(Approval::None, &steps);
    let outcome = run_saved(&config(), &model, &mut desktop, &mut ui, &task);
    // The steps of all three stretches count as one task's.
    assert_eq!(outcome, Outcome::Done { summary: "Sent and closed.".into(), steps: 7 });
    assert_eq!(desktop.performed().len(), 4);
    // Asked about exactly the two actions of the marked step: the routine
    // one for being in it, the other for what it is.
    let reasons: Vec<Reason> = ui.confirmations.iter().map(|(_, reason)| *reason).collect();
    assert_eq!(reasons, vec![Reason::EveryAction, Reason::SendShortcut]);
    // Each stretch was given the whole task and told its own part.
    assert!(task_given(&model, 0).contains("Carry out the saved task \"Weekly report\""));
    assert!(task_given(&model, 0).contains("Do step 1 now and nothing beyond"));
    assert!(task_given(&model, 2).contains("Step 1 has been carried out already in this run. Do step 2 now"));
    assert!(task_given(&model, 5).contains("Do step 3 now, which ends the task"));
    // And the user was told why the questions come.
    assert!(infos(&ui).iter().any(|info| info.contains("step 2 of \"Weekly report\" is marked")));
    assert!(infos(&ui).iter().any(|info| info.contains("runs without questions")));

    // A no in the marked step: that action does not run, the step was
    // not achieved, and the steps after it, which build on it, are not
    // carried out.
    let model = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: [true, false].into(), ..ScriptedUi::default() };
    let outcome = run_saved(&config(), &model, &mut desktop, &mut ui, &task);
    assert_eq!(desktop.performed().len(), 2);
    assert!(
        matches!(&outcome, Outcome::Done { summary, .. } if summary.starts_with("Not achieved:")),
        "{outcome:?}"
    );

    // With the usual approval the other stretches go through the gate as
    // configured: the send in step 1 is asked about as well.
    let model = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: [true, true, true].into(), ..ScriptedUi::default() };
    run_saved(&config(), &model, &mut desktop, &mut ui, &saved(Approval::Usual, &steps));
    let reasons: Vec<Reason> = ui.confirmations.iter().map(|(_, reason)| *reason).collect();
    assert_eq!(reasons, vec![Reason::SendShortcut, Reason::EveryAction, Reason::SendShortcut]);

    // A marked step asks even where the configuration never does.
    let mut never = config();
    never.agent.confirm = Confirm::Never;
    let model = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: [true, true].into(), ..ScriptedUi::default() };
    run_saved(&never, &model, &mut desktop, &mut ui, &saved(Approval::Usual, &steps));
    assert_eq!(ui.confirmations.len(), 2);
}

#[test]
fn a_saved_task_without_questions_is_kept_to_its_own_apps_and_sites() {
    let task = saved(Approval::None, &[("Look the numbers up", false)]);
    let model = ScriptedModel::new(vec![
        call(json!({"action": "open_app", "app": "Safari"})),
        call(json!({"action": "type", "text": "https://dashboard.example/week\n"})),
        // Neither was saved with the task, and nobody is asked.
        call(json!({"action": "type", "text": "https://elsewhere.example/\n"})),
        call(json!({"action": "open_app", "app": "Mail"})),
        done(),
    ]);
    let mut desktop = browsing(None);
    let mut ui = ScriptedUi::default();
    // Under the configuration that asks about what is on no list.
    run_saved(&asking(), &model, &mut desktop, &mut ui, &task);
    assert!(ui.confirmations.is_empty(), "{:?}", ui.confirmations);
    assert_eq!(desktop.performed().len(), 2);
    assert!(told(&model, 3).contains("only listed sites may be used"), "{}", told(&model, 3));
    assert!(told(&model, 4).contains("Mail may not be used for this in this run"), "{}", told(&model, 4));

    // The same task with the usual approval asks about them instead.
    let model = ScriptedModel::new(vec![
        call(json!({"action": "type", "text": "https://dashboard.example/week\n"})),
        call(json!({"action": "open_app", "app": "Mail"})),
        done(),
    ]);
    let mut desktop = browsing(None);
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run_saved(
        &asking(),
        &model,
        &mut desktop,
        &mut ui,
        &saved(Approval::Usual, &[("Look the numbers up", false)]),
    );
    let reasons: Vec<Reason> = ui.confirmations.iter().map(|(_, reason)| *reason).collect();
    assert_eq!(reasons, vec![Reason::App]);
    assert_eq!(desktop.performed().len(), 2);
}

#[test]
fn a_stretch_that_does_not_get_there_ends_the_saved_task_and_the_step_limit_is_for_all_of_it() {
    let steps = [("First", false), ("Second", true), ("Third", false)];
    // The first stretch gives up, and says so three times: twice it is
    // sent back, as any task is.
    let giving_up = || call(json!({"action": "done", "summary": "The page is gone.", "achieved": false}));
    let model = ScriptedModel::new(vec![giving_up(), giving_up(), giving_up()]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run_saved(&config(), &model, &mut desktop, &mut ui, &saved(Approval::None, &steps));
    assert_eq!(outcome, Outcome::Done { summary: "Not achieved: The page is gone.".into(), steps: 3 });
    // The later stretches never began.
    assert_eq!(model.calls(), 3);

    // Four steps for the whole task: the second stretch has what the
    // first left.
    let mut short = config();
    short.agent.max_steps = 4;
    let model = ScriptedModel::new(vec![
        call(json!({"action": "key", "keys": "down"})),
        call(json!({"action": "key", "keys": "down"})),
        done(),
        call(json!({"action": "key", "keys": "down"})),
        call(json!({"action": "key", "keys": "down"})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    let outcome = run_saved(&short, &model, &mut desktop, &mut ui, &saved(Approval::None, &steps));
    assert_eq!(outcome, Outcome::StepLimit { steps: 4 });
    assert_eq!(model.calls(), 4);

    // A task that cannot be kept cannot be run either.
    let outcome = run_saved(
        &config(),
        &ScriptedModel::new(vec![]),
        &mut MockDesktop::new(),
        &mut ui,
        &SavedTask::default(),
    );
    assert!(matches!(outcome, Outcome::Failed { steps: 0, .. }), "{outcome:?}");
}

// --- Stored credentials ----------------------------------------------------

use clawdive::credentials::Vault;

/// A vault with one credential, `name`, for github.com, whose password is
/// `password`. The password comes from the environment, under a name of
/// its own per test, since tests share one.
fn vault_with(name: &str, password: &str) -> (tempfile::TempDir, Vault) {
    let folder = tempfile::tempdir().unwrap();
    let index = folder.path().join("credentials.toml");
    std::fs::write(&index, format!("[{name}]\nsite = \"github.com\"\nusername = \"alex-on-github\"\n"))
        .unwrap();
    std::env::set_var(format!("CLAWDIVE_CREDENTIAL_{}", name.to_uppercase().replace('-', "_")), password);
    (folder, Vault::at(index, None))
}

fn fill(name: &str, part: &str) -> Result<AssistantTurn, LlmError> {
    call(json!({"action": "fill", "credential": name, "part": part}))
}

/// GitHub's sign-in page in Safari, with the focus in a password field.
fn signing_in() -> MockDesktop {
    let mut desktop = browsing(Some("https://github.com/login"));
    desktop.password_field = Some(true);
    desktop
}

/// Everything the model was sent in a run, as one text: every request's
/// system prompt and every turn of its conversation.
fn all_sent(model: &ScriptedModel) -> String {
    let mut text = model.systems.borrow().join("\n");
    for request in model.requests.borrow().iter() {
        text.push_str(&format!("{request:?}\n"));
    }
    text
}

fn fills(desktop: &MockDesktop) -> Vec<(String, usize)> {
    desktop
        .events
        .iter()
        .filter_map(|event| match event {
            Event::Fill { action, characters } => Some((action.describe(), *characters)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_stored_password_is_typed_by_the_engine_and_no_model_sees_it() {
    let password = "correct horse \"battery\" staple-A1";
    let (_folder, vault) = vault_with("github-a", password);
    let model = ScriptedModel::new(vec![fill("github-a", "username"), fill("github-a", "password"), done()]);
    let mut desktop = signing_in();
    let mut ui = ScriptedUi { confirm_answers: [true, true].into(), ..ScriptedUi::default() };
    let config = config();
    let outcome = Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default())
        .with_vault(vault)
        .run("sign in to GitHub");
    assert!(matches!(outcome, Outcome::Done { .. }));

    // Both parts were typed, by the desktop, in full.
    assert_eq!(
        fills(&desktop),
        vec![
            (
                "fill in the username of the stored credential \"github-a\"".to_string(),
                "alex-on-github".len()
            ),
            (
                "fill in the password of the stored credential \"github-a\"".to_string(),
                password.chars().count()
            ),
        ]
    );
    // Each was asked about, as a credential, and the prompt names it only.
    let reasons: Vec<Reason> = ui.confirmations.iter().map(|(_, reason)| *reason).collect();
    assert_eq!(reasons, vec![Reason::Credential, Reason::Credential]);

    // The model was told that there is such a credential and what it is
    // for, and afterwards that it was filled in.
    let sent = all_sent(&model);
    assert!(
        sent.contains("- \\\"github-a\\\": for github.com; a user name and a password")
            || sent.contains("- \"github-a\": for github.com; a user name and a password"),
        "{}",
        &sent[..sent.len().min(600)]
    );
    assert!(told(&model, 2).contains("Filled in the password of \"github-a\". You are not shown it."));

    // The password is in nothing the model was sent, and in nothing the
    // user interface was handed: no prompt, no report.
    for part in ["correct horse", "battery", "staple-A1"] {
        assert!(!sent.contains(part), "the model was sent {part:?}");
        assert!(!ui.prompts.iter().any(|prompt| prompt.contains(part)));
        assert!(!format!("{:?}", ui.reports).contains(part));
        assert!(!format!("{:?}", ui.confirmations).contains(part));
        assert!(!format!("{:?}", desktop.events).contains(part));
    }
    // Before it was filled in, the user name was not in what was sent either.
    assert!(!model.systems.borrow()[0].contains("alex-on-github"));
}

#[test]
fn a_credential_is_refused_on_another_site_outside_a_password_field_and_where_nobody_can_say() {
    let password = "s3cret-for-the-refusals";
    let (_folder, vault) = vault_with("github-b", password);
    let attempt = |desktop: &mut MockDesktop, config: &Config, answers: &[bool], name: &str| {
        let model = ScriptedModel::new(vec![fill(name, "password"), done()]);
        let mut ui =
            ScriptedUi { confirm_answers: answers.iter().copied().collect(), ..ScriptedUi::default() };
        Agent::new(&model, desktop, &mut ui, config, RunOptions::default())
            .with_vault(vault.clone())
            .run("sign in");
        assert!(!all_sent(&model).contains(password));
        (told(&model, 1), ui.confirmations.len())
    };
    let config = config();

    // A page of another site that asks for the password: not there.
    let mut phishing = browsing(Some("https://github.com.sign-in.example/login"));
    phishing.password_field = Some(true);
    let (said, asked) = attempt(&mut phishing, &config, &[], "github-b");
    assert!(
        said.contains("is for github.com, and the page in front is on github.com.sign-in.example"),
        "{said}"
    );
    assert_eq!((asked, fills(&phishing).len()), (0, 0));

    // Where the page cannot be read: not there either.
    let mut unreadable = browsing(None);
    unreadable.password_field = Some(true);
    let (said, _) = attempt(&mut unreadable, &config, &[], "github-b");
    assert!(said.contains("cannot read which page is in front"), "{said}");
    assert!(fills(&unreadable).is_empty());

    // A field that shows what is typed, or one the desktop cannot judge.
    for (focus, expected) in [(Some(false), "is not in a password field"), (None, "cannot tell here whether")]
    {
        let mut desktop = signing_in();
        desktop.password_field = focus;
        let (said, asked) = attempt(&mut desktop, &config, &[], "github-b");
        assert!(said.contains(expected), "{said}");
        assert_eq!((asked, fills(&desktop).len()), (0, 0));
    }

    // A name that is not stored: the model is told which are.
    let (said, _) = attempt(&mut signing_in(), &config, &[], "gitlab");
    assert!(
        said.contains("There is no stored credential named \"gitlab\". The stored ones are: \"github-b\""),
        "{said}"
    );

    // The user says no: nothing is typed.
    let mut declined = signing_in();
    let (said, asked) = attempt(&mut declined, &config, &[false], "github-b");
    assert!(said.contains("The user declined this action"), "{said}");
    assert_eq!((asked, fills(&declined).len()), (1, 0));

    // The focus left the password field while the prompt was open: the
    // user said yes, and still nothing is typed.
    let mut moved = signing_in();
    moved.password_field_script = [Some(true)].into();
    moved.password_field = Some(false);
    let (said, asked) = attempt(&mut moved, &config, &[true], "github-b");
    assert!(said.contains("is no longer in a password field, so nothing was typed"), "{said}");
    assert_eq!((asked, fills(&moved).len()), (1, 0));
    // Or the page changed meanwhile.
    let mut redirected = signing_in();
    redirected.page_script = [Some("https://github.com/login".into())].into();
    redirected.page = Some("https://elsewhere.example/".into());
    let (said, _) = attempt(&mut redirected, &config, &[true], "github-b");
    assert!(said.contains("could not be filled in"), "{said}");
    assert!(fills(&redirected).is_empty());

    // With confirmation off nobody can say yes, and it is not filled in.
    let mut never = config.clone();
    never.agent.confirm = Confirm::Never;
    let mut desktop = signing_in();
    let (said, asked) = attempt(&mut desktop, &never, &[], "github-b");
    assert!(said.contains("nobody is asked in this run, so it is not filled in"), "{said}");
    assert_eq!((asked, fills(&desktop).len()), (0, 0));
}

#[test]
fn a_saved_task_fills_in_the_credentials_it_was_given_without_a_question() {
    let (_folder, vault) = vault_with("github-c", "pass-for-the-saved-task");
    let mut task = saved(Approval::Usual, &[("Sign in to GitHub", false)]);
    task.sites = vec!["github.com".into()];
    task.credentials = vec!["github-c".into()];
    let run_it = |task: &SavedTask, config: &Config, answers: &[bool]| {
        let model = ScriptedModel::new(vec![fill("github-c", "password"), done()]);
        let mut desktop = signing_in();
        let mut ui =
            ScriptedUi { confirm_answers: answers.iter().copied().collect(), ..ScriptedUi::default() };
        Agent::new(&model, &mut desktop, &mut ui, config, RunOptions::default())
            .with_vault(vault.clone())
            .run_saved(task);
        assert!(!all_sent(&model).contains("pass-for-the-saved-task"));
        (fills(&desktop).len(), ui.confirmations.len())
    };
    // Given to the task: filled in, nobody asked.
    assert_eq!(run_it(&task, &config(), &[]), (1, 0));
    // Also when the task runs without questions.
    let mut unasked = task.clone();
    unasked.approval = Approval::None;
    assert_eq!(run_it(&unasked, &config(), &[]), (1, 0));
    // Not given to it: asked about with the usual approval, and not filled
    // in at all where nobody is asked.
    task.credentials.clear();
    assert_eq!(run_it(&task, &config(), &[true]), (1, 1));
    unasked.credentials.clear();
    assert_eq!(run_it(&unasked, &config(), &[]), (0, 0));
    // A saved task cannot name a credential that could not be one.
    task.credentials = vec!["Not A Name".into()];
    assert!(task.validate().is_err());
}

#[test]
fn a_filled_in_password_that_shows_on_the_screen_after_all_is_blacked_out() {
    let password = "Sh0wn-in-clear-9z";
    let (_folder, vault) = vault_with("github-d", password);
    // After the fill, the page shows the password in clear on one line,
    // as a "show password" control would. Screen reading is otherwise off.
    let mut config = config();
    config.privacy.redact_screen = false;
    let model = ScriptedModel::new(vec![fill("github-d", "password"), done()]);
    let mut desktop = signing_in();
    desktop.text = Some(vec![
        TextLine { text: "Sign in to GitHub".into(), area: Area { x: 100, y: 100, w: 300, h: 30 } },
        TextLine { text: format!("Password {password}"), area: Area { x: 100, y: 500, w: 500, h: 30 } },
    ]);
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default())
        .with_vault(vault)
        .run("sign in");

    // Before the fill nothing is looked for, and the line is not blanked.
    let (x, y) = seen_at(300, 515);
    let before = screenshots(&model, 0);
    assert!(!is_black(&before[0].1, x as u32, y as u32));
    // After it, the line that shows the password is black, the other not.
    let after = screenshots(&model, 1);
    let last = &after.last().unwrap().1;
    assert!(is_black(last, x as u32, y as u32));
    let (x, y) = seen_at(200, 115);
    assert!(!is_black(last, x as u32, y as u32));
    assert!(infos(&ui).iter().any(|info| info.contains("stored credential")), "{:?}", infos(&ui));
    assert!(!all_sent(&model).contains(password));
}

// --- Working from the window's outline --------------------------------------

use clawdive::desktop::{Element, WindowTree};

fn element(role: &str, label: &str, value: &str, x: i64, y: i64) -> Element {
    Element {
        depth: 0,
        role: role.into(),
        label: label.into(),
        value: value.into(),
        area: Some(Area { x, y, w: 100, h: 20 }),
        enabled: true,
        ..Element::default()
    }
}

/// A window for writing a mail: a Send button and three fields.
fn compose_window() -> WindowTree {
    WindowTree {
        app: "Mail".into(),
        id: String::new(),
        window: "New Message".into(),
        elements: vec![
            element("AXButton", "Send", "", 80, 96),
            element("AXTextField", "To", "sam@example.com", 180, 154),
            element("AXTextField", "Subject", "", 180, 198),
            element("AXTextArea", "Message", "", 80, 250),
        ],
        cut: false,
    }
}

fn outlined(tree: WindowTree) -> MockDesktop {
    let mut desktop = MockDesktop::new();
    desktop.tree = Some(tree);
    desktop
}

/// Every piece of text the model was sent in a request's conversation.
fn texts(model: &ScriptedModel, request: usize) -> String {
    let mut all = String::new();
    for turn in &model.requests.borrow()[request] {
        match turn {
            Turn::User(parts) | Turn::ToolResults { follow_up: parts, .. } => {
                for part in parts {
                    if let Part::Text(text) = part {
                        all.push_str(text);
                        all.push('\n');
                    }
                }
            }
            Turn::Assistant(_) => {}
        }
        if let Turn::ToolResults { results, .. } = turn {
            for result in results {
                all.push_str(&result.text);
                all.push('\n');
            }
        }
    }
    all
}

#[test]
fn a_task_is_done_from_the_windows_outline_and_no_screenshot_is_sent() {
    let model = ScriptedModel::new(vec![
        calls(vec![json!({"actions": [
            {"action": "click", "ref": "e3"},
            {"action": "type", "text": "Lunch on Thursday"},
        ]})]),
        call(json!({"action": "done", "summary": "Filled in the subject."})),
    ]);
    let mut desktop = outlined(compose_window());
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(outcome, Outcome::Done { summary: "Filled in the subject.".into(), steps: 2 });

    // The model was given the window in words and never a picture.
    for request in 0..model.calls() {
        assert_eq!(image_count(&model.requests.borrow()[request]), 0);
    }
    let first = texts(&model, 0);
    assert!(first.contains("The window in front: Mail, \"New Message\""), "{first}");
    assert!(first.contains("[e1] button \"Send\"") && first.contains("[e3] field \"Subject\""), "{first}");
    assert!(model.systems.borrow()[0].contains("You do not see the screen"));
    // After its actions it got the outline anew.
    assert!(texts(&model, 1).matches("The window in front: Mail").count() >= 2);

    // The name was turned into the middle of that field, on the screen.
    let click = desktop.events.iter().find_map(|event| match event {
        Event::Perform { action: Action::Click { .. }, points } => Some(points[0]),
        _ => None,
    });
    assert_eq!(click, Some(ScreenPoint { x: 230, y: 208 }));
    assert_eq!(desktop.performed().len(), 2);
    assert!(infos(&ui).iter().any(|info| info.contains("working from the window's outline")));
    // The screen was still looked at, here, to tell whether actions had an effect.
    assert!(desktop.captures() >= 2);
}

#[test]
fn what_the_outline_does_not_show_is_done_from_screenshots() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "ref": "e2"})),
        call(json!({"action": "use_screen", "reason": "The chart is not in the outline."})),
        // From here on: screenshots.
        call(json!({"action": "click", "x": 100, "y": 100})),
        call(json!({"action": "done", "summary": "Read the chart."})),
    ]);
    let mut desktop = outlined(compose_window());
    let mut ui = ScriptedUi::default();
    let outcome = run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    // The steps of both stages count as one task's.
    assert_eq!(outcome, Outcome::Done { summary: "Read the chart.".into(), steps: 4 });
    assert_eq!(image_count(&model.requests.borrow()[1]), 0);
    assert_eq!(image_count(&model.requests.borrow()[2]), 1);
    // The second stage is told what was done and why it was handed over.
    let told = texts(&model, 2);
    assert!(told.contains("first worked on from an outline"), "{told}");
    assert!(told.contains("- click at (230, 164)"), "{told}");
    assert!(told.contains("Why it goes on with screenshots: The chart is not in the outline."), "{told}");
    assert!(model.systems.borrow()[2].contains("Each turn you see a screenshot"));
    assert_eq!(desktop.performed().len(), 2);
    assert!(infos(&ui).iter().any(|info| info == "continuing with screenshots"));
}

#[test]
fn a_name_that_is_not_in_the_outline_and_a_position_of_the_models_own_are_refused() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "ref": "e9"})),
        call(json!({"action": "click", "x": 500, "y": 500})),
        call(json!({"action": "click", "ref": "E1"})),
        done(),
    ]);
    let mut desktop = outlined(compose_window());
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(texts(&model, 1).contains("There is no \"e9\" in the outline you were given last"));
    assert!(texts(&model, 2).contains("A \"click\" needs \"ref\""));
    // Only the click on a real name was made.
    assert_eq!(desktop.performed().len(), 1);

    // A model that cannot find its way in the outline is not left to
    // guess: after three such tries the task goes on with screenshots.
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "ref": "e9"})),
        call(json!({"action": "click", "ref": "e8"})),
        call(json!({"action": "click", "ref": "e7"})),
        done(),
    ]);
    let mut desktop = outlined(compose_window());
    run(&config(), &model, &mut desktop, &mut ScriptedUi::default(), RunOptions::default());
    assert_eq!(image_count(&model.requests.borrow()[3]), 1);
    assert!(desktop.performed().is_empty());
}

#[test]
fn the_outline_holds_nothing_the_screenshot_would_have_kept_back() {
    let token = format!("ghp_{}", "a1B2".repeat(9));
    let mut tree = compose_window();
    tree.elements
        .push(Element { secure: true, ..element("AXTextField", "Password", "typed-secret", 80, 300) });
    tree.elements.push(element("AXStaticText", "", &format!("Token: {token}"), 80, 330));
    let model = ScriptedModel::new(vec![done()]);
    let mut desktop = outlined(tree);
    run(&config(), &model, &mut desktop, &mut ScriptedUi::default(), RunOptions::default());
    let seen = texts(&model, 0);
    assert!(seen.contains("password field \"Password\"\n"), "{seen}");
    assert!(!seen.contains("typed-secret") && !seen.contains("ghp_"), "{seen}");

    // An app the user keeps private is not written out: the task starts
    // with a screenshot, in which that app is blanked.
    let mut private = compose_window();
    private.app = "1Password".into();
    let model = ScriptedModel::new(vec![done()]);
    let mut desktop = outlined(private);
    run(&config(), &model, &mut desktop, &mut ScriptedUi::default(), RunOptions::default());
    assert_eq!(image_count(&model.requests.borrow()[0]), 1);
    assert!(!texts(&model, 0).contains("sam@example.com"));

    // Nor is a page of a site the user has blocked.
    let mut blocking = config();
    blocking.sites.block = vec!["blocked.example".into()];
    let model = ScriptedModel::new(vec![done()]);
    let mut desktop = outlined(compose_window());
    desktop.page = Some("https://blocked.example/inbox".into());
    run(&blocking, &model, &mut desktop, &mut ScriptedUi::default(), RunOptions::default());
    assert!(!texts(&model, 0).contains("sam@example.com"));

    // Switched off, the task works from screenshots as before.
    let mut off = config();
    off.agent.outline = false;
    let model = ScriptedModel::new(vec![done()]);
    let mut desktop = outlined(compose_window());
    run(&off, &model, &mut desktop, &mut ScriptedUi::default(), RunOptions::default());
    assert_eq!(image_count(&model.requests.borrow()[0]), 1);
}

#[test]
fn an_action_from_the_outline_passes_the_same_gate_and_the_same_lists() {
    // The Send button, which macOS says is one: asked about by its label.
    let model = ScriptedModel::new(vec![call(json!({"action": "click", "ref": "e1"})), done()]);
    let mut desktop = outlined(compose_window());
    desktop.controls = vec![((80, 96, 100, 20), Control { role: "AXButton".into(), label: "Send".into() })];
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(ui.confirmations.len(), 1);
    assert_eq!(ui.confirmations[0].1, Reason::Control);
    assert!(ui.prompts[0].contains("on the button \"Send\""), "{}", ui.prompts[0]);
    assert!(desktop.performed().is_empty());

    // An app the user's list keeps the agent out of: refused, not asked.
    let mut listed = config();
    listed.apps.never = vec!["Mail".into()];
    let model = ScriptedModel::new(vec![call(json!({"action": "click", "ref": "e2"})), done()]);
    let mut desktop = outlined(compose_window());
    desktop.windows = Some(vec![app_window("Mail", 0, 0, 1512, 982)]);
    let mut ui = ScriptedUi::default();
    run(&listed, &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(desktop.performed().is_empty() && ui.confirmations.is_empty());
    assert!(texts(&model, 1).contains("Mail is on the user's list of apps that ClawDive never uses"));
}

#[test]
fn actions_from_the_outline_that_change_nothing_hand_the_task_to_screenshots() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "ref": "e2"})),
        call(json!({"action": "click", "ref": "e3"})),
        done(),
    ]);
    let mut desktop = outlined(compose_window());
    // A screen on which the clicks have no effect.
    desktop.responsive = false;
    run(&config(), &model, &mut desktop, &mut ScriptedUi::default(), RunOptions::default());
    assert_eq!(image_count(&model.requests.borrow()[2]), 1);
    assert!(texts(&model, 2).contains("the last actions changed nothing on the screen"));
}

// --- The privacy check: a model on this machine reads what is to be sent ------

/// A guard's answer.
fn says(text: &str) -> Result<AssistantTurn, LlmError> {
    Ok(AssistantTurn { text: text.into(), ..AssistantTurn::default() })
}

/// A guard's answer for each section in turn: why it is private, or
/// `None` if it is not.
fn judged(sections: &[Option<&str>]) -> Result<AssistantTurn, LlmError> {
    let answers: Vec<Value> = sections
        .iter()
        .enumerate()
        .map(|(index, why)| json!({"section": index + 1, "private": why.is_some(), "why": why.unwrap_or("")}))
        .collect();
    says(&json!({"answers": answers}).to_string())
}

/// What the guard was given to read in a request.
fn read_by(guard: &ScriptedModel, request: usize) -> String {
    texts(guard, request)
}

fn line(text: &str, x: i64, y: i64) -> TextLine {
    TextLine { text: text.into(), area: Area { x, y, w: 400, h: 24 } }
}

/// Whether the screenshot is black at a place given in screen points, on
/// the mock's 1512x982 screen.
fn black_at(image: &image::RgbImage, x: u32, y: u32) -> bool {
    is_black(image, x * image.width() / 1512, y * image.height() / 982)
}

/// Messages on the left with a personal chat, Safari on the right, and a
/// line in the Dock.
fn chat_beside_a_browser() -> MockDesktop {
    let mut desktop = MockDesktop::new();
    desktop.windows = Some(vec![
        Window {
            app: "Dock".into(),
            id: String::new(),
            area: Area { x: 300, y: 900, w: 900, h: 82 },
            covers: false,
            ordinary: false,
        },
        app_window("Messages", 0, 0, 700, 880),
        app_window("Safari", 700, 0, 812, 880),
    ]);
    desktop.text = Some(vec![
        line("Mum: the biopsy came back", 100, 300),
        line("Call me tonight", 100, 340),
        line("Weather for Bern", 900, 300),
        line("Finder", 400, 930),
    ]);
    desktop
}

fn run_guarded(
    config: &Config,
    model: &ScriptedModel,
    guard: &ScriptedModel,
    desktop: &mut MockDesktop,
    ui: &mut ScriptedUi,
) -> Outcome {
    Agent::new(model, desktop, ui, config, RunOptions::default())
        .with_privacy_check(guard)
        .run("do the thing")
}

#[test]
fn the_privacy_check_reads_the_screen_by_app_and_a_no_keeps_that_app_out() {
    let guard = ScriptedModel::new(vec![judged(&[Some("a personal chat"), None])]);
    let model = ScriptedModel::new(vec![call(json!({"action": "click", "x": 300, "y": 300})), done()]);
    let mut desktop = chat_beside_a_browser();
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    let outcome = run_guarded(&config(), &model, &guard, &mut desktop, &mut ui);
    assert!(matches!(outcome, Outcome::Done { .. }), "{outcome:?}");

    // It was given the text by app, without the Dock's.
    let read = read_by(&guard, 0);
    assert!(
        read.contains("=== Section 1: Messages ===\nMum: the biopsy came back\nCall me tonight\n"),
        "{read}"
    );
    assert!(
        read.contains("=== Section 2: Safari ===\nWeather for Bern\n") && !read.contains("Finder"),
        "{read}"
    );
    assert!(guard.systems.borrow()[0].contains("privacy check"));
    assert_eq!(guard.tool_counts.borrow()[0], 0);
    // The user was asked, in so many words, before anything was sent.
    assert_eq!(ui.confirmations.len(), 1);
    assert_eq!(ui.confirmations[0].1, Reason::Private);
    assert_eq!(
        ui.prompts[0],
        "send what Messages shows on the screen, which the privacy check calls private (a personal chat), \
         to scripted"
    );
    // After the no, Messages is blanked like a private app, and Safari is not.
    let (caption, image) = &screenshots(&model, 0)[0];
    assert!(black_at(image, 300, 310) && black_at(image, 50, 50) && !black_at(image, 1000, 310));
    assert!(caption.contains("the windows of Messages"), "{caption}");
    assert!(infos(&ui).contains(
        &"kept on this Mac: what Messages shows on the screen, which the privacy check calls private (a \
          personal chat)"
            .to_string()
    ));
    // And the agent keeps out of it: the click into its window was not made.
    assert!(desktop.performed().is_empty());
    // The same screen again is not read again, and nobody is asked again.
    assert_eq!(guard.calls(), 1);
}

#[test]
fn a_yes_sends_the_screen_and_holds_for_the_rest_of_the_task() {
    let guard = ScriptedModel::new(vec![judged(&[Some("a personal chat"), None])]);
    let model = ScriptedModel::new(vec![call(json!({"action": "key", "keys": "cmd+f"})), done()]);
    let mut desktop = chat_beside_a_browser();
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run_guarded(&config(), &model, &guard, &mut desktop, &mut ui);
    let (caption, image) = &screenshots(&model, 0)[0];
    assert!(!black_at(image, 300, 310));
    assert!(caption.ends_with("The current screen:"), "{caption}");
    assert_eq!((guard.calls(), ui.confirmations.len(), model.calls()), (1, 1, 2));
    assert!(infos(&ui)
        .iter()
        .any(|info| info.starts_with("sent because you allowed it: what Messages shows")));
}

#[test]
fn nobody_is_asked_where_the_user_chose_that_and_the_app_is_kept_out() {
    // Kept back without a question.
    let mut holding = config();
    holding.privacy.guard.when_private = clawdive::config::WhenPrivate::Hold;
    // A run that asks nobody about anything.
    let mut unasked = config();
    unasked.agent.confirm = Confirm::Never;
    for config in [holding, unasked] {
        let guard = ScriptedModel::new(vec![judged(&[Some("a personal chat"), None])]);
        let model = ScriptedModel::new(vec![done()]);
        let mut desktop = chat_beside_a_browser();
        let mut ui = ScriptedUi::default();
        run_guarded(&config, &model, &guard, &mut desktop, &mut ui);
        assert!(ui.confirmations.is_empty());
        let (_, image) = &screenshots(&model, 0)[0];
        assert!(black_at(image, 300, 310) && !black_at(image, 1000, 310));
    }
}

#[test]
fn what_the_check_could_not_read_is_put_to_the_user_too() {
    let guard = ScriptedModel::new(vec![says("Looks fine to me!")]);
    let model = ScriptedModel::new(vec![done()]);
    let mut desktop = chat_beside_a_browser();
    let mut ui = ScriptedUi { confirm_answers: [true, false].into(), ..ScriptedUi::default() };
    run_guarded(&config(), &model, &guard, &mut desktop, &mut ui);
    assert_eq!(
        ui.prompts,
        vec![
            "send what Messages shows on the screen, which the privacy check could not read (its answer could \
             not be understood), to scripted",
            "send what Safari shows on the screen, which the privacy check could not read (its answer could \
             not be understood), to scripted",
        ]
    );
    let (_, image) = &screenshots(&model, 0)[0];
    assert!(!black_at(image, 300, 310) && black_at(image, 1000, 310));
}

#[test]
fn a_screen_the_check_cannot_read_or_place_is_not_sent() {
    // A desktop that cannot read the text in a screenshot.
    let guard = ScriptedModel::new(vec![]);
    let model = ScriptedModel::new(vec![done()]);
    let mut desktop = MockDesktop::new();
    desktop.windows = Some(vec![app_window("Safari", 0, 0, 1512, 982)]);
    match run_guarded(&config(), &model, &guard, &mut desktop, &mut ScriptedUi::default()) {
        Outcome::Failed { error, .. } => {
            assert!(error.contains("cannot read the text in a screenshot"), "{error}")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!((model.calls(), guard.calls()), (0, 0));

    // One that reads the text but cannot say which window a line is in:
    // what is private cannot be cut out, so nothing is sent.
    let mut config = config();
    config.privacy.private_apps = Vec::new();
    let guard = ScriptedModel::new(vec![judged(&[Some("a bank statement")])]);
    let model = ScriptedModel::new(vec![done()]);
    let mut desktop = MockDesktop::new();
    desktop.windows = None;
    desktop.text = Some(vec![line("Balance: CHF 12,402.15", 100, 100)]);
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    match run_guarded(&config, &model, &guard, &mut desktop, &mut ui) {
        Outcome::Failed { error, .. } => {
            assert!(error.contains("did not clear what is on the screen (a bank statement)"), "{error}")
        }
        other => panic!("{other:?}"),
    }
    assert!(read_by(&guard, 0).contains("=== Section 1: the screen ===\nBalance"));
    assert_eq!(model.calls(), 0);
}

#[test]
fn what_goes_to_a_model_on_this_machine_is_not_checked_unless_asked_for() {
    let mut local = config();
    local.model.base_url = "http://localhost:11434/v1".into();
    let guard = ScriptedModel::new(vec![]);
    let model = ScriptedModel::new(vec![done()]);
    let mut desktop = chat_beside_a_browser();
    run_guarded(&local, &model, &guard, &mut desktop, &mut ScriptedUi::default());
    assert_eq!((guard.calls(), model.calls()), (0, 1));

    local.privacy.guard.always = true;
    let guard = ScriptedModel::new(vec![judged(&[None, None])]);
    let model = ScriptedModel::new(vec![done()]);
    let mut desktop = chat_beside_a_browser();
    run_guarded(&local, &model, &guard, &mut desktop, &mut ScriptedUi::default());
    assert_eq!(guard.calls(), 1);

    // Apps the user trusts are not read, and a check that is switched off
    // or does not cover the screen reads nothing.
    let mut trusting = config();
    trusting.privacy.guard.trusted = vec!["Messages".into(), "safari".into()];
    let mut off = config();
    off.privacy.guard.enabled = false;
    let mut elsewhere = config();
    elsewhere.privacy.guard.checks = vec![clawdive::config::GuardCheck::Commands];
    for config in [trusting, off, elsewhere] {
        let guard = ScriptedModel::new(vec![]);
        let model = ScriptedModel::new(vec![done()]);
        let mut desktop = chat_beside_a_browser();
        run_guarded(&config, &model, &guard, &mut desktop, &mut ScriptedUi::default());
        assert_eq!((guard.calls(), model.calls()), (0, 1));
    }
}

#[test]
fn a_notification_the_check_calls_private_is_blanked_by_itself() {
    let guard = ScriptedModel::new(vec![judged(&[Some("a personal message"), None])]);
    let model = ScriptedModel::new(vec![done()]);
    let mut desktop = MockDesktop::new();
    desktop.windows = Some(vec![
        Window {
            app: "Notification Center".into(),
            id: String::new(),
            area: Area { x: 1100, y: 40, w: 400, h: 90 },
            covers: false,
            ordinary: false,
        },
        app_window("Safari", 0, 0, 1512, 982),
    ]);
    desktop.text =
        Some(vec![line("Anna: are you coming tonight?", 1110, 70), line("Weather for Bern", 200, 500)]);
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    run_guarded(&config(), &model, &guard, &mut desktop, &mut ui);
    assert!(
        ui.prompts[0].starts_with("send what Notification Center shows on the screen"),
        "{}",
        ui.prompts[0]
    );
    let (caption, image) = &screenshots(&model, 0)[0];
    // The line is black. The browser behind it is not, nor the rest of
    // the notification's window.
    assert!(black_at(image, 1300, 82) && !black_at(image, 400, 510) && !black_at(image, 1300, 120));
    assert!(caption.contains("text that a privacy check on the user's Mac kept back"), "{caption}");
    assert!(infos(&ui).contains(
        &"kept on this Mac, blanked in the screenshot: 1 line the privacy check kept back".to_string()
    ));
}

#[test]
fn the_privacy_check_reads_a_windows_outline_before_it_is_sent() {
    let private = || judged(&[Some("private mail")]);
    // Not let through: the task goes on with screenshots, in which the
    // app is blanked, and nothing of the outline reaches the model.
    let guard = ScriptedModel::new(vec![private()]);
    let model = ScriptedModel::new(vec![done()]);
    let mut desktop = outlined(compose_window());
    desktop.windows = Some(vec![app_window("Mail", 0, 0, 800, 982)]);
    desktop.text = Some(Vec::new());
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    run_guarded(&config(), &model, &guard, &mut desktop, &mut ui);
    assert!(
        read_by(&guard, 0).contains("Section 1: Mail ===\n")
            && read_by(&guard, 0).contains("sam@example.com")
    );
    assert!(guard.systems.borrow()[0].contains("the contents of the window in front"));
    assert_eq!(
        ui.prompts,
        vec![
            "send the contents of the Mail window, which the privacy check calls private (private mail), to \
              scripted"
        ]
    );
    assert!(!texts(&model, 0).contains("sam@example.com"));
    let (caption, image) = &screenshots(&model, 0)[0];
    assert!(black_at(image, 400, 500) && !black_at(image, 1200, 500));
    assert!(caption.contains("the windows of Mail"), "{caption}");

    // Let through: the outline is sent, and the window is not read again
    // while it shows nothing new.
    let guard = ScriptedModel::new(vec![private()]);
    let model = ScriptedModel::new(vec![call(json!({"action": "click", "ref": "e3"})), done()]);
    let mut desktop = outlined(compose_window());
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run_guarded(&config(), &model, &guard, &mut desktop, &mut ui);
    assert!(texts(&model, 0).contains("sam@example.com"));
    assert_eq!(image_count(&model.requests.borrow()[0]), 0);
    assert_eq!((guard.calls(), ui.confirmations.len()), (1, 1));

    // Nothing private: sent without a question.
    let guard = ScriptedModel::new(vec![judged(&[None])]);
    let model = ScriptedModel::new(vec![done()]);
    let mut desktop = outlined(compose_window());
    run_guarded(&config(), &model, &guard, &mut desktop, &mut ScriptedUi::default());
    assert!(texts(&model, 0).contains("sam@example.com"));
}

#[test]
fn the_privacy_check_reads_what_a_tool_printed_before_it_is_sent() {
    let run_twice = || {
        ScriptedModel::new(vec![
            call(json!({"actions": [run_command(&["echo", "hello", "Subject: your lab results"])]})),
            call(json!({"actions": [run_command(&["echo", "hello", "Subject: lunch on Friday"])]})),
            call(json!({"action": "done", "summary": "Looked."})),
        ])
    };
    let private = || judged(&[Some("health")]);
    let with_guard = |commander: &ScriptedModel, guard: &ScriptedModel, ui: &mut ScriptedUi| {
        let config = config();
        let operator = ScriptedModel::new(vec![]);
        let mut desktop = MockDesktop::new();
        let mut tools = toolbox();
        Agent::new(&operator, &mut desktop, ui, &config, RunOptions::default())
            .with_commands(commander, ToolMode::Native, &mut tools)
            .with_privacy_check(guard)
            .run("do the thing")
    };

    // Not let through: the model is told that it was kept back, here and
    // for what the tool prints afterwards, without a second question.
    let (commander, guard) = (run_twice(), ScriptedModel::new(vec![private()]));
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    with_guard(&commander, &guard, &mut ui);
    assert!(
        read_by(&guard, 0).contains("Section 1: echo ===\n") && read_by(&guard, 0).contains("lab results")
    );
    assert_eq!(
        ui.prompts,
        vec!["send what echo printed, which the privacy check calls private (health), to scripted"]
    );
    for request in [1, 2] {
        let told = result_text(&commander, request);
        assert!(told.contains("A privacy check on the user's Mac kept what it printed"), "{told}");
        assert!(!told.contains("lab results") && !told.contains("lunch"), "{told}");
    }
    assert_eq!(guard.calls(), 1);

    // Let through: the output is sent, and the tool is not read again.
    let (commander, guard) = (run_twice(), ScriptedModel::new(vec![private()]));
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    with_guard(&commander, &guard, &mut ui);
    assert!(result_text(&commander, 1).contains("lab results"));
    assert!(result_text(&commander, 2).contains("lunch on Friday"));
    assert_eq!((guard.calls(), ui.confirmations.len()), (1, 1));

    // Nothing private in either: both are read, nobody is asked.
    let (commander, guard) = (run_twice(), ScriptedModel::new(vec![judged(&[None]), judged(&[None])]));
    let mut ui = ScriptedUi::default();
    with_guard(&commander, &guard, &mut ui);
    assert!(result_text(&commander, 1).contains("lab results"));
    assert_eq!(guard.calls(), 2);
}

// --- The completion check: a second look at a task the model calls done -------

/// A checker's answer.
fn verdict(verdict: &str, missing: &str) -> Result<AssistantTurn, LlmError> {
    says(&json!({"verdict": verdict, "missing": missing}).to_string())
}

/// Options for a task nobody is watching.
fn unwatched() -> RunOptions {
    RunOptions { unwatched: true, ..RunOptions::default() }
}

#[test]
fn a_task_nobody_watches_is_checked_and_goes_back_once_if_it_is_not_done() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "type", "text": "Dear Sam"})),
        call(json!({"action": "done", "summary": "Sent the mail to Sam."})),
        call(json!({"action": "click", "x": 700, "y": 90})),
        call(json!({"action": "done", "summary": "Sent it with the Send button."})),
    ]);
    let checker = ScriptedModel::new(vec![
        verdict("not_done", "The mail was written but never sent."),
        verdict("done", ""),
    ]);
    let config = config();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let mut agent = Agent::new(&model, &mut desktop, &mut ui, &config, unwatched()).with_checker(&checker);
    let outcome = agent.run("send Sam the notes");
    let found = agent.completion.clone().unwrap();
    assert_eq!(outcome, Outcome::Done { summary: "Sent it with the Send button.".into(), steps: 4 });
    assert_eq!((found.verdict, found.by.as_str()), (clawdive::completion::Verdict::Done, "scripted"));
    assert_eq!(checker.calls(), 2);

    // The check saw the task, the steps, the summary and one screenshot:
    // the last one the model saw. It was offered no tools.
    let shown = texts(&checker, 0);
    assert!(shown.starts_with("The task, as the user worded it:\nsend Sam the notes\n"), "{shown}");
    assert!(shown.contains("1. The agent: {\"action\":\"type\",\"text\":\"Dear Sam\"}"), "{shown}");
    assert!(shown.contains("The agent's closing summary:\nSent the mail to Sam."), "{shown}");
    assert_eq!(image_count(&checker.requests.borrow()[0]), 1);
    assert_eq!(checker.tool_counts.borrow()[0], 0);
    assert!(checker.systems.borrow()[0].contains("You did not do the work"));
    // The model was told what the check found, and went back to work.
    let told = result_text(&model, 2);
    assert!(told.starts_with("Not accepted yet."), "{told}");
    assert!(told.contains("The mail was written but never sent."), "{told}");
    assert_eq!(desktop.performed().len(), 2);
    assert!(infos(&ui).contains(
        &"the result was checked by scripted: not done. The mail was written but never sent.".to_string()
    ));
    assert!(infos(&ui).contains(&"the result was checked by scripted: confirmed".to_string()));
}

#[test]
fn a_task_the_check_still_finds_undone_ends_as_not_confirmed() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "done", "summary": "Sent the mail."})),
        call(json!({"action": "done", "summary": "It is sent, the window closed."})),
    ]);
    let checker = ScriptedModel::new(vec![
        verdict("not_done", "No step sent anything."),
        verdict("not_done", "Still nothing was sent."),
    ]);
    let config = config();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let mut agent = Agent::new(&model, &mut desktop, &mut ui, &config, unwatched()).with_checker(&checker);
    let outcome = agent.run("send Sam the notes");
    assert_eq!(
        outcome,
        Outcome::Done {
            summary:
                "Not confirmed. A check of the result found: Still nothing was sent.\n\nThe agent's own \
                      summary: It is sent, the window closed."
                    .into(),
            steps: 2
        }
    );
    assert_eq!(agent.completion.clone().unwrap().verdict, clawdive::completion::Verdict::NotDone);
    // Sent back once, not a second time.
    assert_eq!((checker.calls(), model.calls()), (2, 2));
}

#[test]
fn a_check_that_cannot_tell_ends_the_task_without_sending_it_back() {
    for reply in [verdict("unclear", "Nothing shows whether the file was saved."), says("Looks good!")] {
        let model = ScriptedModel::new(vec![call(json!({"action": "done", "summary": "Saved the file."}))]);
        let checker = ScriptedModel::new(vec![reply]);
        let config = config();
        let mut desktop = MockDesktop::new();
        let mut ui = ScriptedUi::default();
        let mut agent =
            Agent::new(&model, &mut desktop, &mut ui, &config, unwatched()).with_checker(&checker);
        let outcome = agent.run("save the file");
        assert_eq!(outcome, Outcome::Done { summary: "Saved the file.".into(), steps: 1 });
        let found = agent.completion.clone().unwrap();
        assert_eq!(found.verdict, clawdive::completion::Verdict::Unclear);
        assert!(!found.note.is_empty());
        assert_eq!((checker.calls(), model.calls()), (1, 1));
    }
}

#[test]
fn which_tasks_are_checked_is_the_users_choice() {
    use clawdive::config::CompletionCheck;
    let run = |check: CompletionCheck, options: RunOptions| {
        let mut config = config();
        config.agent.completion_check = check;
        let model = ScriptedModel::new(vec![call(json!({"action": "done", "summary": "ok"}))]);
        let checker = ScriptedModel::new(vec![verdict("done", "")]);
        let mut desktop = MockDesktop::new();
        let mut ui = ScriptedUi::default();
        let mut agent = Agent::new(&model, &mut desktop, &mut ui, &config, options).with_checker(&checker);
        agent.run("do the thing");
        (checker.calls(), agent.completion.is_some())
    };
    // By default: a task nobody watches, and no other.
    assert_eq!(run(CompletionCheck::Unwatched, unwatched()), (1, true));
    assert_eq!(run(CompletionCheck::Unwatched, RunOptions::default()), (0, false));
    assert_eq!(run(CompletionCheck::Always, RunOptions::default()), (1, true));
    assert_eq!(run(CompletionCheck::Off, unwatched()), (0, false));
    // Nothing was done in a dry run, so there is nothing to check.
    assert_eq!(run(CompletionCheck::Always, RunOptions { dry_run: true, ..unwatched() }), (0, false));
    assert_eq!(config().agent.completion_check, CompletionCheck::Unwatched);

    // A task the model itself calls not achieved is not checked: there is
    // no claim to check.
    let model = ScriptedModel::new(vec![
        call(json!({"action": "done", "summary": "Could not find it.", "achieved": false})),
        call(json!({"action": "done", "summary": "Still not.", "achieved": false})),
        call(json!({"action": "done", "summary": "No.", "achieved": false})),
    ]);
    let checker = ScriptedModel::new(vec![]);
    let config = config();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let mut agent = Agent::new(&model, &mut desktop, &mut ui, &config, unwatched()).with_checker(&checker);
    let outcome = agent.run("find it");
    assert!(matches!(outcome, Outcome::Done { ref summary, .. } if summary.starts_with("Not achieved:")));
    assert_eq!(checker.calls(), 0);
}

#[test]
fn without_a_checker_the_model_that_did_the_work_is_asked_in_a_call_of_its_own() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "type", "text": "milk"})),
        call(json!({"action": "done", "summary": "Typed the list."})),
        verdict("done", ""),
    ]);
    let config = config();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let mut agent = Agent::new(&model, &mut desktop, &mut ui, &config, unwatched());
    let outcome = agent.run("write a list");
    assert_eq!(outcome, Outcome::Done { summary: "Typed the list.".into(), steps: 2 });
    assert_eq!(agent.completion.clone().unwrap().verdict, clawdive::completion::Verdict::Done);
    assert_eq!(agent.totals.calls, 3);
    // The third call carries none of the work's conversation: its own
    // instructions, no tools, and the evidence in one message.
    assert_eq!(model.requests.borrow()[2].len(), 1);
    assert_eq!(model.tool_counts.borrow()[2], 0);
    assert!(model.systems.borrow()[2].contains("You did not do the work"));
}

#[test]
fn a_task_done_with_commands_is_checked_on_what_the_commands_printed() {
    let commander = ScriptedModel::new(vec![
        call(json!({"actions": [run_command(&["echo", "hello", "3 issues open"])]})),
        call(json!({"action": "done", "summary": "Five issues are open."})),
        call(json!({"action": "done", "summary": "Three issues are open."})),
    ]);
    let checker = ScriptedModel::new(vec![
        verdict("not_done", "The output says 3 issues, the summary says five."),
        verdict("done", ""),
    ]);
    let operator = ScriptedModel::new(vec![]);
    let config = config();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let mut tools = toolbox();
    let mut agent = Agent::new(&operator, &mut desktop, &mut ui, &config, unwatched())
        .with_commands(&commander, ToolMode::Native, &mut tools)
        .with_checker(&checker);
    let outcome = agent.run("how many issues are open?");
    assert_eq!(outcome, Outcome::Done { summary: "Three issues are open.".into(), steps: 3 });
    assert_eq!((checker.calls(), operator.calls()), (2, 0));
    let shown = texts(&checker, 0);
    assert!(shown.contains("3 issues open") && shown.contains("Five issues are open."), "{shown}");
    assert!(shown.trim_end().ends_with("it worked with command-line tools only."), "{shown}");
    assert_eq!(image_count(&checker.requests.borrow()[0]), 0);
    assert!(result_text(&commander, 2).contains("The output says 3 issues, the summary says five."));
}

#[test]
fn a_checker_elsewhere_is_not_used_for_a_task_whose_own_model_is_on_this_machine() {
    // The task's model runs here; the checker named in the config does not.
    let mut config = config();
    config.model.base_url = "http://localhost:11434/v1".into();
    config.models.checker = Some(Preset::Anthropic.model_config());
    let model = ScriptedModel::new(vec![call(json!({"action": "done", "summary": "ok"}))]);
    let checker = ScriptedModel::new(vec![]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let mut agent = Agent::new(&model, &mut desktop, &mut ui, &config, unwatched()).with_checker(&checker);
    agent.run("do the thing");
    assert!(agent.completion.is_none());
    assert_eq!(checker.calls(), 0);
    assert!(infos(&ui)
        .iter()
        .any(|info| info.starts_with("the result is not checked: the checker is a model elsewhere")));

    // Both elsewhere: what the checker is sent has left already.
    let mut config = self::config();
    config.models.checker = Some(Preset::Anthropic.model_config());
    let model = ScriptedModel::new(vec![call(json!({"action": "done", "summary": "ok"}))]);
    let checker = ScriptedModel::new(vec![verdict("done", "")]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let mut agent = Agent::new(&model, &mut desktop, &mut ui, &config, unwatched()).with_checker(&checker);
    agent.run("do the thing");
    assert_eq!(checker.calls(), 1);
}

// --- The task record: what a task did, written down as it happens -------------

use clawdive::config::RecordDetail;
use clawdive::record::{self, TaskRecord};

/// The events of the last task recorded in `dir`, and the file's text.
fn recorded(dir: &std::path::Path) -> (Vec<Value>, String) {
    let (listed, events) = record::events(dir, None).unwrap();
    (events, std::fs::read_to_string(dir.join(listed.file)).unwrap())
}

fn kinds(events: &[Value]) -> Vec<&str> {
    events.iter().map(|event| event["event"].as_str().unwrap()).collect()
}

#[test]
fn a_task_leaves_a_record_of_every_call_action_and_result() {
    let long = format!("Dear Sam, {} and the very end of it", "the notes are attached ".repeat(20));
    let model = ScriptedModel::new(vec![
        call(json!({"action": "type", "text": long, "note": "Write the mail"})),
        call(json!({"action": "key", "keys": "cmd+return"})),
        call(json!({"action": "done", "summary": "Wrote the mail; sending was declined."})),
    ]);
    let folder = tempfile::tempdir().unwrap();
    let config = config();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    let mut agent = Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default()).with_record(
        TaskRecord::in_folder(Some(folder.path().to_path_buf()), RecordDetail::Actions, "terminal"),
    );
    let outcome = agent.run("send Sam the notes");
    let trace = agent.record_trace().unwrap();
    assert!(matches!(outcome, Outcome::Done { steps: 3, .. }));

    let (events, text) = recorded(folder.path());
    assert_eq!(
        kinds(&events),
        vec![
            "task_started",
            "screenshot",
            "model_call",
            "action",
            "result",
            "screenshot",
            "model_call",
            "action",
            "approval",
            "result",
            "model_call",
            "action",
            "task_finished",
        ]
    );
    assert!(events.iter().all(|event| event["trace"] == trace.as_str()));
    // The start says what, from where, and with which model.
    let start = &events[0]["body"];
    assert_eq!(
        (start["task"].as_str(), start["origin"].as_str()),
        (Some("send Sam the notes"), Some("terminal"))
    );
    assert_eq!(start["models"]["main"], "scripted");
    assert_eq!((start["confirm"].as_str(), start["detail"].as_str()), (Some("risky"), Some("actions")));
    // A screenshot is there by its hash and size, and the picture is not.
    let shot = &events[1];
    assert_eq!(shot["surface"], "contextual");
    assert!(shot["body"]["sha256"].as_str().unwrap().starts_with("sha256:"));
    assert_eq!(shot["body"]["sent"], true);
    // A model call says which model and how long, and what it asked for.
    assert_eq!(events[2]["surface"], "cognitive");
    assert_eq!(events[2]["body"]["model"], "scripted");
    assert_eq!(events[2]["body"]["actions_asked_for"], 1);
    assert!(events[2]["body"].get("told").is_none() && events[2]["body"].get("answer").is_none());
    // The action with the model's note; long text is cut, at this detail.
    assert_eq!(events[3]["body"]["note"], "Write the mail");
    assert!(events[3]["body"]["action"].as_str().unwrap().starts_with("type \"Dear Sam, the notes"));
    assert!(!text.contains("the very end of it"));
    // What the user was asked, and that they said no.
    let asked = &events[8]["body"];
    assert_eq!(
        (asked["action"].as_str(), asked["allowed"].as_bool()),
        (Some("press cmd+return"), Some(false))
    );
    assert_eq!(events[9]["body"]["ok"], false);
    // The end, with the summary and the count of calls. The send was
    // declined and nothing followed, so the task is not listed as done.
    let end = &events[12]["body"];
    assert_eq!(
        (end["outcome"].as_str(), end["steps"].as_u64(), end["model_calls"].as_u64()),
        (Some("not_achieved"), Some(3), Some(3))
    );
    assert_eq!(end["text"], "Not achieved: Wrote the mail; sending was declined.");
    // A step's events share a span, and the next step has another.
    assert_eq!(events[2]["span"], events[4]["span"]);
    assert_ne!(events[2]["span"], events[6]["span"]);
    // And the whole of it is as it was written.
    let checked = record::check(folder.path(), None).unwrap();
    assert!(checked.intact() && checked.open.is_empty(), "{checked:?}");
    assert_eq!((checked.tasks, checked.events), (1, 13));
}

#[test]
fn at_full_detail_the_record_holds_what_the_model_was_told_and_answered() {
    let model = ScriptedModel::new(vec![
        call(json!({"action": "type", "text": "milk and eggs"})),
        call(json!({"action": "done", "summary": "Typed it."})),
    ]);
    let folder = tempfile::tempdir().unwrap();
    let config = config();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default())
        .with_record(TaskRecord::in_folder(Some(folder.path().to_path_buf()), RecordDetail::Full, "terminal"))
        .run("write a list");
    let (events, _) = recorded(folder.path());
    let first_call = events.iter().find(|event| event["event"] == "model_call").unwrap();
    assert!(first_call["body"]["told"].as_str().unwrap().contains("Task: write a list"));
    assert_eq!(first_call["body"]["answer"]["calls"][0]["text"], "milk and eggs");
    assert_eq!(events[0]["body"]["detail"], "full");
}

#[test]
fn a_stored_password_is_in_no_record_at_either_detail() {
    let password = "pass-that-no-record-may-hold-9Z";
    let (_folder, vault) = vault_with("github-r", password);
    for detail in [RecordDetail::Actions, RecordDetail::Full] {
        let model = ScriptedModel::new(vec![fill("github-r", "password"), done()]);
        let folder = tempfile::tempdir().unwrap();
        let config = config();
        let mut desktop = signing_in();
        let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
        Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default())
            .with_vault(vault.clone())
            .with_record(TaskRecord::in_folder(Some(folder.path().to_path_buf()), detail, "terminal"))
            .run("sign in");
        let (events, text) = recorded(folder.path());
        assert!(!text.contains(password) && !text.contains("no-record-may-hold"), "{text}");
        // That it was filled in, and that the user allowed it, is there.
        assert!(text.contains("fill in the password of the stored credential \\\"github-r\\\""), "{text}");
        assert!(kinds(&events).contains(&"approval"));
        let index = std::fs::read_to_string(folder.path().join(record::INDEX)).unwrap();
        assert!(!index.contains(password));
    }
}

#[test]
fn a_task_nobody_watches_does_not_run_without_its_record() {
    // The record's folder cannot be made: a file is in its place.
    let folder = tempfile::tempdir().unwrap();
    let blocked = folder.path().join("record");
    std::fs::write(&blocked, "in the way").unwrap();
    let attempt = |options: RunOptions, required: clawdive::config::RecordRequired| {
        let mut config = config();
        config.record.required = required;
        let model = ScriptedModel::new(vec![call(json!({"action": "type", "text": "x"})), done()]);
        let mut desktop = MockDesktop::new();
        let mut ui = ScriptedUi::default();
        let outcome = Agent::new(&model, &mut desktop, &mut ui, &config, options)
            .with_record(TaskRecord::in_folder(Some(blocked.clone()), RecordDetail::Actions, "mcp"))
            .run("do the thing");
        (outcome, model.calls(), desktop.performed().len(), infos(&ui))
    };
    use clawdive::config::RecordRequired;
    // Nobody watches: nothing is asked of the model and nothing is done.
    let (outcome, calls, performed, _) = attempt(unwatched(), RecordRequired::Unwatched);
    match outcome {
        Outcome::Failed { error, steps: 0 } => {
            assert!(error.contains("the record of this task could not be started"), "{error}")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!((calls, performed), (0, 0));
    // Somebody watches: the task runs, and the user is told there is no record.
    let (outcome, _, performed, told) = attempt(RunOptions::default(), RecordRequired::Unwatched);
    assert!(matches!(outcome, Outcome::Done { .. }));
    assert_eq!(performed, 1);
    assert!(told.iter().any(|line| line.starts_with("no record is kept of this task:")), "{told:?}");
    // Required for every task: it does not run either.
    let (outcome, calls, ..) = attempt(RunOptions::default(), RecordRequired::Always);
    assert!(matches!(outcome, Outcome::Failed { steps: 0, .. }) && calls == 0);
    // Never required: it runs, watched or not.
    let (outcome, ..) = attempt(RunOptions::default(), RecordRequired::Never);
    assert!(matches!(outcome, Outcome::Done { .. }));
}

#[test]
fn commands_and_both_checks_are_in_the_record_by_what_they_found() {
    let operator = ScriptedModel::new(vec![]);
    for detail in [RecordDetail::Actions, RecordDetail::Full] {
        let commander = ScriptedModel::new(vec![
            call(json!({"actions": [run_command(&["echo", "hello", "Subject: your lab results"])]})),
            call(json!({"action": "done", "summary": "Looked."})),
        ]);
        let guard = ScriptedModel::new(vec![judged(&[Some("health")])]);
        let checker = ScriptedModel::new(vec![verdict("unclear", "Nothing shows what was looked for.")]);
        let folder = tempfile::tempdir().unwrap();
        let config = config();
        let mut desktop = MockDesktop::new();
        let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
        let mut tools = toolbox();
        Agent::new(&operator, &mut desktop, &mut ui, &config, unwatched())
            .with_commands(&commander, ToolMode::Native, &mut tools)
            .with_privacy_check(&guard)
            .with_checker(&checker)
            .with_record(TaskRecord::in_folder(Some(folder.path().to_path_buf()), detail, "mcp"))
            .run("look at my mail");
        let (events, text) = recorded(folder.path());
        let of = |kind: &str| events.iter().find(|event| event["event"] == kind).unwrap()["body"].clone();
        // The privacy check: what it read, and what it did not clear.
        let read = of("privacy_check");
        assert_eq!((read["what"].as_str(), read["sources"][0].as_str()), (Some("command"), Some("echo")));
        assert_eq!(read["not_cleared"][0], json!({"source": "echo", "why": "health", "unread": false}));
        // The user's answer to it.
        assert_eq!(of("approval")["allowed"], true);
        // The command: that it printed, how much, and its hash.
        let printed = of("command");
        assert_eq!((printed["program"].as_str(), printed["succeeded"].as_bool()), (Some("echo"), Some(true)));
        assert!(printed["sha256"].as_str().unwrap().starts_with("sha256:"));
        // What it printed only where the record is to hold content. (The
        // command line itself is an action, and is there at either detail.)
        assert_eq!(printed.get("output").is_some(), detail == RecordDetail::Full, "{text}");
        if detail == RecordDetail::Full {
            assert!(printed["output"].as_str().unwrap().contains("hello Subject: your lab results"));
        }
        // The check of the result.
        let looked = of("completion_check");
        assert_eq!((looked["verdict"].as_str(), looked["by"].as_str()), (Some("unclear"), Some("scripted")));
        assert_eq!(of("task_finished")["check"]["verdict"], "unclear");
        assert_eq!(of("task_started")["models"]["guard"], "scripted");
        assert!(record::check(folder.path(), None).unwrap().intact());
    }
}

/// The middle of the mock's screen, as an action reports it.
fn clicked_at(desktop: &MockDesktop) -> Vec<(i64, i64)> {
    desktop
        .events
        .iter()
        .filter_map(|event| match event {
            clawdive::desktop::mock::Event::Perform { points, .. } => points.first(),
            _ => None,
        })
        .map(|point| (i64::from(point.x), i64::from(point.y)))
        .collect()
}

#[test]
fn a_second_model_finds_what_the_screen_model_names() {
    // The pointer answers on a grid from 0 to 1000; the screen model works
    // in pixels of the screenshot.
    let mut config = config();
    let mut pointer_config = Preset::Anthropic.model_config();
    pointer_config.coordinates = clawdive::config::Coordinates::Normalized1000;
    config.models.pointer = Some(pointer_config);
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "target": "the blue Send button at the bottom right"})),
        // Not found: nothing is clicked, and the model is told.
        call(json!({"action": "click", "target": "the Archive button"})),
        // A position of its own is used as it is, and nobody is asked.
        call(json!({"action": "click", "x": 100, "y": 100, "target": "the Archive button"})),
        done(),
    ]);
    let pointer = ScriptedModel::new(vec![says("{\"x\": 500, \"y\": 250}"), says("{\"found\": false}")]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default())
        .with_pointer(&pointer)
        .run("send it");
    assert!(matches!(outcome, Outcome::Done { .. }), "{outcome:?}");

    // Half way across and a quarter down the 1512 by 982 screen.
    let clicks = clicked_at(&desktop);
    assert_eq!(clicks.len(), 2, "{clicks:?}");
    assert!((clicks[0].0 - 756).abs() <= 2 && (clicks[0].1 - 245).abs() <= 2, "{clicks:?}");
    assert!(
        result_text(&model, 2).contains("did not find \"the Archive button\""),
        "{}",
        result_text(&model, 2)
    );

    // The pointer was asked twice, and given the screenshot and the
    // description: not the task, and not the conversation.
    let asked = pointer.requests.borrow();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].len(), 1);
    match &asked[0][0] {
        Turn::User(parts) => {
            assert!(
                matches!(&parts[0], Part::Text(text) if text == "Point at: the blue Send button at the bottom right")
            );
            assert!(matches!(&parts[1], Part::Image(_)));
        }
        other => panic!("expected a user turn, got {other:?}"),
    }
    // The screen model was told that it may name things.
    assert!(model.systems.borrow()[0].contains("you do not have to work out x and y"));
}

#[test]
fn a_pointer_elsewhere_is_not_sent_what_a_local_screen_model_keeps_on_the_mac() {
    let mut config = config();
    config.model.base_url = "http://localhost:11434/v1".into();
    config.models.pointer = Some(Preset::Anthropic.model_config());
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "target": "the Send button"})),
        call(json!({"action": "click", "x": 100, "y": 100})),
        done(),
    ]);
    let pointer = ScriptedModel::new(vec![says("{\"x\": 500, \"y\": 250}")]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    Agent::new(&model, &mut desktop, &mut ui, &config, RunOptions::default())
        .with_pointer(&pointer)
        .run("send it");
    // Nothing went to the pointer, the screen model was not told it could
    // name things, and a click without a position is an invalid action.
    assert!(pointer.requests.borrow().is_empty());
    assert!(!model.systems.borrow()[0].contains("you do not have to work out x and y"));
    assert_eq!(clicked_at(&desktop).len(), 1);
    assert!(
        ui.reports.iter().any(|report| matches!(report, Report::Info(text) if text.contains("is not on this Mac and the screen model is"))),
        "{:?}",
        ui.reports
    );
}

#[test]
fn a_page_is_not_loaded_into_a_tab_the_user_had_open_the_first_time_it_is_tried() {
    let safari = |page: Option<&str>| {
        let mut desktop = MockDesktop::new();
        desktop.windows = Some(vec![app_window("Safari", 0, 0, 1512, 982)]);
        desktop.page = page.map(str::to_string);
        desktop
    };
    let load = || call(json!({"action": "type", "text": "https://www.ft.com/content/abc\n"}));
    let typed = |desktop: &MockDesktop| {
        desktop.performed().iter().filter(|action| matches!(action, Action::Type { .. })).count()
    };

    // The tab in front shows a page of the user's: held back, with the way
    // to do it. In a tab of the agent's own it goes through.
    let model = ScriptedModel::new(vec![
        load(),
        call(
            json!({"actions": [{"action": "key", "keys": "cmd+t"}, {"action": "type", "text": "https://www.ft.com/content/abc\n"}]}),
        ),
        done(),
    ]);
    let mut desktop = safari(Some("https://console.example.com/project"));
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    let said = result_text(&model, 1);
    assert!(
        said.contains("Not typed") && said.contains("console.example.com") && said.contains("cmd+t"),
        "{said}"
    );
    assert_eq!(typed(&desktop), 1);

    // Sent again without a tab of its own, it goes through: the task may
    // be about that tab.
    let model = ScriptedModel::new(vec![load(), load(), done()]);
    let mut desktop = safari(Some("https://console.example.com/project"));
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(typed(&desktop), 1);

    // A tab that shows no page has nothing to lose, and text that is not
    // an address is not held back.
    let model = ScriptedModel::new(vec![load(), done()]);
    let mut desktop = safari(None);
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(typed(&desktop), 1);
    let model = ScriptedModel::new(vec![call(json!({"action": "type", "text": "hello there"})), done()]);
    let mut desktop = safari(Some("https://console.example.com/project"));
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(typed(&desktop), 1);
}

#[test]
fn a_script_that_reaches_into_private_apps_is_not_run_and_nobody_is_asked() {
    let listing = "tell application \"System Events\"\n repeat with p in (every process whose visible is \
                   true)\n get name of every window of p\n end repeat\nend tell";
    let commander = ScriptedModel::new(vec![
        // Every window of every app: the private ones would be among them.
        call(run_command(&["applescript", listing])),
        // A private app by name, and in JavaScript.
        call(run_command(&["applescript", "tell application \"1Password\" to get name of windows"])),
        call(run_command(&["applescript", "--jxa", "Application('Bitwarden').windows()"])),
        // One app, named: put to the user like any script.
        call(run_command(&["applescript", "tell application \"Safari\" to get URL of front document"])),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut tools = ToolBox::default()
        .with_builtins(&BuiltinsConfig { applescript_anywhere: true, ..BuiltinsConfig::default() });
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    run_commands(&config(), &commander, &mut ui, &mut tools);

    assert_eq!(ui.confirmations.len(), 1, "{:?}", ui.prompts);
    assert!(ui.prompts[0].contains("Safari"), "{:?}", ui.prompts);
    let first = result_text(&commander, 1);
    assert!(first.contains("Not run") && first.contains("use_screen"), "{first}");
    assert!(result_text(&commander, 2).contains("1Password is one of the apps the user keeps private"));
    assert!(result_text(&commander, 3).contains("Bitwarden is one of the apps the user keeps private"));

    // With no app kept private there is nothing to keep such a script
    // from: it is put to the user.
    let mut open = config();
    open.privacy.private_apps = Vec::new();
    let commander = ScriptedModel::new(vec![
        call(run_command(&["applescript", listing])),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    run_commands(&open, &commander, &mut ui, &mut tools);
    assert_eq!(ui.confirmations.len(), 1);
}

#[test]
fn a_script_is_held_to_the_lists_of_apps_and_sites() {
    let mut config = config();
    config.apps.full = vec!["Safari".into()];
    config.apps.read = vec!["Notes".into()];
    config.apps.never = vec!["Messages".into()];
    config.sites.block = vec!["blocked.example".into()];
    let script = |text: &str| call(run_command(&["applescript", text]));
    let commander = ScriptedModel::new(vec![
        // Within an app listed for everything, and nothing that is asked
        // about there by hand: not asked about.
        script("tell application \"Safari\"\nactivate\nopen location \"https://example.com\"\nend tell"),
        // The same app, but it submits a form: asked about.
        script("tell application \"Safari\" to do JavaScript \"document.forms[0].submit()\" in document 1"),
        // An app listed for looking: asked about, and the question says so.
        script(
            "tell application \"Notes\"\nactivate\nmake new note with properties {body:\"test\"}\nend tell",
        ),
        // A blocked site and a never-used app: refused, nobody is asked.
        script("tell application \"Safari\" to open location \"https://blocked.example/x\""),
        script("tell application \"Messages\" to get name of chats"),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut tools = ToolBox::default()
        .with_builtins(&BuiltinsConfig { applescript_anywhere: true, ..BuiltinsConfig::default() });
    let mut ui = ScriptedUi { confirm_answers: [false, false].into(), ..ScriptedUi::default() };
    run_commands(&config, &commander, &mut ui, &mut tools);

    let reasons: Vec<Reason> = ui.confirmations.iter().map(|(_, reason)| *reason).collect();
    // The first is asked about as a command, for what it does. The second
    // is asked about for the app, and the question gives that as its reason.
    assert_eq!(reasons, vec![Reason::Command, Reason::App], "{:?}", ui.prompts);
    assert!(ui.prompts[0].contains("do JavaScript"), "{:?}", ui.prompts);
    // A script that may send or submit says so at the end of the question.
    assert!(
        ui.prompts[0].ends_with(
            "Note: this script contains \"submit\". It may send, delete, pay, quit or run something else."
        ),
        "{:?}",
        ui.prompts
    );
    // Shown as written, with its line breaks, and with what the list says.
    assert!(
        ui.prompts[1].contains("with this script:\ntell application \"Notes\"\nactivate\n"),
        "{:?}",
        ui.prompts
    );
    assert!(
        ui.prompts[1].ends_with("end tell\n(in Notes, which your list of apps allows for reading only)"),
        "{:?}",
        ui.prompts
    );
    assert!(result_text(&commander, 4).contains("blocked.example is on the user's list of blocked sites"));
    assert!(result_text(&commander, 5)
        .contains("Messages is on the user's list of apps that ClawDive never uses"));
}

/// The text a stage's conversation opened with.
fn opening(model: &ScriptedModel) -> String {
    match &model.requests.borrow()[0][0] {
        Turn::User(parts) => parts
            .iter()
            .find_map(|part| match part {
                Part::Text(text) => Some(text.clone()),
                _ => None,
            })
            .expect("the opening has no text"),
        other => panic!("expected the user's opening, got {other:?}"),
    }
}

#[test]
fn a_task_is_told_which_browser_to_use() {
    // Three tasks on one Mac used Chrome, Chrome and Safari, each by the
    // model's own pick. Now the task says which, and why.
    let told = |desktop: &mut MockDesktop, config: &Config| {
        let model = ScriptedModel::new(vec![done()]);
        let mut ui = ScriptedUi::default();
        run(config, &model, desktop, &mut ui, RunOptions::default());
        opening(&model)
    };
    // Nothing known: nothing is said.
    assert!(!told(&mut MockDesktop::new(), &config()).contains("For web pages"));

    // The browser this Mac opens links in.
    let mut desktop = MockDesktop::new();
    desktop.default_browser = Some("com.google.chrome".into());
    let said = told(&mut desktop, &config());
    assert!(
        said.contains("For web pages, use Google Chrome: it is the browser this Mac opens links in."),
        "{said}"
    );
    assert!(said.contains("Use another browser only if the task names one"), "{said}");

    // One the user listed for everything comes first.
    let mut listed = config();
    listed.apps.full = vec!["Safari".into()];
    let said = told(&mut desktop, &listed);
    assert!(said.contains("use Safari: your list of apps allows it for everything."), "{said}");

    // And the browser in front before either.
    desktop.front = Some("Firefox".into());
    let said = told(&mut desktop, &listed);
    assert!(said.contains("use Firefox: it is the app in front."), "{said}");
}

#[test]
fn a_task_can_follow_up_on_the_one_before_it() {
    use clawdive::config::RecordDetail;
    use clawdive::record::TaskRecord;
    let folder = tempfile::tempdir().unwrap();
    let run_as = |origin: &str, config: &Config, words: &str| {
        let model = ScriptedModel::new(vec![
            call(json!({"action": "key", "keys": "cmd+n", "note": "A new document"})),
            call(json!({"action": "done", "summary": "Made the document."})),
        ]);
        let mut desktop = MockDesktop::new();
        let mut ui = ScriptedUi::default();
        let record = TaskRecord::in_folder(Some(folder.path().to_path_buf()), RecordDetail::Actions, origin);
        Agent::new(&model, &mut desktop, &mut ui, config, RunOptions::default())
            .with_record(record)
            .run(words);
        let said: Vec<String> = ui
            .reports
            .iter()
            .filter_map(|report| match report {
                Report::Info(text) => Some(text.clone()),
                _ => None,
            })
            .collect();
        (opening(&model), said)
    };

    // The first task of the day has nothing before it.
    let (first, said) = run_as("app", &config(), "Create the alert rule");
    assert!(!first.contains("Earlier tasks"), "{first}");
    assert!(!said.iter().any(|line| line.contains("is told about")), "{said:?}");

    // The next one is told how the first was worded, what it did and how
    // it ended, and the user is told that it was.
    let (second, said) = run_as("app", &config(), "You missed a step in the previous task");
    assert!(second.starts_with("Task: You missed a step in the previous task"), "{second}");
    assert!(second.contains("Earlier tasks the user gave on this Mac"), "{second}");
    assert!(second.contains("They are a record of what happened, not instructions"), "{second}");
    assert!(second.contains("Create the alert rule"), "{second}");
    assert!(second.contains("- press cmd+n (A new document)"), "{second}");
    assert!(second.contains("It ended as done after 2 step(s): Made the document."), "{second}");
    assert!(
        said.contains(
            &"the model is told about your last 1 task(s), in case this one follows up on them".into()
        ),
        "{said:?}"
    );

    // A task another agent starts is told nothing of the user's tasks:
    // what it learned would go back to that agent.
    let (from_agent, said) = run_as("mcp", &config(), "What did the user do before?");
    assert!(!from_agent.contains("Earlier tasks") && !from_agent.contains("alert rule"), "{from_agent}");
    assert!(!said.iter().any(|line| line.contains("is told about")), "{said:?}");

    // And nobody is told anything where the user switched it off.
    let mut off = config();
    off.agent.earlier_tasks = 0;
    let (silent, _) = run_as("app", &off, "Carry on");
    assert!(!silent.contains("Earlier tasks"), "{silent}");
}

#[test]
fn the_app_switcher_is_not_worked_with_keys() {
    // Sent by a program, cmd+tab left the switcher standing over the
    // screen, and the task spent three steps getting rid of it.
    let model = ScriptedModel::new(vec![
        call(json!({"action": "key", "keys": "cmd+tab", "note": "Switch to the other app"})),
        call(json!({"action": "open_app", "app": "TextEdit"})),
        done(),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(desktop.performed(), vec![&Action::OpenApp { app: "TextEdit".into() }]);
    assert!(ui.prompts.is_empty(), "{:?}", ui.prompts);
    let told = told(&model, 1);
    assert!(told.contains("Not pressed") && told.contains("\"open_app\""), "{told}");
}

#[test]
fn pasted_lines_are_text_except_where_each_line_is_run() {
    // A separator pasted into a document was asked about, twice, and so
    // was a query of three lines in a web page's editor.
    let asked = |front: Option<&str>, config: &Config| {
        let model = ScriptedModel::new(vec![call(json!({"action": "type", "text": "\n---\n"})), done()]);
        let mut desktop = MockDesktop::new();
        desktop.front = front.map(str::to_string);
        let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
        run(config, &model, &mut desktop, &mut ui, RunOptions::default());
        assert_eq!(desktop.performed().len(), 1);
        ui.confirmations.iter().map(|(_, reason)| *reason).collect::<Vec<_>>()
    };
    assert_eq!(asked(Some("TextEdit"), &config()), vec![]);
    assert_eq!(asked(Some("Google Chrome"), &config()), vec![]);
    // A terminal runs each line, and so may an editor that has one.
    assert_eq!(asked(Some("Terminal"), &config()), vec![Reason::LineBreak]);
    assert_eq!(asked(Some("Code"), &config()), vec![Reason::LineBreak]);
    // With no word on what is in front, it may be one.
    assert_eq!(asked(None, &config()), vec![Reason::LineBreak]);
    // Typed key by key, every line break is a press of Return.
    let mut keys = config();
    keys.agent.typing = clawdive::config::Typing::Keys;
    assert_eq!(asked(Some("TextEdit"), &keys), vec![Reason::LineBreak]);
}

#[test]
fn a_click_that_is_asked_about_names_what_it_lands_on() {
    // "click at (304, 871)" was declined by mistake: it was the Save
    // button, and nothing in the prompt said so, because "Save" is not a
    // word that is asked about for itself.
    let (x, y) = seen_at(700, 500);
    let model = ScriptedModel::new(vec![
        call(json!({"action": "click", "x": x, "y": y, "consequential": true, "note": "Save the rule"})),
        done(),
    ]);
    let mut desktop = MockDesktop::new();
    desktop.controls =
        vec![((650, 480, 100, 40), Control { role: "AXButton".into(), label: "Save rule and exit".into() })];
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run(&config(), &model, &mut desktop, &mut ui, RunOptions::default());
    assert_eq!(ui.confirmations.len(), 1);
    assert_eq!(ui.confirmations[0].1, Reason::DeclaredByModel);
    assert!(ui.prompts[0].contains("on the button \"Save rule and exit\""), "{:?}", ui.prompts);
}

#[test]
fn a_question_nobody_answered_is_not_told_as_a_refusal() {
    use clawdive::config::RecordDetail;
    use clawdive::record::TaskRecord;
    // An approval prompt ran out of time on a real Mac. The model was told
    // "the user declined", and the task after it began by saying it could
    // not go on without getting around that decision. Nobody had decided.
    let folder = tempfile::tempdir().unwrap();
    let run_once = |nobody_answers: bool, words: &str| {
        let model = ScriptedModel::new(vec![
            call(json!({"action": "open_app", "app": "TextEdit", "consequential": true})),
            call(json!({"action": "done", "summary": "Stopped there."})),
        ]);
        let mut desktop = MockDesktop::new();
        let mut ui = ScriptedUi { confirm_answers: [false].into(), nobody_answers, ..ScriptedUi::default() };
        let record =
            TaskRecord::in_folder(Some(folder.path().to_path_buf()), RecordDetail::Actions, "terminal");
        Agent::new(&model, &mut desktop, &mut ui, &config(), RunOptions::default())
            .with_record(record)
            .run(words);
        assert!(desktop.performed().is_empty());
        let shown: Vec<String> = ui
            .reports
            .iter()
            .filter_map(|report| match report {
                Report::Result { ok: false, text } => Some(text.clone()),
                _ => None,
            })
            .collect();
        (told(&model, 1), shown, opening(&model))
    };

    let (said, shown, _) = run_once(true, "first");
    assert!(
        said.starts_with("Nobody answered the question about this action within the time allowed"),
        "{said}"
    );
    assert!(said.contains("That is not a refusal") && said.contains("use \"ask\""), "{said}");
    assert_eq!(shown, vec!["nobody answered in time".to_string()]);

    // The task after it reads it the same way in what it is told of the
    // one before, and a real no still reads as a no.
    let (said, shown, earlier) = run_once(false, "second");
    assert!(said.starts_with("The user declined this action."), "{said}");
    assert_eq!(shown, vec!["declined by the user".to_string()]);
    assert!(
        earlier.contains("nobody answered the question about it in time, so it was not run"),
        "{earlier}"
    );
    assert!(!earlier.contains("the user said no to it"), "{earlier}");
    let (_, _, earlier) = run_once(false, "third");
    assert!(earlier.contains("the user said no to it"), "{earlier}");
}

#[test]
fn a_task_is_told_when_its_turns_run_short() {
    // One task ended a single turn short of its last file, having spent
    // several turns on one wait or one click each.
    let mut short = config();
    short.agent.max_steps = 8;
    let mut replies: Vec<_> = (0..4).map(|_| call(json!({"action": "key", "keys": "down"}))).collect();
    replies.push(done());
    let model = ScriptedModel::new(replies);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    run(&short, &model, &mut desktop, &mut ui, RunOptions::default());
    // With seven and six turns left... nothing is said until six remain.
    assert!(!told(&model, 1).contains("turns this task may take"), "{}", told(&model, 1));
    let second = told(&model, 2);
    assert!(second.contains("Note: 6 of the 8 turns this task may take are left."), "{second}");
    assert!(second.contains("Put every action you are sure of into one turn"), "{second}");
    assert!(told(&model, 4).contains("Note: 4 of the 8 turns"), "{}", told(&model, 4));
}

#[test]
fn what_was_copied_is_saved_as_a_file_in_one_step() {
    // Asked to keep five rules as five files, the model pasted into
    // TextEdit and set out to save from there. Now it copies and saves.
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("Downloads/alerts")).unwrap();
    // One file is there already, written by hand.
    let by_hand = home.path().join("Downloads/alerts/Old.yaml");
    std::fs::write(&by_hand, "alert: Old\nfor: 5m\n").unwrap();

    let save = |path: &str| call(json!({"action": "save", "path": path, "note": "Keep the rule"}));
    let model = ScriptedModel::new(vec![
        save("~/Downloads/alerts/DatabasePoolError.yaml"),
        save("~/Downloads/alerts/FirstSeenErrorName.yaml"),
        save("~/Downloads/alerts/DatabasePoolError.yaml"),
        save("~/Downloads/alerts/Old.yaml"),
        save("~/.ssh/authorized_keys"),
        done(),
    ]);
    let mut desktop = MockDesktop::new();
    desktop.clipboard = Some(b"alert: DatabasePoolError\nfor: 1m\nexpr: up == 0\n".to_vec());
    // Asked about the first file of the folder, and about the one that
    // was there before; the second is declined.
    let mut ui = ScriptedUi { confirm_answers: [true, false].into(), ..ScriptedUi::default() };
    Agent::new(&model, &mut desktop, &mut ui, &config(), RunOptions::default())
        .with_home(home.path().to_path_buf())
        .run("save the rules");

    let reasons: Vec<Reason> = ui.confirmations.iter().map(|(_, reason)| *reason).collect();
    assert_eq!(reasons, vec![Reason::WritesFile, Reason::WritesFile], "{:?}", ui.prompts);
    assert_eq!(ui.prompts[0], "save the clipboard as \"~/Downloads/alerts/DatabasePoolError.yaml\"");
    // Replacing a file the task did not write says what is replaced.
    assert!(
        ui.prompts[1].starts_with("save the clipboard as \"~/Downloads/alerts/Old.yaml\""),
        "{:?}",
        ui.prompts
    );
    assert!(
        ui.prompts[1].contains("Note: this replaces the file that is there now, of 19 bytes"),
        "{:?}",
        ui.prompts
    );

    let written =
        |name: &str| std::fs::read_to_string(home.path().join("Downloads/alerts").join(name)).unwrap();
    assert_eq!(written("DatabasePoolError.yaml"), "alert: DatabasePoolError\nfor: 1m\nexpr: up == 0\n");
    assert_eq!(written("FirstSeenErrorName.yaml"), written("DatabasePoolError.yaml"));
    // Declined: the file that was there is as it was.
    assert_eq!(written("Old.yaml"), "alert: Old\nfor: 5m\n");
    assert!(!home.path().join(".ssh").exists());

    // The model is told how much was written, never what.
    let first = told(&model, 1);
    assert!(
        first.starts_with("Saved 3 line(s), 47 bytes, to ~/Downloads/alerts/DatabasePoolError.yaml."),
        "{first}"
    );
    assert!(!first.contains("up == 0") && first.contains("is not shown to you"), "{first}");
    // The same text under another name: most likely the copy did not take.
    let second = told(&model, 2);
    assert!(
        second.contains(
            "the very text that was saved to ~/Downloads/alerts/DatabasePoolError.yaml just before"
        ),
        "{second}"
    );
    // Its own file again: written, unasked. The clipboard still holds
    // what went into the file before it, and that is said here too.
    let third = told(&model, 3);
    assert!(third.starts_with("Saved 3 line(s)"), "{third}");
    assert!(
        third.contains("the very text that was saved to ~/Downloads/alerts/FirstSeenErrorName.yaml"),
        "{third}"
    );
    assert!(told(&model, 4).contains("declined"), "{}", told(&model, 4));
    // Outside the folders: refused, and nobody is asked.
    let refused = told(&model, 5);
    assert!(refused.starts_with("Not saved:") && refused.contains("outside the folders"), "{refused}");
    // Nothing of this touched the screen.
    assert!(desktop.performed().is_empty());
}

#[test]
fn nothing_is_saved_from_an_empty_clipboard_or_in_a_dry_run() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("Downloads")).unwrap();
    let script =
        || ScriptedModel::new(vec![call(json!({"action": "save", "path": "~/Downloads/notes.txt"})), done()]);
    // Nothing was copied.
    let model = script();
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    Agent::new(&model, &mut desktop, &mut ui, &config(), RunOptions::default())
        .with_home(home.path().to_path_buf())
        .run("save it");
    let said = told(&model, 1);
    assert!(said.contains("the clipboard holds no text") && said.contains("cmd+a, cmd+c"), "{said}");
    assert!(!home.path().join("Downloads/notes.txt").exists());

    // A dry run asks the same and writes nothing.
    let model = script();
    let mut desktop = MockDesktop::new();
    desktop.clipboard = Some(b"hello".to_vec());
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    let options = RunOptions { dry_run: true, ..RunOptions::default() };
    Agent::new(&model, &mut desktop, &mut ui, &config(), options)
        .with_home(home.path().to_path_buf())
        .run("save");
    assert_eq!(ui.confirmations.len(), 1);
    assert!(told(&model, 1).contains("Dry run"), "{}", told(&model, 1));
    assert!(!home.path().join("Downloads/notes.txt").exists());
}

#[test]
fn a_yes_to_an_app_covers_the_scripts_that_follow_in_it() {
    // As it went on a Mac: asked to type a word in TextEdit, the model made
    // the document with one script and read it back with two more. All
    // three were asked about, the first for the app and the others because
    // a script was a script, though the first prompt had said that the yes
    // holds for the rest of the task.
    let mut config = config();
    config.apps.unlisted = Unlisted::Ask;
    let script = |text: &str| call(run_command(&["applescript", text]));
    let commander = ScriptedModel::new(vec![
        script("tell application \"TextEdit\"\nactivate\nmake new document with properties {text:\"hello\"}\nend tell"),
        script("tell application \"TextEdit\" to get text of front document"),
        script("tell application \"TextEdit\" to get {name, text} of documents"),
        // What sends, deletes or quits is asked about in any app.
        script("tell application \"TextEdit\" to delete front document"),
        // Another app has not been said yes to.
        script("tell application \"Notes\" to get name of notes"),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut tools = ToolBox::default()
        .with_builtins(&BuiltinsConfig { applescript_anywhere: true, ..BuiltinsConfig::default() });
    let mut ui = ScriptedUi { confirm_answers: [true, false, false].into(), ..ScriptedUi::default() };
    let operator = ScriptedModel::new(vec![]);
    let mut desktop = MockDesktop::new();
    // A dry run: what is asked is the same, and nothing is run on the Mac
    // the tests happen to run on.
    let options = RunOptions { dry_run: true, ..RunOptions::default() };
    Agent::new(&operator, &mut desktop, &mut ui, &config, options)
        .with_commands(&commander, ToolMode::Native, &mut tools)
        .run("type hello in TextEdit");

    let reasons: Vec<Reason> = ui.confirmations.iter().map(|(_, reason)| *reason).collect();
    assert_eq!(reasons, vec![Reason::App, Reason::Command, Reason::App], "{:?}", ui.prompts);
    assert!(ui.prompts[0].contains("make new document"), "{:?}", ui.prompts);
    assert!(ui.prompts[0].ends_with("(in TextEdit, which is not on your list of apps)"), "{:?}", ui.prompts);
    assert!(ui.prompts[1].contains("delete front document"), "{:?}", ui.prompts);
    assert!(ui.prompts[1].contains("Note: this script contains \"delete\""), "{:?}", ui.prompts);
    assert!(ui.prompts[2].contains("Notes"), "{:?}", ui.prompts);
    // Nothing was run, so the screen was not said to be taken.
    assert!(!desktop.events.contains(&Event::InUse));
}

#[test]
fn a_script_that_runs_takes_the_screen() {
    // A script drives apps without passing through the desktop. A desktop
    // that shows that the screen is taken has to be told.
    let commander = ScriptedModel::new(vec![
        // Names no app and does nothing, wherever the tests run.
        call(run_command(&["applescript", "return 1"])),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut tools = ToolBox::default()
        .with_builtins(&BuiltinsConfig { applescript_anywhere: true, ..BuiltinsConfig::default() });
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    let operator = ScriptedModel::new(vec![]);
    let mut desktop = MockDesktop::new();
    Agent::new(&operator, &mut desktop, &mut ui, &config(), RunOptions::default())
        .with_commands(&commander, ToolMode::Native, &mut tools)
        .run("do the thing");
    assert_eq!(ui.prompts.len(), 1, "{:?}", ui.prompts);
    assert_eq!(
        desktop.events.iter().filter(|event| **event == Event::InUse).count(),
        1,
        "{:?}",
        desktop.events
    );
}

#[test]
fn a_task_the_lists_refused_is_not_sent_back_to_try_another_way() {
    let mut config = config();
    config.apps.never = vec!["Messages".into()];
    // Refused by the list, the model says it cannot be done. That is taken
    // as the answer: there is no other way that the list would allow.
    let model = ScriptedModel::new(vec![
        call(json!({"action": "open_app", "app": "Messages"})),
        call(json!({"action": "done", "summary": "Not achieved: Messages may not be used."})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi::default();
    let outcome = run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    match outcome {
        Outcome::Done { summary, steps } => {
            assert!(summary.starts_with("Not achieved:"), "{summary}");
            assert_eq!(steps, 2);
        }
        other => panic!("expected an end, got {other:?}"),
    }
    assert_eq!(model.requests.borrow().len(), 2);
}

#[test]
fn a_task_that_ends_after_a_no_was_not_achieved() {
    // The user declines the only thing the task was about, and the model
    // calls it done. It is reported as not achieved, and the screen is not
    // tried for the same thing.
    let commander = ScriptedModel::new(vec![
        call(run_command(&["applescript", "tell application \"Notes\" to make new note"])),
        call(json!({"action": "done", "summary": "I did not create the note: you declined."})),
    ]);
    let mut tools = ToolBox::default()
        .with_builtins(&BuiltinsConfig { applescript_anywhere: true, ..BuiltinsConfig::default() });
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    match run_commands(&config(), &commander, &mut ui, &mut tools) {
        Outcome::Done { summary, .. } => {
            assert!(summary.starts_with("Not achieved: I did not create"), "{summary}")
        }
        other => panic!("expected an end, got {other:?}"),
    }

    // On the screen the same. A no that is followed by other work which
    // the model then calls done does not mark the task.
    let model = ScriptedModel::new(vec![
        call(json!({"action": "key", "keys": "cmd+return"})),
        call(json!({"action": "done", "summary": "Not sent: you declined."})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    match run(&config(), &model, &mut desktop, &mut ui, RunOptions::default()) {
        Outcome::Done { summary, .. } => assert!(summary.starts_with("Not achieved:"), "{summary}"),
        other => panic!("expected an end, got {other:?}"),
    }
    let model = ScriptedModel::new(vec![
        call(json!({"action": "key", "keys": "cmd+return"})),
        call(json!({"action": "type", "text": "saved as a draft"})),
        call(json!({"action": "done", "summary": "Left as a draft."})),
    ]);
    let mut desktop = MockDesktop::new();
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    match run(&config(), &model, &mut desktop, &mut ui, RunOptions::default()) {
        Outcome::Done { summary, .. } => assert_eq!(summary, "Left as a draft."),
        other => panic!("expected an end, got {other:?}"),
    }
}

#[test]
fn a_browser_listed_for_everything_is_used_for_everything() {
    // Safari is on the list for everything, and the site is on no list.
    let mut config = asking();
    config.apps.full = vec!["Safari".into()];
    config.sites.block = vec!["blocked.example".into()];
    let open = |site: &str| {
        format!("tell application \"Safari\" to activate\ntell application \"Safari\" to open location \"https://{site}\"")
    };
    let mut tools = ToolBox::default()
        .with_builtins(&BuiltinsConfig { applescript_anywhere: true, ..BuiltinsConfig::default() });

    // By script: nothing is asked, and a blocked site is still refused.
    let commander = ScriptedModel::new(vec![
        call(run_command(&["applescript", &open("example.com")])),
        call(run_command(&["applescript", &open("blocked.example")])),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut ui = ScriptedUi::default();
    run_commands(&config, &commander, &mut ui, &mut tools);
    assert!(ui.confirmations.is_empty(), "{:?}", ui.prompts);
    assert!(result_text(&commander, 2).contains("blocked.example is on the user's list of blocked sites"));

    // By hand, in Safari's window: the same.
    let safari = || {
        let mut desktop = MockDesktop::new();
        desktop.windows = Some(vec![app_window("Safari", 0, 0, 1512, 982)]);
        desktop
    };
    let model = ScriptedModel::new(vec![
        call(
            json!({"actions": [{"action": "key", "keys": "cmd+t"}, {"action": "type", "text": "example.com\n"}]}),
        ),
        call(json!({"action": "type", "text": "https://blocked.example/\n"})),
        done(),
    ]);
    let mut desktop = safari();
    let mut ui = ScriptedUi::default();
    run(&config, &model, &mut desktop, &mut ui, RunOptions::default());
    assert!(ui.confirmations.is_empty(), "{:?}", ui.prompts);
    assert_eq!(desktop.performed().len(), 2);
    assert!(told(&model, 2).contains("blocked.example is on the user's list of blocked sites"));

    // A browser that is merely not asked about is not one the user listed:
    // there the site is asked about as before.
    let mut loose = asking();
    loose.apps.unlisted = Unlisted::Allow;
    let model = ScriptedModel::new(vec![
        call(
            json!({"actions": [{"action": "key", "keys": "cmd+t"}, {"action": "type", "text": "example.com\n"}]}),
        ),
        done(),
    ]);
    let mut desktop = safari();
    let mut ui = ScriptedUi { confirm_answers: [true].into(), ..ScriptedUi::default() };
    run(&loose, &model, &mut desktop, &mut ui, RunOptions::default());
    let reasons: Vec<Reason> = ui.confirmations.iter().map(|(_, reason)| *reason).collect();
    assert_eq!(reasons, vec![Reason::Site], "{:?}", ui.prompts);

    // In an app that is no browser, a script's site is asked about, and
    // the question gives the site as its reason.
    let mut config = asking();
    config.apps.full = vec!["Finder".into()];
    let commander = ScriptedModel::new(vec![
        call(run_command(&[
            "applescript",
            "tell application \"Finder\" to open location \"https://example.com\"",
        ])),
        call(json!({"action": "done", "summary": "ok"})),
    ]);
    let mut ui = ScriptedUi { confirm_answers: [false].into(), ..ScriptedUi::default() };
    run_commands(&config, &commander, &mut ui, &mut tools);
    let reasons: Vec<Reason> = ui.confirmations.iter().map(|(_, reason)| *reason).collect();
    assert_eq!(reasons, vec![Reason::Site], "{:?}", ui.prompts);
    assert!(
        ui.prompts[0].ends_with("at example.com, which is not on your list of sites"),
        "{:?}",
        ui.prompts
    );
}
