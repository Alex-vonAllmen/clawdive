//! The agent loop: screenshot, ask the model, gate the action, act, repeat.

use crate::config::{Config, ToolMode};
use crate::desktop::{prepare, Desktop, Frame, Shot};
use crate::llm::pricing::{CallUsage, Totals};
use crate::llm::{images_to_skip, AssistantTurn, Model, Part, Request, ToolResult, Turn};
use crate::prompt;
use crate::ui::{Report, Ui};
use anyhow::Result;
use clawdive_core::action::{Action, Step};
use clawdive_core::budget::Budget;
use clawdive_core::extract;
use clawdive_core::geometry::{in_stop_corner, CoordSpace, ScreenPoint};
use clawdive_core::policy::{authorize, Authorization, ConfirmMode};
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Distance from the top-left corner, in points, that counts as the stop
/// gesture.
const STOP_MARGIN: u32 = 2;
/// Consecutive unusable replies tolerated before the run fails.
const MAX_STRIKES: u32 = 3;

/// Per-run options that are not part of the saved configuration.
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    /// Ask the model and gate actions as usual, but do not execute them.
    pub dry_run: bool,
    /// Write each screenshot and a step log to this directory.
    pub trace_dir: Option<PathBuf>,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The model called `done`, or answered in plain text twice.
    Done {
        /// The model's summary.
        summary: String,
        /// Steps taken.
        steps: u32,
    },
    /// The step limit was reached.
    StepLimit {
        /// Steps taken.
        steps: u32,
    },
    /// The user stopped the run.
    Stopped {
        /// How.
        reason: String,
        /// Steps taken.
        steps: u32,
    },
    /// The run could not continue.
    Failed {
        /// Why.
        error: String,
        /// Steps taken.
        steps: u32,
    },
}

/// Where a run's wall-clock time went.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timings {
    /// The whole run.
    pub total: Duration,
    /// Waiting for model replies, including retries.
    pub model: Duration,
    /// The slowest single model reply.
    pub slowest_call: Duration,
    /// Taking, scaling and encoding screenshots.
    pub capture: Duration,
    /// Executing actions on the desktop.
    pub action: Duration,
    /// Pauses: letting the screen settle, and waits the model asked for.
    pub settle: Duration,
    /// Waiting for the user to approve an action or answer a question.
    pub user: Duration,
}

fn seconds(duration: Duration) -> String {
    let secs = duration.as_secs_f64();
    if secs < 10.0 {
        format!("{secs:.2}s")
    } else {
        format!("{secs:.1}s")
    }
}

impl Timings {
    /// The line shown at the end of a run.
    pub fn summary(&self, calls: u32) -> String {
        let mut parts = vec![if calls > 1 {
            format!(
                "model {} ({calls} calls, average {}, slowest {})",
                seconds(self.model),
                seconds(self.model / calls),
                seconds(self.slowest_call)
            )
        } else {
            format!("model {}", seconds(self.model))
        }];
        parts.push(format!("screenshots {}", seconds(self.capture)));
        parts.push(format!("actions {}", seconds(self.action)));
        parts.push(format!("pauses {}", seconds(self.settle)));
        if !self.user.is_zero() {
            parts.push(format!("waiting for you {}", seconds(self.user)));
        }
        format!("time: {} total: {}", seconds(self.total), parts.join(", "))
    }
}

/// One run of the agent.
pub struct Agent<'a> {
    /// The model to ask.
    pub model: &'a dyn Model,
    /// The desktop to act on.
    pub desktop: &'a mut dyn Desktop,
    /// The user.
    pub ui: &'a mut dyn Ui,
    /// Configuration.
    pub config: &'a Config,
    /// Per-run options.
    pub options: RunOptions,
    /// Tokens and cost so far. Filled in by [`Agent::run`].
    pub totals: Totals,
    /// Where the time went. Filled in by [`Agent::run`].
    pub timings: Timings,
}

/// What one model call used.
struct CallStats {
    usage: Option<CallUsage>,
    model_time: Duration,
    request_bytes: u64,
}

/// What to send back to the model after a step.
struct Feedback {
    text: String,
    is_error: bool,
    follow_up: Vec<Part>,
}

/// Roughly how many bytes of screenshots a request carries. Screenshots
/// dominate the request, and every one still in the conversation is uploaded
/// again on each call.
fn image_bytes(turns: &[Turn], keep_images: Option<usize>) -> u64 {
    let skip = images_to_skip(turns, keep_images);
    turns
        .iter()
        .flat_map(|turn| match turn {
            Turn::User(parts) | Turn::ToolResults { follow_up: parts, .. } => parts.as_slice(),
            Turn::Assistant(_) => &[],
        })
        .filter_map(|part| match part {
            Part::Image(image) => Some(image.base64.len() as u64),
            Part::Text(_) => None,
        })
        .skip(skip)
        .sum()
}

impl<'a> Agent<'a> {
    /// An agent ready to run a task.
    pub fn new(
        model: &'a dyn Model,
        desktop: &'a mut dyn Desktop,
        ui: &'a mut dyn Ui,
        config: &'a Config,
        options: RunOptions,
    ) -> Agent<'a> {
        Agent { model, desktop, ui, config, options, totals: Totals::default(), timings: Timings::default() }
    }

    fn shoot(&mut self, label: &str) -> Result<Shot> {
        let started = Instant::now();
        let shot = self.shoot_untimed(label);
        self.timings.capture += started.elapsed();
        shot
    }

    fn shoot_untimed(&mut self, label: &str) -> Result<Shot> {
        let capture = self.desktop.capture()?;
        let shot = prepare(&capture, &self.config.screen)?;
        if let Some(dir) = &self.options.trace_dir {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(dir.join(format!("{label}.jpg")), &shot.jpeg);
        }
        Ok(shot)
    }

    fn trace(&self, line: &str) {
        use std::io::Write;
        let Some(dir) = &self.options.trace_dir else { return };
        let _ = std::fs::create_dir_all(dir);
        if let Ok(mut file) =
            std::fs::OpenOptions::new().create(true).append(true).open(dir.join("steps.log"))
        {
            let _ = writeln!(file, "{line}");
        }
    }

    /// Runs `task` to completion and reports how it ended. Token, cost and
    /// timing figures for the run are left in `totals` and `timings`.
    pub fn run(&mut self, task: &str) -> Outcome {
        self.totals = Totals::default();
        self.timings = Timings::default();
        let started = Instant::now();
        let outcome = self.run_steps(task);
        self.timings.total = started.elapsed();
        outcome
    }

    /// Shows and records what one model call used.
    fn report_call(&mut self, number: u32, call: &CallStats) {
        self.ui.report(&Report::Call {
            usage: call.usage,
            model_time: call.model_time,
            request_bytes: call.request_bytes,
        });
        let tokens = match &call.usage {
            Some(usage) => crate::llm::pricing::call_summary(usage),
            None => "no token counts reported".to_string(),
        };
        self.trace(&format!(
            "{number}\tmodel {}\t{} bytes of screenshots sent\t{tokens}",
            seconds(call.model_time),
            call.request_bytes
        ));
    }

    fn run_steps(&mut self, task: &str) -> Outcome {
        let space: CoordSpace = self.config.model.coordinates.into();
        let mode: ConfirmMode = self.config.agent.confirm.into();
        let native = self.config.model.tool_mode == ToolMode::Native;
        let settle = Duration::from_millis(self.config.screen.settle_ms);

        let first = match self.shoot("step-000") {
            Ok(shot) => shot,
            Err(error) => return Outcome::Failed { error: format!("{error:#}"), steps: 0 },
        };
        let mut frame = Frame { space, image: first.image.size, screen: first.screen };
        let system = prompt::system_prompt(self.config.model.tool_mode, space, first.image.size);
        let tools = if native { vec![prompt::tool_spec()] } else { Vec::new() };
        let mut turns = vec![Turn::User(vec![
            Part::Text(format!("Task: {task}\n\nThe current screen:")),
            Part::Image(first.image),
        ])];

        let mut budget = Budget::new(self.config.agent.max_steps);
        let mut strikes = 0u32;
        let mut plain_text_replies = 0u32;
        let mut agent_pointer: Option<ScreenPoint> = None;

        loop {
            let number = match budget.tick() {
                Ok(number) => number,
                Err(_) => return Outcome::StepLimit { steps: budget.used() },
            };
            let steps_before = number - 1;

            let request = Request { system: &system, turns: &turns, tools: &tools };
            let request_bytes = image_bytes(&turns, self.config.model.keep_images);
            let asked = Instant::now();
            let result = self.model.complete(&request);
            let model_time = asked.elapsed();
            self.timings.model += model_time;
            self.timings.slowest_call = self.timings.slowest_call.max(model_time);
            let reply = match result {
                Ok(reply) => reply,
                Err(error) => {
                    self.totals.record(None);
                    return Outcome::Failed { error: error.to_string(), steps: steps_before };
                }
            };
            self.totals.record(reply.usage.as_ref());
            for notice in self.model.notices() {
                self.ui.report(&Report::Info(notice));
            }
            let call = CallStats { usage: reply.usage, model_time, request_bytes };
            self.ui.report(&Report::ModelText(reply.text.clone()));
            turns.push(Turn::Assistant(reply.clone()));

            // Find the action: the first tool call, or a JSON object in the text.
            let arguments: Option<Value> = if native {
                reply.tool_calls.first().map(|call| call.arguments.clone())
            } else {
                extract::json_object(&reply.text)
            };
            let Some(arguments) = arguments else {
                self.report_call(number, &call);
                plain_text_replies += 1;
                if plain_text_replies >= 2 && !reply.text.trim().is_empty() {
                    // The model keeps answering in prose: take it as its answer.
                    return Outcome::Done { summary: reply.text.trim().to_string(), steps: number };
                }
                strikes += 1;
                if strikes >= MAX_STRIKES {
                    return Outcome::Failed {
                        error: "the model did not produce an action".into(),
                        steps: number,
                    };
                }
                let nudge = if native {
                    "No action was taken. Call the `computer` tool to act, or with action \"done\" to finish."
                } else {
                    "No action was taken. Reply with one JSON object that has an \"action\" field; use \
                     {\"action\": \"done\", \"summary\": \"...\"} to finish."
                };
                turns.push(feedback_turn(
                    &reply,
                    Feedback { text: nudge.into(), is_error: true, follow_up: Vec::new() },
                ));
                continue;
            };

            let step = match Step::from_json(&arguments) {
                Ok(step) => step,
                Err(error) => {
                    self.report_call(number, &call);
                    strikes += 1;
                    self.ui.report(&Report::Result { ok: false, text: format!("invalid action: {error}") });
                    if strikes >= MAX_STRIKES {
                        return Outcome::Failed {
                            error: format!(
                                "the model sent {MAX_STRIKES} invalid actions in a row; last error: {error}"
                            ),
                            steps: number,
                        };
                    }
                    turns.push(feedback_turn(
                        &reply,
                        Feedback {
                            text: format!("Invalid action: {error}"),
                            is_error: true,
                            follow_up: Vec::new(),
                        },
                    ));
                    continue;
                }
            };
            strikes = 0;
            plain_text_replies = 0;

            self.ui.report(&Report::Step {
                number,
                max: budget.max(),
                note: step.note.clone(),
                // The summary is printed in full when the run ends.
                action: match &step.action {
                    Action::Done { .. } => "done".to_string(),
                    action => action.describe(),
                },
            });
            self.trace(&format!("{number}\t{}", step.action.describe()));
            self.report_call(number, &call);

            let feedback = match &step.action {
                Action::Done { summary } => {
                    return Outcome::Done { summary: summary.clone(), steps: number };
                }
                Action::Ask { question } => {
                    let front = self.desktop.frontmost();
                    let asked = Instant::now();
                    let answer = self.ui.ask(question).filter(|answer| !answer.trim().is_empty());
                    self.timings.user += asked.elapsed();
                    if let Some(id) = front {
                        self.desktop.activate(&id);
                    }
                    let text = match answer {
                        Some(answer) => format!("The user answered: {answer}"),
                        None => "The user did not answer.".to_string(),
                    };
                    match self.after_step(number, &mut frame, text, false) {
                        Ok(feedback) => feedback,
                        Err(error) => return Outcome::Failed { error: format!("{error:#}"), steps: number },
                    }
                }
                Action::Wait { ms } => {
                    std::thread::sleep(Duration::from_millis(*ms));
                    self.timings.settle += Duration::from_millis(*ms);
                    match self.after_step(number, &mut frame, format!("Waited {ms} ms."), false) {
                        Ok(feedback) => feedback,
                        Err(error) => return Outcome::Failed { error: format!("{error:#}"), steps: number },
                    }
                }
                _ => {
                    // The stop gesture: the user parked the pointer in the
                    // top-left corner. Ignored if the agent put it there.
                    if self.config.agent.stop_corner {
                        if let Some((x, y)) = self.desktop.pointer() {
                            let agent_did_it = agent_pointer
                                .is_some_and(|p| in_stop_corner(i64::from(p.x), i64::from(p.y), STOP_MARGIN));
                            if in_stop_corner(x, y, STOP_MARGIN) && !agent_did_it {
                                return Outcome::Stopped {
                                    reason: "the pointer was moved to the top-left corner".into(),
                                    steps: steps_before,
                                };
                            }
                        }
                    }

                    let desktop = &mut *self.desktop;
                    let ui = &mut *self.ui;
                    let mut front: Option<String> = None;
                    let mut asked = false;
                    let mut user_time = Duration::ZERO;
                    let authorization = authorize(mode, step.clone(), |step, reason| {
                        asked = true;
                        front = desktop.frontmost();
                        let prompted = Instant::now();
                        let answer = ui.confirm(step, reason);
                        user_time += prompted.elapsed();
                        answer
                    });
                    self.timings.user += user_time;

                    match authorization {
                        Authorization::Declined(_) => {
                            self.ui
                                .report(&Report::Result { ok: false, text: "declined by the user".into() });
                            self.trace(&format!("{number}\tdeclined"));
                            Feedback {
                                text: "The user declined this action. Do not try to reach the same result \
                                       another way; continue with the rest of the task or finish."
                                    .into(),
                                is_error: true,
                                follow_up: Vec::new(),
                            }
                        }
                        Authorization::Approved(approved) => {
                            let acting = Instant::now();
                            if asked {
                                // Answering the prompt may have moved focus.
                                // Put it back only if it did: activating an
                                // app costs a few hundred milliseconds.
                                if let Some(id) = &front {
                                    if self.desktop.frontmost().as_deref() != Some(id.as_str()) {
                                        self.desktop.activate(id);
                                    }
                                }
                            }
                            let (text, failed) = if self.options.dry_run {
                                ("Dry run: the action was not executed.".to_string(), false)
                            } else {
                                match self.desktop.perform(&approved, &frame) {
                                    Ok(()) => ("Done.".to_string(), false),
                                    Err(error) => (format!("The action failed: {error:#}"), true),
                                }
                            };
                            self.timings.action += acting.elapsed();
                            if !self.options.dry_run {
                                agent_pointer = match approved.action() {
                                    Action::Click { at, .. }
                                    | Action::Move { at }
                                    | Action::Scroll { at, .. } => Some(frame.to_screen(*at)),
                                    Action::Drag { to, .. } => Some(frame.to_screen(*to)),
                                    _ => agent_pointer,
                                };
                            }
                            self.ui.report(&Report::Result { ok: !failed, text: text.clone() });
                            std::thread::sleep(settle);
                            self.timings.settle += settle;
                            match self.after_step(number, &mut frame, text, failed) {
                                Ok(feedback) => feedback,
                                Err(error) => {
                                    return Outcome::Failed { error: format!("{error:#}"), steps: number }
                                }
                            }
                        }
                    }
                }
            };
            turns.push(feedback_turn(&reply, feedback));
        }
    }

    /// Takes the screenshot that follows a step and packages the feedback.
    fn after_step(
        &mut self,
        number: u32,
        frame: &mut Frame,
        text: String,
        is_error: bool,
    ) -> Result<Feedback> {
        let shot = self.shoot(&format!("step-{number:03}"))?;
        frame.image = shot.image.size;
        frame.screen = shot.screen;
        Ok(Feedback {
            text,
            is_error,
            follow_up: vec![Part::Text("The screen now:".into()), Part::Image(shot.image)],
        })
    }
}

/// Builds the turn that answers `reply`.
///
/// Every tool call needs a result, so calls beyond the first are answered as
/// skipped. A reply without tool calls is answered with a plain user turn.
fn feedback_turn(reply: &AssistantTurn, feedback: Feedback) -> Turn {
    if reply.tool_calls.is_empty() {
        let mut parts = vec![Part::Text(if feedback.is_error {
            format!("Error: {}", feedback.text)
        } else {
            feedback.text
        })];
        parts.extend(feedback.follow_up);
        return Turn::User(parts);
    }
    let mut results = Vec::with_capacity(reply.tool_calls.len());
    for (index, call) in reply.tool_calls.iter().enumerate() {
        results.push(if index == 0 {
            ToolResult { call_id: call.id.clone(), text: feedback.text.clone(), is_error: feedback.is_error }
        } else {
            ToolResult {
                call_id: call.id.clone(),
                text: "Skipped: only the first action of a turn runs. Send one action per turn.".into(),
                is_error: true,
            }
        });
    }
    Turn::ToolResults { results, follow_up: feedback.follow_up }
}
