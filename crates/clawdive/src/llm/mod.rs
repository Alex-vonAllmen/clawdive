//! Provider-neutral conversation types and the [`Model`] trait.
//!
//! The agent builds a list of [`Turn`]s. Each adapter serialises that list to
//! its own wire format and parses the reply back into an [`AssistantTurn`].

pub mod anthropic;
pub mod http;
pub mod interrupt;
pub mod openai;
pub mod pricing;

use crate::config::{ModelConfig, Provider};
use anyhow::Result;
use clawdive_core::geometry::Size;
use serde_json::Value;
use std::fmt;

/// A screenshot ready to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// MIME type, such as `image/jpeg`.
    pub media_type: String,
    /// The image bytes, base64-encoded without line breaks.
    pub base64: String,
    /// Pixel size of the image.
    pub size: Size,
}

/// A piece of user-side content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// Plain text.
    Text(String),
    /// An image.
    Image(Image),
}

/// A tool call made by the model.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    /// The provider's id for this call, echoed back with its result.
    pub id: String,
    /// Tool name.
    pub name: String,
    /// Arguments, already parsed from JSON.
    pub arguments: Value,
}

/// The result of one tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    /// The id of the call this answers.
    pub call_id: String,
    /// What happened.
    pub text: String,
    /// Whether the call failed or was declined.
    pub is_error: bool,
}

/// The model's reply.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AssistantTurn {
    /// Visible text.
    pub text: String,
    /// Tool calls, in order.
    pub tool_calls: Vec<ToolCall>,
    /// Provider-specific payload to send back verbatim on the next request
    /// (Anthropic content blocks, OpenAI `tool_calls`). Adapters fall back to
    /// rebuilding the message from the fields above when this is `None`.
    pub raw: Option<Value>,
    /// Tokens used by the call that produced this turn, and their cost, if
    /// the server reported usage.
    pub usage: Option<pricing::CallUsage>,
}

/// One entry in the conversation.
#[derive(Debug, Clone, PartialEq)]
pub enum Turn {
    /// Content from the user side.
    User(Vec<Part>),
    /// A model reply.
    Assistant(AssistantTurn),
    /// Results for every tool call of the preceding assistant turn, followed
    /// by more user-side content (the new screenshot).
    ToolResults {
        /// One result per call, in call order.
        results: Vec<ToolResult>,
        /// Content sent right after the results.
        follow_up: Vec<Part>,
    },
}

/// A tool offered to the model.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolSpec {
    /// Tool name.
    pub name: String,
    /// What the tool does.
    pub description: String,
    /// JSON Schema of its arguments.
    pub parameters: Value,
}

/// Everything needed for one model call.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    /// System prompt.
    pub system: &'a str,
    /// Conversation so far.
    pub turns: &'a [Turn],
    /// Tools on offer. Empty in JSON mode.
    pub tools: &'a [ToolSpec],
}

/// Why a model call failed.
#[derive(Debug)]
pub enum LlmError {
    /// The server answered with an error status.
    Http {
        /// HTTP status code.
        status: u16,
        /// Response body, truncated.
        body: String,
    },
    /// The request never completed (DNS, TLS, timeout, connection refused).
    Transport(String),
    /// The server's reply was not in the expected shape.
    Protocol(String),
    /// The model declined the request.
    Refused(String),
    /// No credentials were available.
    Auth(String),
    /// The task was told to stop while the request waited for the model.
    Interrupted,
}

impl fmt::Display for LlmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LlmError::Http { status, body } => write!(f, "model server returned HTTP {status}: {body}"),
            LlmError::Transport(message) => write!(f, "could not reach the model server: {message}"),
            LlmError::Protocol(message) => write!(f, "unexpected reply from the model server: {message}"),
            LlmError::Refused(message) => write!(f, "the model declined the request: {message}"),
            LlmError::Auth(message) => write!(f, "{message}"),
            LlmError::Interrupted => write!(f, "stopped while waiting for the model"),
        }
    }
}

impl std::error::Error for LlmError {}

/// A model that can continue a conversation.
pub trait Model {
    /// Sends the conversation and returns the model's reply.
    fn complete(&self, request: &Request<'_>) -> Result<AssistantTurn, LlmError>;

    /// A short description for logs, such as `anthropic:claude-opus-5-5`.
    fn describe(&self) -> String;

    /// Warnings about the server's setup that the user should see, such as
    /// a context window too small for screenshots. Each is returned once.
    fn notices(&self) -> Vec<String> {
        Vec::new()
    }
}

/// A model for a job beside the main one, such as reading what is about to
/// be sent or checking a result: built for that job, lent by the caller,
/// or missing.
pub enum Reader<'a> {
    /// One built for the job.
    Own(Box<dyn Model>),
    /// One that belongs to the caller.
    Lent(&'a dyn Model),
    /// None, and why. Whoever needs it decides what that means; it never
    /// means that the job counts as done.
    Missing(String),
}

impl Reader<'_> {
    /// The model, or why there is none.
    pub fn model(&self) -> Result<&dyn Model, &str> {
        match self {
            Reader::Own(model) => Ok(model.as_ref()),
            Reader::Lent(model) => Ok(*model),
            Reader::Missing(why) => Err(why),
        }
    }
}

/// Builds the adapter the configuration asks for.
pub fn build(config: &ModelConfig) -> Result<Box<dyn Model>> {
    Ok(match config.provider {
        Provider::Openai => Box::new(openai::OpenAiModel::new(config.clone())?),
        Provider::Anthropic => Box::new(anthropic::AnthropicModel::new(config.clone())?),
    })
}

/// What [`Model::describe`] says of the model these settings name, without
/// building it: building looks the key up, and this is only for naming.
pub fn describe(config: &ModelConfig) -> String {
    match config.provider {
        Provider::Openai => format!("openai-compatible:{} at {}", config.model, config.base_url),
        Provider::Anthropic => format!("anthropic:{}", config.model),
    }
}

/// Which model does which job in a task, on one line, for the top of its
/// log. `main` is the model the task was started with; the other two are
/// named in the settings, and fall to `main` where they are not.
///
/// The line named the main model alone. A task that was worked from the
/// outline of a window was done by the model for commands from start to
/// finish, and its log named a model that was never called.
pub fn jobs_line(main: &str, models: &crate::config::ModelsConfig) -> String {
    let commands = models.commander.as_ref().map(describe).unwrap_or_else(|| main.to_string());
    let positions = models.pointer.as_ref().map(describe).unwrap_or_else(|| main.to_string());
    if commands == main && positions == main {
        format!("model: {main}")
    } else {
        format!("models: screen {main}; commands and window outlines {commands}; positions {positions}")
    }
}

/// Text that stands in for a screenshot dropped by `keep_images`.
pub const OMITTED_IMAGE: &str = "[earlier screenshot omitted]";

/// How many of the oldest images to replace with [`OMITTED_IMAGE`].
pub(crate) fn images_to_skip(turns: &[Turn], keep: Option<usize>) -> usize {
    let Some(keep) = keep else { return 0 };
    let total: usize = turns
        .iter()
        .map(|turn| match turn {
            Turn::User(parts) | Turn::ToolResults { follow_up: parts, .. } => {
                parts.iter().filter(|part| matches!(part, Part::Image(_))).count()
            }
            Turn::Assistant(_) => 0,
        })
        .sum();
    total.saturating_sub(keep)
}

/// Converts a TOML value from `extra_body` to JSON.
pub(crate) fn toml_to_json(value: &toml::Value) -> Value {
    match value {
        toml::Value::String(s) => Value::String(s.clone()),
        toml::Value::Integer(i) => Value::from(*i),
        toml::Value::Float(f) => serde_json::Number::from_f64(*f).map_or(Value::Null, Value::Number),
        toml::Value::Boolean(b) => Value::Bool(*b),
        toml::Value::Datetime(d) => Value::String(d.to_string()),
        toml::Value::Array(items) => Value::Array(items.iter().map(toml_to_json).collect()),
        toml::Value::Table(table) => {
            Value::Object(table.iter().map(|(k, v)| (k.clone(), toml_to_json(v))).collect())
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    pub fn image(tag: &str) -> Image {
        Image { media_type: "image/jpeg".into(), base64: tag.into(), size: Size { w: 100, h: 50 } }
    }

    /// user(task + image A), assistant(tool call), results + image B,
    /// assistant(tool call), results + image C.
    pub fn sample_turns() -> Vec<Turn> {
        let call = |id: &str| ToolCall {
            id: id.into(),
            name: "computer".into(),
            arguments: serde_json::json!({"action": "click", "x": 1, "y": 2}),
        };
        vec![
            Turn::User(vec![Part::Text("task".into()), Part::Image(image("AAA"))]),
            Turn::Assistant(AssistantTurn {
                text: "clicking".into(),
                tool_calls: vec![call("c1")],
                raw: None,
                usage: None,
            }),
            Turn::ToolResults {
                results: vec![ToolResult { call_id: "c1".into(), text: "ok".into(), is_error: false }],
                follow_up: vec![Part::Text("screen".into()), Part::Image(image("BBB"))],
            },
            Turn::Assistant(AssistantTurn {
                text: String::new(),
                tool_calls: vec![call("c2")],
                raw: None,
                usage: None,
            }),
            Turn::ToolResults {
                results: vec![ToolResult { call_id: "c2".into(), text: "declined".into(), is_error: true }],
                follow_up: vec![Part::Image(image("CCC"))],
            },
        ]
    }

    #[test]
    fn skip_count() {
        let turns = sample_turns();
        assert_eq!(images_to_skip(&turns, None), 0);
        assert_eq!(images_to_skip(&turns, Some(5)), 0);
        assert_eq!(images_to_skip(&turns, Some(2)), 1);
        assert_eq!(images_to_skip(&turns, Some(1)), 2);
    }

    #[test]
    fn a_model_is_named_from_its_settings_as_it_names_itself() {
        for (provider, base_url) in
            [(Provider::Openai, "http://127.0.0.1:9/v1"), (Provider::Anthropic, "http://127.0.0.1:9")]
        {
            let config = ModelConfig {
                provider,
                base_url: base_url.into(),
                model: "some-model".into(),
                api_key_env: String::new(),
                ..ModelConfig::default()
            };
            let built = build(&config).expect("a model with no key to look up is built");
            assert_eq!(describe(&config), built.describe());
        }
    }

    #[test]
    fn the_top_of_a_log_names_the_model_of_each_job() {
        use crate::config::ModelsConfig;
        let named = |model: &str| ModelConfig {
            provider: Provider::Anthropic,
            model: model.into(),
            ..ModelConfig::default()
        };
        // One model for everything, named or not.
        let none = ModelsConfig::default();
        assert_eq!(jobs_line("anthropic:opus", &none), "model: anthropic:opus");
        let same = ModelsConfig {
            commander: Some(named("opus")),
            pointer: Some(named("opus")),
            ..ModelsConfig::default()
        };
        assert_eq!(jobs_line("anthropic:opus", &same), "model: anthropic:opus");
        // A task worked from a window's outline is done by the model for
        // commands; its log named the main model alone, which was never
        // called.
        let split = ModelsConfig { commander: Some(named("haiku")), ..ModelsConfig::default() };
        assert_eq!(
            jobs_line("anthropic:opus", &split),
            "models: screen anthropic:opus; commands and window outlines anthropic:haiku; positions \
             anthropic:opus"
        );
    }
}
