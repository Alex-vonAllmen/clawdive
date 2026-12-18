//! Adapter for OpenAI-compatible `/chat/completions` servers.
//!
//! This covers OpenAI, OpenRouter, Ollama, LM Studio, llama.cpp, vLLM and
//! anything else that speaks the same protocol.

use super::http::{host, join_url, key_from_env, origin, JsonClient};
use super::pricing::{CallUsage, Cost, Pricing, Tokens};
use super::{
    images_to_skip, toml_to_json, AssistantTurn, LlmError, Model, Part, Request, ToolCall, Turn,
    OMITTED_IMAGE,
};
use crate::config::ModelConfig;
use anyhow::Result;
use serde_json::{json, Map, Value};
use std::cell::{Cell, RefCell};
use std::time::Duration;

/// The smallest context window that reliably holds the instructions, the
/// tool definition and a couple of screenshots.
const MIN_CONTEXT_TOKENS: u64 = 16_000;

/// An OpenAI-compatible model.
pub struct OpenAiModel {
    config: ModelConfig,
    client: JsonClient,
    notices: RefCell<Vec<String>>,
    context_checked: Cell<bool>,
}

impl OpenAiModel {
    /// Builds the adapter. Does not contact the server.
    pub fn new(config: ModelConfig) -> Result<OpenAiModel> {
        let client = JsonClient::new(Duration::from_secs(config.timeout_secs))?;
        Ok(OpenAiModel {
            config,
            client,
            notices: RefCell::new(Vec::new()),
            context_checked: Cell::new(false),
        })
    }

    /// After the first reply, asks a keyless local server whether it is
    /// Ollama and, if so, how large a context it gave the model.
    ///
    /// Ollama defaults to a 4,000-token context on most machines and drops
    /// whatever does not fit without an error, which leaves the model acting
    /// on a prompt with no screenshot in it.
    fn check_context(&self) {
        if self.context_checked.replace(true) || !self.config.api_key_env.is_empty() {
            return;
        }
        let Some(origin) = origin(&self.config.base_url) else { return };
        let Some(running) = self.client.get_quick(&format!("{origin}/api/ps")) else { return };
        if let Some(notice) = ollama_context_notice(&running, &self.config.model) {
            self.notices.borrow_mut().push(notice);
        }
    }

    /// Replaces the HTTP client. For tests.
    pub fn with_client(mut self, client: JsonClient) -> OpenAiModel {
        self.client = client;
        self
    }

    fn headers(&self) -> Result<Vec<(String, String)>, LlmError> {
        let mut headers = Vec::new();
        if !self.config.api_key_env.is_empty() {
            let key = key_from_env(&self.config.api_key_env).ok_or_else(|| {
                LlmError::Auth(format!(
                    "the environment variable {} is not set; it should hold the API key for {}",
                    self.config.api_key_env, self.config.base_url
                ))
            })?;
            headers.push(("authorization".to_string(), format!("Bearer {key}")));
        }
        for (name, value) in &self.config.extra_headers {
            headers.push((name.clone(), value.clone()));
        }
        Ok(headers)
    }
}

impl Model for OpenAiModel {
    fn complete(&self, request: &Request<'_>) -> Result<AssistantTurn, LlmError> {
        let body = build_body(&self.config, request);
        let url = join_url(&self.config.base_url, "chat/completions");
        let reply = self.client.post(&url, &self.headers()?, &body)?;
        let mut turn = parse_reply(&reply)?;
        turn.usage = parse_usage(&reply, self.config.pricing);
        self.check_context();
        Ok(turn)
    }

    fn describe(&self) -> String {
        format!("openai-compatible:{} at {}", self.config.model, self.config.base_url)
    }

    fn notices(&self) -> Vec<String> {
        std::mem::take(&mut *self.notices.borrow_mut())
    }
}

fn content_parts(parts: &[Part], seen_images: &mut usize, skip: usize) -> Value {
    // Text-only content goes as a plain string, which every server accepts.
    if parts.iter().all(|part| matches!(part, Part::Text(_))) {
        let text: Vec<&str> = parts
            .iter()
            .filter_map(|part| match part {
                Part::Text(text) => Some(text.as_str()),
                Part::Image(_) => None,
            })
            .collect();
        return Value::String(text.join("\n\n"));
    }
    let blocks: Vec<Value> = parts
        .iter()
        .map(|part| match part {
            Part::Text(text) => json!({"type": "text", "text": text}),
            Part::Image(image) => {
                let ordinal = *seen_images;
                *seen_images += 1;
                if ordinal < skip {
                    json!({"type": "text", "text": OMITTED_IMAGE})
                } else {
                    json!({
                        "type": "image_url",
                        "image_url": {
                            "url": format!("data:{};base64,{}", image.media_type, image.base64)
                        }
                    })
                }
            }
        })
        .collect();
    Value::Array(blocks)
}

/// Reads Ollama's list of running models (`GET /api/ps`) and returns a
/// warning if `model` is loaded with too small a context.
pub fn ollama_context_notice(running: &Value, model: &str) -> Option<String> {
    let with_tag = format!("{model}:latest");
    let entry = running.get("models")?.as_array()?.iter().find(|entry| {
        ["name", "model"].iter().any(|key| {
            entry.get(*key).and_then(Value::as_str).is_some_and(|name| name == model || name == with_tag)
        })
    })?;
    let context = entry.get("context_length")?.as_u64()?;
    (context > 0 && context < MIN_CONTEXT_TOKENS).then(|| {
        format!(
            "warning: Ollama is running {model} with a context of {context} tokens. The instructions \
             and a screenshot need more, and Ollama drops what does not fit without an error, so the \
             model may be acting without seeing the screen. Set the context to 32000 or more: in the \
             Ollama app under Settings, or by starting the server with \
             `OLLAMA_CONTEXT_LENGTH=32000 ollama serve`."
        )
    })
}

/// Whether requests go to OpenRouter.
fn is_openrouter(config: &ModelConfig) -> bool {
    host(&config.base_url) == Some("openrouter.ai")
}

/// Whether a Claude model is being used through an OpenAI-compatible router.
fn is_routed_claude(config: &ModelConfig) -> bool {
    config.model.starts_with("anthropic/")
}

fn assistant_message(turn: &AssistantTurn, echo_reasoning: bool) -> Value {
    let mut message = Map::new();
    message.insert("role".into(), json!("assistant"));
    // Reasoning blocks returned by the server go back unchanged. Routers
    // need them to continue a model's reasoning across tool calls, and some
    // models reject a tool call whose reasoning is missing.
    if echo_reasoning {
        if let Some(details) = turn.raw.as_ref().and_then(|raw| raw.get("reasoning_details")) {
            if details.as_array().is_some_and(|blocks| !blocks.is_empty()) {
                message.insert("reasoning_details".into(), details.clone());
            }
        }
    }
    if turn.tool_calls.is_empty() {
        // Some servers reject an empty assistant message.
        let text = if turn.text.is_empty() { "(no reply)" } else { turn.text.as_str() };
        message.insert("content".into(), json!(text));
        return Value::Object(message);
    }
    message.insert("content".into(), if turn.text.is_empty() { Value::Null } else { json!(turn.text) });
    let calls = match turn.raw.as_ref().and_then(|raw| raw.get("tool_calls")) {
        // Echo the server's own tool_calls: some carry extra fields (thought
        // signatures and the like) that must come back unchanged.
        Some(raw @ Value::Array(_)) => raw.clone(),
        _ => Value::Array(
            turn.tool_calls
                .iter()
                .map(|call| {
                    json!({
                        "id": call.id,
                        "type": "function",
                        "function": {
                            "name": call.name,
                            "arguments": call.arguments.to_string(),
                        }
                    })
                })
                .collect(),
        ),
    };
    message.insert("tool_calls".into(), calls);
    Value::Object(message)
}

/// Builds the request body. Pure, so it can be tested without a server.
pub fn build_body(config: &ModelConfig, request: &Request<'_>) -> Value {
    let skip = images_to_skip(request.turns, config.keep_images);
    let mut seen_images = 0;
    // Replacing old screenshots edits history, and Claude's reasoning blocks
    // are only valid for the history they were produced under.
    let echo_reasoning = !(config.keep_images.is_some() && is_routed_claude(config));
    let mut messages = vec![json!({"role": "system", "content": request.system})];

    for turn in request.turns {
        match turn {
            Turn::User(parts) => messages.push(json!({
                "role": "user",
                "content": content_parts(parts, &mut seen_images, skip),
            })),
            Turn::Assistant(assistant) => messages.push(assistant_message(assistant, echo_reasoning)),
            Turn::ToolResults { results, follow_up } => {
                for result in results {
                    let text =
                        if result.is_error { format!("Error: {}", result.text) } else { result.text.clone() };
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": result.call_id,
                        "content": text,
                    }));
                }
                // Tool messages cannot carry images on most servers, so the
                // screenshot follows as a user message.
                if !follow_up.is_empty() {
                    messages.push(json!({
                        "role": "user",
                        "content": content_parts(follow_up, &mut seen_images, skip),
                    }));
                }
            }
        }
    }

    let mut body = Map::new();
    body.insert("model".into(), json!(config.model));
    body.insert("messages".into(), Value::Array(messages));
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.parameters,
                    }
                })
            })
            .collect();
        body.insert("tools".into(), Value::Array(tools));
        // No `tool_choice`: "auto" is every server's default, and some
        // (Ollama) do not accept the field.
    }
    if let Some(max) = config.max_output_tokens {
        body.insert(config.max_tokens_param.clone(), json!(max));
    }
    if let Some(temperature) = config.temperature {
        body.insert("temperature".into(), json!(temperature));
    }
    if let Some(effort) = &config.effort {
        body.insert("reasoning_effort".into(), json!(effort));
    }
    if is_openrouter(config) && is_routed_claude(config) {
        // Claude only caches a prompt when asked to. Without this, every
        // step pays full price for all earlier screenshots.
        body.insert("cache_control".into(), json!({"type": "ephemeral"}));
    }
    for (key, value) in &config.extra_body {
        body.insert(key.clone(), toml_to_json(value));
    }
    Value::Object(body)
}

/// Parses a chat completions reply.
pub fn parse_reply(reply: &Value) -> Result<AssistantTurn, LlmError> {
    if let Some(error) = reply.get("error").filter(|e| !e.is_null()) {
        return Err(LlmError::Protocol(format!("server reported an error: {error}")));
    }
    let message = reply
        .pointer("/choices/0/message")
        .ok_or_else(|| LlmError::Protocol("reply has no choices[0].message".into()))?;

    if let Some(refusal) = message.get("refusal").and_then(Value::as_str) {
        if !refusal.trim().is_empty() {
            return Err(LlmError::Refused(refusal.to_string()));
        }
    }

    let text = match message.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    };

    let mut tool_calls = Vec::new();
    let raw_calls = message.get("tool_calls").filter(|calls| calls.as_array().is_some_and(|a| !a.is_empty()));
    if let Some(Value::Array(calls)) = raw_calls {
        for (index, call) in calls.iter().enumerate() {
            let function = call.get("function").unwrap_or(&Value::Null);
            let name = function.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
            let arguments = match function.get("arguments") {
                // The protocol says a JSON string; some servers send an object.
                Some(Value::String(text)) => serde_json::from_str::<Value>(text)
                    .ok()
                    .or_else(|| clawdive_core::extract::json_object(text))
                    .unwrap_or_else(|| Value::String(text.clone())),
                Some(other) => other.clone(),
                None => Value::Null,
            };
            let id = call
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{index}"));
            tool_calls.push(ToolCall { id, name, arguments });
        }
    }

    // Keep what must be echoed back verbatim on the next request.
    let mut raw = Map::new();
    if let Some(calls) = raw_calls {
        raw.insert("tool_calls".into(), calls.clone());
    }
    if let Some(details) =
        message.get("reasoning_details").filter(|d| d.as_array().is_some_and(|a| !a.is_empty()))
    {
        raw.insert("reasoning_details".into(), details.clone());
    }
    let raw = (!raw.is_empty()).then_some(Value::Object(raw));

    Ok(AssistantTurn { text, tool_calls, raw, usage: None })
}

fn count(value: Option<&Value>) -> Option<u64> {
    value.and_then(Value::as_u64)
}

/// Reads the `usage` object of a chat completions reply.
///
/// `prompt_tokens` includes tokens served from the server's cache, which
/// `prompt_tokens_details.cached_tokens` breaks out. A `cost` field, which
/// OpenRouter adds, is the amount actually charged and wins over any
/// configured price.
pub fn parse_usage(reply: &Value, pricing: Option<Pricing>) -> Option<CallUsage> {
    let usage = reply.get("usage").filter(|usage| usage.is_object())?;
    let prompt = count(usage.get("prompt_tokens")).or_else(|| count(usage.get("input_tokens")))?;
    let output =
        count(usage.get("completion_tokens")).or_else(|| count(usage.get("output_tokens"))).unwrap_or(0);
    let cached = count(usage.pointer("/prompt_tokens_details/cached_tokens")).unwrap_or(0).min(prompt);
    let tokens = Tokens { input: prompt - cached, cache_read: cached, cache_write: 0, output };
    let cost = match usage.get("cost").and_then(Value::as_f64).filter(|cost| cost.is_finite() && *cost >= 0.0)
    {
        Some(cost) => Cost::Reported(cost),
        None => match pricing {
            Some(pricing) => Cost::Configured(pricing.cost(&tokens)),
            None => Cost::Unknown,
        },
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
        ModelConfig { model: "m".into(), ..Preset::Ollama.model_config() }
    }

    fn tools() -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "computer".into(),
            description: "d".into(),
            parameters: json!({"type": "object"}),
        }]
    }

    #[test]
    fn body_shape_with_tools() {
        let turns = sample_turns();
        let tools = tools();
        let mut config = config();
        config.keep_images = None;
        let body = build_body(&config, &Request { system: "sys", turns: &turns, tools: &tools });

        assert_eq!(body["model"], "m");
        assert!(body.get("tool_choice").is_none());
        assert!(body.get("cache_control").is_none());
        assert_eq!(body["tools"][0]["function"]["name"], "computer");
        let messages = body["messages"].as_array().unwrap();
        let roles: Vec<&str> = messages.iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["system", "user", "assistant", "tool", "user", "assistant", "tool", "user"]);

        assert_eq!(messages[1]["content"][1]["image_url"]["url"], "data:image/jpeg;base64,AAA");
        assert_eq!(messages[2]["content"], "clicking");
        let call = &messages[2]["tool_calls"][0];
        assert_eq!(call["id"], "c1");
        assert_eq!(call["type"], "function");
        // Arguments go back as a JSON string.
        let arguments: Value = serde_json::from_str(call["function"]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(arguments["action"], "click");
        assert_eq!(messages[3]["tool_call_id"], "c1");
        assert_eq!(messages[3]["content"], "ok");
        assert!(messages[5]["content"].is_null());
        assert_eq!(messages[6]["content"], "Error: declined");
        assert!(body.get("max_tokens").is_none());
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn old_images_are_replaced_when_keep_images_is_set() {
        let turns = sample_turns();
        let mut config = config();
        config.keep_images = Some(1);
        let body = build_body(&config, &Request { system: "sys", turns: &turns, tools: &[] });
        let text = body.to_string();
        assert!(!text.contains("AAA") && !text.contains("BBB"));
        assert!(text.contains("CCC"));
        assert_eq!(text.matches(OMITTED_IMAGE).count(), 2);
        assert!(body.get("tools").is_none());
        assert!(body.get("tool_choice").is_none());
    }

    #[test]
    fn options_and_extra_body() {
        let mut config = config();
        config.max_output_tokens = Some(900);
        config.max_tokens_param = "max_completion_tokens".into();
        config.temperature = Some(0.0);
        config.effort = Some("low".into());
        config.extra_body.insert("seed".into(), toml::Value::Integer(7));
        let body = build_body(&config, &Request { system: "s", turns: &[], tools: &[] });
        assert_eq!(body["max_completion_tokens"], 900);
        assert_eq!(body["temperature"], 0.0);
        assert_eq!(body["reasoning_effort"], "low");
        assert_eq!(body["seed"], 7);
    }

    #[test]
    fn raw_tool_calls_are_echoed_verbatim() {
        let raw = json!([{
            "id": "c9", "type": "function",
            "function": {"name": "computer", "arguments": "{\"action\":\"wait\"}"},
            "extra_content": {"signature": "xyz"}
        }]);
        let reply =
            json!({"choices": [{"message": {"role": "assistant", "content": null, "tool_calls": raw}}]});
        let turn = parse_reply(&reply).unwrap();
        assert_eq!(turn.tool_calls[0].arguments, json!({"action": "wait"}));
        let turns = vec![Turn::Assistant(turn)];
        let body = build_body(&config(), &Request { system: "s", turns: &turns, tools: &[] });
        assert_eq!(body["messages"][1]["tool_calls"], raw);
    }

    #[test]
    fn reasoning_details_are_echoed_back_unchanged() {
        let details = json!([{"type": "reasoning.encrypted", "data": "abc", "id": "r1"}]);
        let reply = json!({"choices": [{"message": {
            "role": "assistant", "content": null, "reasoning_details": details,
            "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "computer", "arguments": "{}"}}]
        }}]});
        let turns = vec![Turn::Assistant(parse_reply(&reply).unwrap())];
        let body = build_body(&config(), &Request { system: "s", turns: &turns, tools: &[] });
        assert_eq!(body["messages"][1]["reasoning_details"], details);
        assert_eq!(body["messages"][1]["tool_calls"][0]["id"], "c1");

        // A text-only reply keeps its reasoning too.
        let reply = json!({"choices": [{"message": {"content": "hi", "reasoning_details": details}}]});
        let turns = vec![Turn::Assistant(parse_reply(&reply).unwrap())];
        let body = build_body(&config(), &Request { system: "s", turns: &turns, tools: &[] });
        assert_eq!(body["messages"][1]["reasoning_details"], details);
        assert_eq!(body["messages"][1]["content"], "hi");

        // Claude's reasoning is bound to an unedited history, so it is left
        // out when old screenshots are being replaced.
        let mut routed = Preset::Openrouter.model_config();
        routed.model = "anthropic/claude-opus-5.5".into();
        routed.keep_images = Some(1);
        let body = build_body(&routed, &Request { system: "s", turns: &turns, tools: &[] });
        assert!(body["messages"][1].get("reasoning_details").is_none());
    }

    #[test]
    fn claude_through_openrouter_gets_prompt_caching() {
        let mut routed = Preset::Openrouter.model_config();
        routed.model = "anthropic/claude-sonnet-5.5".into();
        let body = build_body(&routed, &Request { system: "s", turns: &[], tools: &[] });
        assert_eq!(body["cache_control"]["type"], "ephemeral");

        routed.model = "openai/gpt-6-luna".into();
        let body = build_body(&routed, &Request { system: "s", turns: &[], tools: &[] });
        assert!(body.get("cache_control").is_none());

        // Only on OpenRouter itself: other servers may reject the field.
        let mut elsewhere = config();
        elsewhere.model = "anthropic/claude-sonnet-5.5".into();
        let body = build_body(&elsewhere, &Request { system: "s", turns: &[], tools: &[] });
        assert!(body.get("cache_control").is_none());
    }

    #[test]
    fn ollama_small_context_is_flagged() {
        let running = json!({"models": [
            {"name": "other:latest", "model": "other:latest", "context_length": 4096},
            {"name": "qwen3-vl:8b", "model": "qwen3-vl:8b", "context_length": 4096}
        ]});
        let notice = ollama_context_notice(&running, "qwen3-vl:8b").unwrap();
        assert!(notice.contains("context of 4096 tokens"));
        assert!(notice.contains("OLLAMA_CONTEXT_LENGTH=32000"));

        // An untagged model name matches the ":latest" entry.
        assert!(ollama_context_notice(&running, "other").is_some());
        // Large enough, not loaded, or not Ollama at all: nothing to say.
        let roomy = json!({"models": [{"name": "m:latest", "context_length": 32768}]});
        assert_eq!(ollama_context_notice(&roomy, "m"), None);
        assert_eq!(ollama_context_notice(&running, "absent"), None);
        assert_eq!(ollama_context_notice(&json!({"error": "not found"}), "m"), None);
        assert_eq!(ollama_context_notice(&json!({"models": [{"name": "m:latest"}]}), "m"), None);
    }

    #[test]
    fn parses_text_reply() {
        let reply = json!({"choices": [{"message": {"role": "assistant", "content": "hello"}}]});
        let turn = parse_reply(&reply).unwrap();
        assert_eq!(turn.text, "hello");
        assert!(turn.tool_calls.is_empty());
        assert!(turn.raw.is_none());
    }

    #[test]
    fn parses_array_content_and_object_arguments() {
        let reply = json!({"choices": [{"message": {
            "content": [{"type": "text", "text": "a"}, {"type": "text", "text": "b"}],
            "tool_calls": [{"function": {"name": "computer", "arguments": {"action": "done"}}}]
        }}]});
        let turn = parse_reply(&reply).unwrap();
        assert_eq!(turn.text, "ab");
        assert_eq!(turn.tool_calls[0].id, "call_0");
        assert_eq!(turn.tool_calls[0].arguments, json!({"action": "done"}));
    }

    #[test]
    fn malformed_arguments_survive_as_a_string() {
        let reply = json!({"choices": [{"message": {
            "tool_calls": [{"id": "x", "function": {"name": "computer", "arguments": "not json"}}]
        }}]});
        let turn = parse_reply(&reply).unwrap();
        assert_eq!(turn.tool_calls[0].arguments, json!("not json"));
    }

    #[test]
    fn usage_splits_cached_tokens_and_prices_them() {
        let reply = json!({"usage": {
            "prompt_tokens": 1000, "completion_tokens": 50,
            "prompt_tokens_details": {"cached_tokens": 600}
        }});
        let pricing = Pricing { input: 2.0, output: 8.0, cache_read: Some(0.5), cache_write: None };
        let usage = parse_usage(&reply, Some(pricing)).unwrap();
        assert_eq!(usage.tokens, Tokens { input: 400, cache_read: 600, cache_write: 0, output: 50 });
        // 400 * 2 + 600 * 0.5 + 50 * 8, per million.
        match usage.cost {
            Cost::Configured(cost) => assert!((cost - 0.0015).abs() < 1e-12, "{cost}"),
            other => panic!("unexpected: {other:?}"),
        }
        assert_eq!(parse_usage(&reply, None).unwrap().cost, Cost::Unknown);
    }

    #[test]
    fn a_cost_reported_by_the_server_wins() {
        let reply = json!({"usage": {"prompt_tokens": 10, "completion_tokens": 5, "cost": 0.0123}});
        let free = Some(Pricing::FREE);
        assert_eq!(parse_usage(&reply, free).unwrap().cost, Cost::Reported(0.0123));
        // A nonsensical cost is ignored rather than trusted.
        let negative = json!({"usage": {"prompt_tokens": 10, "completion_tokens": 5, "cost": -1}});
        assert_eq!(parse_usage(&negative, None).unwrap().cost, Cost::Unknown);
    }

    #[test]
    fn missing_or_odd_usage() {
        assert_eq!(parse_usage(&json!({}), None), None);
        assert_eq!(parse_usage(&json!({"usage": null}), None), None);
        assert_eq!(parse_usage(&json!({"usage": {"completion_tokens": 5}}), None), None);
        // More cached than prompt tokens cannot be; the count is capped.
        let odd = json!({"usage": {"prompt_tokens": 10, "prompt_tokens_details": {"cached_tokens": 99}}});
        assert_eq!(
            parse_usage(&odd, None).unwrap().tokens,
            Tokens { input: 0, cache_read: 10, cache_write: 0, output: 0 }
        );
    }

    #[test]
    fn errors_and_refusals() {
        assert!(matches!(parse_reply(&json!({})), Err(LlmError::Protocol(_))));
        assert!(matches!(parse_reply(&json!({"error": {"message": "boom"}})), Err(LlmError::Protocol(_))));
        let refusal = json!({"choices": [{"message": {"content": null, "refusal": "no"}}]});
        assert!(matches!(parse_reply(&refusal), Err(LlmError::Refused(_))));
    }
}
