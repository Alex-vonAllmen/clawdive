//! Adapter for the Anthropic Messages API (`POST /v1/messages`).
//!
//! Two rules of that API shape this module:
//!
//! * Current Claude models return `thinking` blocks that are only valid in
//!   the conversation that produced them, so the history sent back must be
//!   append-only and the assistant's content blocks are echoed verbatim.
//!   When `keep_images` edits history anyway, all thinking blocks are left
//!   out, which the API accepts.
//! * A request may be declined by a safety classifier (`stop_reason:
//!   "refusal"`). With `fallbacks` on, the API retries on another model
//!   inside the same call and marks the switch with a `fallback` block.

use super::http::{join_url, key_from_env, JsonClient};
use super::pricing::{self, CallUsage, Cost, Tokens};
use super::{
    images_to_skip, toml_to_json, AssistantTurn, LlmError, Model, Part, Request, ToolCall, Turn,
    OMITTED_IMAGE,
};
use crate::config::ModelConfig;
use anyhow::Result;
use serde_json::{json, Map, Value};
use std::process::Command;
use std::time::Duration;

const API_VERSION: &str = "2026-10-21";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
const DEFAULT_MAX_TOKENS: u32 = 16_000;
/// Models that accept the server-side `fallbacks` parameter.
const FALLBACK_MODELS: &[&str] =
    &["claude-fable-5-2", "claude-fable-5-1", "claude-opus-5-5", "claude-opus-5", "claude-sonnet-5-5"];

/// A Claude model behind the Messages API.
pub struct AnthropicModel {
    config: ModelConfig,
    client: JsonClient,
}

enum Credential {
    ApiKey(String),
    Bearer(String),
}

impl AnthropicModel {
    /// Builds the adapter. Does not contact the server.
    pub fn new(config: ModelConfig) -> Result<AnthropicModel> {
        let client = JsonClient::new(Duration::from_secs(config.timeout_secs))?;
        Ok(AnthropicModel { config, client })
    }

    /// Replaces the HTTP client. For tests.
    pub fn with_client(mut self, client: JsonClient) -> AnthropicModel {
        self.client = client;
        self
    }

    /// Finds credentials: the configured key variable, then
    /// `ANTHROPIC_AUTH_TOKEN`, then a token from the `ant` CLI's sign-in.
    fn credential(&self) -> Result<Credential, LlmError> {
        if let Some(key) = key_from_env(&self.config.api_key_env) {
            return Ok(Credential::ApiKey(key));
        }
        if let Some(token) = key_from_env("ANTHROPIC_AUTH_TOKEN") {
            return Ok(Credential::Bearer(token));
        }
        if let Ok(output) = Command::new("ant").args(["auth", "print-credentials", "--access-token"]).output()
        {
            let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if output.status.success() && !token.is_empty() {
                return Ok(Credential::Bearer(token));
            }
        }
        let variable = if self.config.api_key_env.is_empty() {
            "ANTHROPIC_API_KEY"
        } else {
            self.config.api_key_env.as_str()
        };
        Err(LlmError::Auth(format!(
            "no Anthropic credentials found. Sign in with `ant auth login`, or set {variable}"
        )))
    }

    fn headers(&self) -> Result<Vec<(String, String)>, LlmError> {
        let mut headers = vec![("anthropic-version".to_string(), API_VERSION.to_string())];
        match self.credential()? {
            Credential::ApiKey(key) => headers.push(("x-api-key".into(), key)),
            Credential::Bearer(token) => headers.push(("authorization".into(), format!("Bearer {token}"))),
        }
        if uses_fallbacks(&self.config) {
            headers.push(("anthropic-beta".into(), FALLBACK_BETA.into()));
        }
        for (name, value) in &self.config.extra_headers {
            headers.push((name.clone(), value.clone()));
        }
        Ok(headers)
    }
}

impl Model for AnthropicModel {
    fn complete(&self, request: &Request<'_>) -> Result<AssistantTurn, LlmError> {
        let body = build_body(&self.config, request);
        let url = join_url(&self.config.base_url, "v1/messages");
        let reply = self.client.post(&url, &self.headers()?, &body)?;
        let mut turn = parse_reply(&reply)?;
        turn.usage = parse_usage(&reply, &self.config);
        Ok(turn)
    }

    fn describe(&self) -> String {
        format!("anthropic:{}", self.config.model)
    }
}

/// Whether requests go to Anthropic's own API, as opposed to a gateway that
/// speaks the same protocol but may reject newer request fields.
fn is_first_party(config: &ModelConfig) -> bool {
    let rest = config.base_url.strip_prefix("https://").unwrap_or(&config.base_url);
    let host = rest.split(['/', ':']).next().unwrap_or_default();
    host == "api.anthropic.com"
}

fn uses_fallbacks(config: &ModelConfig) -> bool {
    config.fallbacks && is_first_party(config) && FALLBACK_MODELS.contains(&config.model.as_str())
}

fn content_blocks(parts: &[Part], seen_images: &mut usize, skip: usize) -> Vec<Value> {
    parts
        .iter()
        .filter_map(|part| match part {
            // The API rejects empty text blocks.
            Part::Text(text) if text.is_empty() => None,
            Part::Text(text) => Some(json!({"type": "text", "text": text})),
            Part::Image(image) => {
                let ordinal = *seen_images;
                *seen_images += 1;
                Some(if ordinal < skip {
                    json!({"type": "text", "text": OMITTED_IMAGE})
                } else {
                    json!({
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": image.media_type,
                            "data": image.base64,
                        }
                    })
                })
            }
        })
        .collect()
}

fn is_thinking(block: &Value) -> bool {
    matches!(block.get("type").and_then(Value::as_str), Some("thinking" | "redacted_thinking"))
}

fn assistant_blocks(turn: &AssistantTurn, drop_thinking: bool) -> Vec<Value> {
    let mut blocks: Vec<Value> = match &turn.raw {
        Some(Value::Array(raw)) => {
            raw.iter().filter(|block| !(drop_thinking && is_thinking(block))).cloned().collect()
        }
        _ => {
            let mut blocks = Vec::new();
            if !turn.text.is_empty() {
                blocks.push(json!({"type": "text", "text": turn.text}));
            }
            for call in &turn.tool_calls {
                blocks.push(json!({
                    "type": "tool_use",
                    "id": call.id,
                    "name": call.name,
                    "input": call.arguments,
                }));
            }
            blocks
        }
    };
    if blocks.is_empty() {
        blocks.push(json!({"type": "text", "text": "(no reply)"}));
    }
    blocks
}

/// Builds the request body. Pure, so it can be tested without a server.
///
/// For a given conversation prefix the output is byte-for-byte stable across
/// calls, which the API's thinking-block check and prompt cache both rely on.
pub fn build_body(config: &ModelConfig, request: &Request<'_>) -> Value {
    let skip = images_to_skip(request.turns, config.keep_images);
    // Replacing old screenshots edits history, which invalidates thinking
    // blocks produced before the edit. Leaving all of them out stays valid.
    let drop_thinking = config.keep_images.is_some();
    let mut seen_images = 0;
    let mut messages = Vec::new();

    for turn in request.turns {
        match turn {
            Turn::User(parts) => {
                let mut blocks = content_blocks(parts, &mut seen_images, skip);
                if blocks.is_empty() {
                    blocks.push(json!({"type": "text", "text": "(continue)"}));
                }
                messages.push(json!({"role": "user", "content": blocks}));
            }
            Turn::Assistant(assistant) => messages.push(json!({
                "role": "assistant",
                "content": assistant_blocks(assistant, drop_thinking),
            })),
            Turn::ToolResults { results, follow_up } => {
                // All results go first in one user message, then the rest.
                let mut blocks: Vec<Value> = results
                    .iter()
                    .map(|result| {
                        let mut block = json!({
                            "type": "tool_result",
                            "tool_use_id": result.call_id,
                            "content": result.text,
                        });
                        if result.is_error {
                            block["is_error"] = json!(true);
                        }
                        block
                    })
                    .collect();
                blocks.extend(content_blocks(follow_up, &mut seen_images, skip));
                messages.push(json!({"role": "user", "content": blocks}));
            }
        }
    }

    let mut body = Map::new();
    body.insert("model".into(), json!(config.model));
    body.insert("max_tokens".into(), json!(config.max_output_tokens.unwrap_or(DEFAULT_MAX_TOKENS)));
    body.insert("system".into(), json!(request.system));
    body.insert("messages".into(), Value::Array(messages));
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "input_schema": tool.parameters,
                })
            })
            .collect();
        body.insert("tools".into(), Value::Array(tools));
    }
    if let Some(effort) = &config.effort {
        body.insert("output_config".into(), json!({"effort": effort}));
    }
    if is_first_party(config) {
        // Each step resends every earlier screenshot; caching the prefix
        // makes that cheap.
        body.insert("cache_control".into(), json!({"type": "ephemeral"}));
    }
    if uses_fallbacks(config) {
        body.insert("fallbacks".into(), json!("default"));
    }
    for (key, value) in &config.extra_body {
        body.insert(key.clone(), toml_to_json(value));
    }
    Value::Object(body)
}

/// Parses a Messages API reply.
pub fn parse_reply(reply: &Value) -> Result<AssistantTurn, LlmError> {
    if reply.get("type").and_then(Value::as_str) == Some("error") {
        let message = reply.pointer("/error/message").and_then(Value::as_str).unwrap_or("unknown error");
        return Err(LlmError::Protocol(format!("server reported an error: {message}")));
    }
    let content = reply
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(|| LlmError::Protocol("reply has no content array".into()))?;
    let stop_reason = reply.get("stop_reason").and_then(Value::as_str).unwrap_or_default();

    if stop_reason == "refusal" {
        let details = reply.get("stop_details").filter(|d| !d.is_null());
        let category = details.and_then(|d| d.get("category")).and_then(Value::as_str);
        let explanation = details.and_then(|d| d.get("explanation")).and_then(Value::as_str);
        let message = match (category, explanation) {
            (Some(category), Some(explanation)) => format!("{category}: {explanation}"),
            (Some(category), None) => format!("category {category}"),
            (None, Some(explanation)) => explanation.to_string(),
            (None, None) => "no reason given".to_string(),
        };
        return Err(LlmError::Refused(message));
    }

    // Blocks before the last `fallback` block came from a model that
    // declined mid-reply. Their tool calls must not run, and their thinking
    // and tool calls must not be sent back; text and the marker stay.
    let boundary =
        content.iter().rposition(|block| block.get("type").and_then(Value::as_str) == Some("fallback"));

    let mut text = String::new();
    let mut tool_calls = Vec::new();
    let mut raw = Vec::new();
    for (index, block) in content.iter().enumerate() {
        let kind = block.get("type").and_then(Value::as_str).unwrap_or_default();
        let before_boundary = boundary.is_some_and(|b| index < b);
        match kind {
            "text" => {
                let block_text = block.get("text").and_then(Value::as_str).unwrap_or_default();
                if block_text.is_empty() {
                    continue;
                }
                if !before_boundary {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(block_text);
                }
                raw.push(block.clone());
            }
            "tool_use" if !before_boundary => {
                tool_calls.push(ToolCall {
                    id: block.get("id").and_then(Value::as_str).unwrap_or_default().to_string(),
                    name: block.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
                    arguments: block.get("input").cloned().unwrap_or(Value::Null),
                });
                raw.push(block.clone());
            }
            "fallback" => raw.push(block.clone()),
            _ if before_boundary => {}
            _ => raw.push(block.clone()),
        }
    }

    if stop_reason == "max_tokens" && !tool_calls.is_empty() {
        return Err(LlmError::Protocol(
            "the reply hit max_tokens in the middle of a tool call; raise model.max_output_tokens".into(),
        ));
    }

    Ok(AssistantTurn { text, tool_calls, raw: Some(Value::Array(raw)), usage: None })
}

/// Reads the `usage` object of a Messages API reply and prices it.
///
/// `input_tokens` excludes cached tokens here; cache reads and writes are
/// reported, and billed, separately. The reply's own `model` field is used
/// for the price, so a call served by a fallback model is priced as that
/// model. Built-in list prices apply only to Anthropic's own API.
pub fn parse_usage(reply: &Value, config: &ModelConfig) -> Option<CallUsage> {
    let usage = reply.get("usage").filter(|usage| usage.is_object())?;
    let count = |key: &str| usage.get(key).and_then(Value::as_u64);
    let tokens = Tokens {
        input: count("input_tokens")?,
        cache_read: count("cache_read_input_tokens").unwrap_or(0),
        cache_write: count("cache_creation_input_tokens").unwrap_or(0),
        output: count("output_tokens").unwrap_or(0),
    };
    let cost = if let Some(pricing) = config.pricing {
        Cost::Configured(pricing.cost(&tokens))
    } else if is_first_party(config) {
        let served_by = reply.get("model").and_then(Value::as_str).unwrap_or(&config.model);
        pricing::anthropic_list_price(served_by, tokens.prompt())
            .or_else(|| pricing::anthropic_list_price(&config.model, tokens.prompt()))
            .map_or(Cost::Unknown, |pricing| Cost::ListPrice(pricing.cost(&tokens)))
    } else {
        Cost::Unknown
    };
    Some(CallUsage { tokens, cost })
}

#[cfg(test)]
mod tests {
    use super::super::test_support::sample_turns;
    use super::super::ToolSpec;
    use super::*;
    use crate::config::Preset;

    fn config() -> ModelConfig {
        Preset::Anthropic.model_config()
    }

    fn tools() -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "computer".into(),
            description: "d".into(),
            parameters: json!({"type": "object"}),
        }]
    }

    #[test]
    fn body_shape() {
        let turns = sample_turns();
        let tools = tools();
        let body = build_body(&config(), &Request { system: "sys", turns: &turns, tools: &tools });

        assert_eq!(body["model"], "claude-opus-5-5");
        assert_eq!(body["max_tokens"], 16_000);
        assert_eq!(body["system"], "sys");
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(body["cache_control"]["type"], "ephemeral");
        assert_eq!(body["fallbacks"], "default");
        // Sampling parameters and forced tool choice are rejected by current models.
        assert!(body.get("temperature").is_none());
        assert!(body.get("tool_choice").is_none());
        assert!(body.get("thinking").is_none());

        let messages = body["messages"].as_array().unwrap();
        let roles: Vec<&str> = messages.iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["user", "assistant", "user", "assistant", "user"]);

        assert_eq!(messages[0]["content"][1]["source"]["data"], "AAA");
        assert_eq!(messages[0]["content"][1]["source"]["media_type"], "image/jpeg");
        assert_eq!(messages[1]["content"][0]["text"], "clicking");
        assert_eq!(messages[1]["content"][1]["type"], "tool_use");
        assert_eq!(messages[1]["content"][1]["input"]["action"], "click");
        // tool_result first, then the follow-up content, in one user message.
        assert_eq!(messages[2]["content"][0]["type"], "tool_result");
        assert_eq!(messages[2]["content"][0]["tool_use_id"], "c1");
        assert!(messages[2]["content"][0].get("is_error").is_none());
        assert_eq!(messages[2]["content"][2]["type"], "image");
        assert_eq!(messages[4]["content"][0]["is_error"], true);
        // No empty text block for the assistant turn without text.
        assert_eq!(messages[3]["content"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn serialisation_is_stable_and_append_only() {
        let turns = sample_turns();
        let tools = tools();
        let shorter = build_body(&config(), &Request { system: "sys", turns: &turns[..3], tools: &tools });
        let longer = build_body(&config(), &Request { system: "sys", turns: &turns, tools: &tools });
        let short_messages = shorter["messages"].as_array().unwrap();
        let long_messages = longer["messages"].as_array().unwrap();
        for (index, message) in short_messages.iter().enumerate() {
            assert_eq!(message.to_string(), long_messages[index].to_string(), "message {index} changed");
        }
        assert_eq!(
            longer.to_string(),
            build_body(&config(), &Request { system: "sys", turns: &turns, tools: &tools }).to_string()
        );
    }

    #[test]
    fn gateways_get_no_first_party_only_fields() {
        let mut config = config();
        config.base_url = "https://gateway.example.com/anthropic".into();
        let body = build_body(&config, &Request { system: "s", turns: &[], tools: &[] });
        assert!(body.get("cache_control").is_none());
        assert!(body.get("fallbacks").is_none());
        assert!(!uses_fallbacks(&config));
    }

    #[test]
    fn fallbacks_only_for_models_that_accept_them() {
        let mut config = config();
        assert!(uses_fallbacks(&config));
        config.model = "claude-haiku-5-5".into();
        assert!(!uses_fallbacks(&config));
        config.model = "claude-opus-5-5".into();
        config.fallbacks = false;
        assert!(!uses_fallbacks(&config));
        let body = build_body(&config, &Request { system: "s", turns: &[], tools: &[] });
        assert!(body.get("fallbacks").is_none());
    }

    #[test]
    fn effort_goes_in_output_config() {
        let mut config = config();
        config.effort = Some("low".into());
        let body = build_body(&config, &Request { system: "s", turns: &[], tools: &[] });
        assert_eq!(body["output_config"]["effort"], "low");
    }

    #[test]
    fn raw_blocks_are_echoed_verbatim_including_thinking() {
        let reply = json!({
            "stop_reason": "tool_use",
            "content": [
                {"type": "thinking", "thinking": "", "signature": "sig"},
                {"type": "text", "text": "I'll click."},
                {"type": "text", "text": ""},
                {"type": "tool_use", "id": "toolu_1", "name": "computer", "input": {"action": "click", "x": 5, "y": 6}}
            ]
        });
        let turn = parse_reply(&reply).unwrap();
        assert_eq!(turn.text, "I'll click.");
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].id, "toolu_1");

        let turns = vec![Turn::Assistant(turn)];
        let body = build_body(&config(), &Request { system: "s", turns: &turns, tools: &[] });
        let blocks = body["messages"][0]["content"].as_array().unwrap();
        let kinds: Vec<&str> = blocks.iter().map(|b| b["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["thinking", "text", "tool_use"]);
        assert_eq!(blocks[0]["signature"], "sig");
    }

    #[test]
    fn keep_images_drops_thinking_and_old_images() {
        let thinking_turn = AssistantTurn {
            text: "t".into(),
            tool_calls: vec![],
            raw: Some(json!([
                {"type": "thinking", "thinking": "", "signature": "sig"},
                {"type": "text", "text": "t"}
            ])),
            usage: None,
        };
        let mut turns = sample_turns();
        turns.push(Turn::Assistant(thinking_turn));
        let mut config = config();
        config.keep_images = Some(1);
        let body = build_body(&config, &Request { system: "s", turns: &turns, tools: &[] });
        let text = body.to_string();
        assert!(!text.contains("\"thinking\""));
        assert!(!text.contains("AAA") && !text.contains("BBB") && text.contains("CCC"));
    }

    #[test]
    fn refusal_is_an_error() {
        let reply = json!({
            "stop_reason": "refusal",
            "stop_details": {"type": "refusal", "category": "cyber", "explanation": "declined"},
            "content": []
        });
        match parse_reply(&reply) {
            Err(LlmError::Refused(message)) => assert_eq!(message, "cyber: declined"),
            other => panic!("unexpected: {other:?}"),
        }
        let bare = json!({"stop_reason": "refusal", "stop_details": null, "content": []});
        assert!(matches!(parse_reply(&bare), Err(LlmError::Refused(_))));
    }

    #[test]
    fn blocks_before_a_fallback_marker_are_not_run_or_echoed() {
        let reply = json!({
            "stop_reason": "tool_use",
            "content": [
                {"type": "thinking", "thinking": "", "signature": "old"},
                {"type": "text", "text": "partial"},
                {"type": "tool_use", "id": "declined", "name": "computer", "input": {"action": "type", "text": "x"}},
                {"type": "fallback", "from": {"model": "a"}, "to": {"model": "b"}},
                {"type": "thinking", "thinking": "", "signature": "new"},
                {"type": "text", "text": "continuing"},
                {"type": "tool_use", "id": "served", "name": "computer", "input": {"action": "wait"}}
            ]
        });
        let turn = parse_reply(&reply).unwrap();
        assert_eq!(turn.text, "continuing");
        assert_eq!(turn.tool_calls.len(), 1);
        assert_eq!(turn.tool_calls[0].id, "served");
        let raw = turn.raw.unwrap();
        let kinds: Vec<&str> = raw.as_array().unwrap().iter().map(|b| b["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["text", "fallback", "thinking", "text", "tool_use"]);
        assert_eq!(raw[2]["signature"], "new");
    }

    #[test]
    fn truncated_tool_call_is_an_error() {
        let reply = json!({
            "stop_reason": "max_tokens",
            "content": [{"type": "tool_use", "id": "t", "name": "computer", "input": {}}]
        });
        assert!(matches!(parse_reply(&reply), Err(LlmError::Protocol(_))));
    }

    #[test]
    fn error_envelope_and_missing_content() {
        let error = json!({"type": "error", "error": {"type": "overloaded_error", "message": "busy"}});
        assert!(matches!(parse_reply(&error), Err(LlmError::Protocol(m)) if m.contains("busy")));
        assert!(matches!(parse_reply(&json!({})), Err(LlmError::Protocol(_))));
    }

    fn usage_reply(model: &str) -> Value {
        json!({"model": model, "usage": {
            "input_tokens": 1000, "cache_read_input_tokens": 10000,
            "cache_creation_input_tokens": 2000, "output_tokens": 500
        }})
    }

    #[test]
    fn usage_is_priced_at_list_prices_on_the_anthropic_api() {
        let usage = parse_usage(&usage_reply("claude-opus-5-5"), &config()).unwrap();
        assert_eq!(usage.tokens, Tokens { input: 1000, cache_read: 10000, cache_write: 2000, output: 500 });
        // 1000 * $4 + 10000 * $0.20 + 2000 * $5 + 500 * $20, per million.
        match usage.cost {
            Cost::ListPrice(cost) => assert!((cost - 0.026).abs() < 1e-12, "{cost}"),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn a_call_served_by_a_fallback_model_is_priced_as_that_model() {
        let usage = parse_usage(&usage_reply("claude-opus-5"), &config()).unwrap();
        // 1000 * $5 + 10000 * $0.50 + 2000 * $6.25 + 500 * $25, per million.
        match usage.cost {
            Cost::ListPrice(cost) => assert!((cost - 0.035).abs() < 1e-12, "{cost}"),
            other => panic!("unexpected: {other:?}"),
        }
        // An unrecognised model name falls back to the configured model.
        let usage = parse_usage(&usage_reply("something-new"), &config()).unwrap();
        assert!(matches!(usage.cost, Cost::ListPrice(cost) if (cost - 0.026).abs() < 1e-12));
    }

    #[test]
    fn configured_prices_and_gateways() {
        let mut configured = config();
        configured.pricing =
            Some(pricing::Pricing { input: 1.0, output: 1.0, cache_read: None, cache_write: None });
        let usage = parse_usage(&usage_reply("claude-opus-5-5"), &configured).unwrap();
        assert!(matches!(usage.cost, Cost::Configured(cost) if (cost - 0.0135).abs() < 1e-12));

        // List prices are Anthropic's own; a gateway may charge differently.
        let mut gateway = config();
        gateway.base_url = "https://gateway.example.com".into();
        assert_eq!(parse_usage(&usage_reply("claude-opus-5-5"), &gateway).unwrap().cost, Cost::Unknown);

        let mut unknown_model = config();
        unknown_model.model = "claude-next".into();
        assert_eq!(parse_usage(&usage_reply("claude-next"), &unknown_model).unwrap().cost, Cost::Unknown);
        assert_eq!(parse_usage(&json!({"content": []}), &config()), None);
    }

    #[test]
    fn first_party_detection() {
        let mut config = config();
        assert!(is_first_party(&config));
        config.base_url = "https://api.anthropic.com/".into();
        assert!(is_first_party(&config));
        config.base_url = "https://api.anthropic.com.evil.example".into();
        assert!(!is_first_party(&config));
        config.base_url = "http://localhost:8080".into();
        assert!(!is_first_party(&config));
    }
}
