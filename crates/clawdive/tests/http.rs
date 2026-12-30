//! The model adapters and the `clawdive` binary against a local fake server.

use clawdive::config::{ModelConfig, Preset, Provider};
use clawdive::llm::anthropic::AnthropicModel;
use clawdive::llm::http::JsonClient;
use clawdive::llm::openai::OpenAiModel;
use clawdive::llm::{LlmError, Model, Part, Request, ToolSpec, Turn};
use serde_json::{json, Value};
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// A variable Cargo sets to the package name ("clawdive") for every test
/// process. Using it as the "API key" avoids changing the environment of a
/// multi-threaded test binary.
const KEY_VARIABLE: &str = "CARGO_PKG_NAME";

/// What the fake server saw in one request.
#[derive(Debug)]
struct Seen {
    path: String,
    headers: Vec<(String, String)>,
    body: Value,
    /// The body as it arrived, for requests that are not JSON.
    raw: Vec<u8>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
}

/// Serves the given `(status, body)` replies in order, one per request, and
/// reports each request on the returned channel.
fn serve(replies: Vec<(u16, Value)>) -> (String, mpsc::Receiver<Seen>) {
    serve_with_ps(replies, None)
}

/// Like [`serve`], and also answers Ollama's `GET /api/ps` with `running`
/// (or 404 when `None`). Those probes do not use up a scripted reply and are
/// not reported on the channel.
fn serve_with_ps(replies: Vec<(u16, Value)>, running: Option<Value>) -> (String, mpsc::Receiver<Seen>) {
    let server = tiny_http::Server::http("127.0.0.1:0").expect("binding a local port");
    let address = format!("http://{}", server.server_addr().to_ip().expect("an IP address"));
    let (sender, receiver) = mpsc::channel();
    let json_header = || "content-type: application/json".parse::<tiny_http::Header>().unwrap();
    thread::spawn(move || {
        let mut replies = replies.into_iter();
        // Keep answering probes for a moment after the last scripted reply.
        while let Ok(Some(mut request)) = server.recv_timeout(Duration::from_secs(20)) {
            if request.url().starts_with("/api/ps") {
                let (status, body) = match &running {
                    Some(running) => (200, running.to_string()),
                    None => (404, "{}".to_string()),
                };
                let response = tiny_http::Response::from_string(body)
                    .with_status_code(status)
                    .with_header(json_header());
                let _ = request.respond(response);
                continue;
            }
            let Some((status, body)) = replies.next() else { return };
            let mut raw = Vec::new();
            let _ = request.as_reader().read_to_end(&mut raw);
            let text = String::from_utf8_lossy(&raw).into_owned();
            let seen = Seen {
                path: request.url().to_string(),
                headers: request
                    .headers()
                    .iter()
                    .map(|header| (header.field.to_string(), header.value.to_string()))
                    .collect(),
                body: serde_json::from_str(&text).unwrap_or(Value::Null),
                raw,
            };
            let _ = sender.send(seen);
            let response = tiny_http::Response::from_string(body.to_string())
                .with_status_code(status)
                .with_header(json_header());
            let _ = request.respond(response);
        }
    });
    (address, receiver)
}

fn fast_client() -> JsonClient {
    JsonClient::new(Duration::from_secs(10)).unwrap().with_backoff(Duration::from_millis(5))
}

fn tools() -> Vec<ToolSpec> {
    vec![clawdive::prompt::tool_spec()]
}

fn user(text: &str) -> Vec<Turn> {
    vec![Turn::User(vec![Part::Text(text.into())])]
}

fn openai_reply(arguments: Value) -> Value {
    json!({"usage": {"prompt_tokens": 2000, "completion_tokens": 25,
                     "prompt_tokens_details": {"cached_tokens": 1500}},
           "choices": [{"finish_reason": "tool_calls", "message": {
        "role": "assistant",
        "content": null,
        "tool_calls": [{"id": "call_a", "type": "function",
            "function": {"name": "computer", "arguments": arguments.to_string()}}]
    }}]})
}

fn anthropic_reply(input: Value) -> Value {
    json!({"type": "message", "role": "assistant", "stop_reason": "tool_use", "content": [
        {"type": "thinking", "thinking": "", "signature": "sig"},
        {"type": "tool_use", "id": "toolu_a", "name": "computer", "input": input}
    ]})
}

#[test]
fn openai_round_trip() {
    let (address, seen) = serve(vec![(200, openai_reply(json!({"action": "click", "x": 4, "y": 5})))]);
    let config = ModelConfig {
        base_url: format!("{address}/v1"),
        model: "some-model".into(),
        api_key_env: KEY_VARIABLE.into(),
        ..Preset::Openai.model_config()
    };
    let model = OpenAiModel::new(config).unwrap().with_client(fast_client());
    let turns = user("hi");
    let tools = tools();
    let reply = model.complete(&Request { system: "sys", turns: &turns, tools: &tools }).unwrap();

    assert_eq!(reply.tool_calls.len(), 1);
    assert_eq!(reply.tool_calls[0].arguments, json!({"action": "click", "x": 4, "y": 5}));

    let request = seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(request.path, "/v1/chat/completions");
    assert_eq!(request.header("authorization"), Some("Bearer clawdive"));
    assert_eq!(request.body["model"], "some-model");
    assert_eq!(request.body["messages"][0]["role"], "system");
    assert_eq!(request.body["tools"][0]["function"]["name"], "computer");
}

#[test]
fn local_server_needs_no_key() {
    let (address, seen) = serve(vec![(200, json!({"choices": [{"message": {"content": "ready"}}]}))]);
    let config = ModelConfig {
        base_url: format!("{address}/v1/"),
        model: "local".into(),
        ..Preset::Ollama.model_config()
    };
    let model = OpenAiModel::new(config).unwrap().with_client(fast_client());
    let turns = user("hi");
    let reply = model.complete(&Request { system: "sys", turns: &turns, tools: &[] }).unwrap();
    assert_eq!(reply.text, "ready");
    let request = seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(request.path, "/v1/chat/completions");
    assert!(request.header("authorization").is_none());
}

#[test]
fn ollama_with_a_small_context_produces_one_warning() {
    let chat = json!({"choices": [{"message": {"content": "ready"}}]});
    let running =
        json!({"models": [{"name": "vision:latest", "model": "vision:latest", "context_length": 4096}]});
    let (address, seen) = serve_with_ps(vec![(200, chat.clone()), (200, chat)], Some(running));
    let config = ModelConfig {
        base_url: format!("{address}/v1"),
        model: "vision".into(),
        ..Preset::Ollama.model_config()
    };
    let model = OpenAiModel::new(config).unwrap().with_client(fast_client());
    let turns = user("hi");
    model.complete(&Request { system: "s", turns: &turns, tools: &[] }).unwrap();
    let notices = model.notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("context of 4096 tokens"));
    // Reported once, and the server is not asked again.
    model.complete(&Request { system: "s", turns: &turns, tools: &[] }).unwrap();
    assert!(model.notices().is_empty());
    assert_eq!(seen.try_iter().count(), 2);
}

#[test]
fn binary_doctor_fails_on_a_small_ollama_context() {
    let chat = json!({"choices": [{"message": {"content": "ready"}}]});
    let running = json!({"models": [{"name": "vision:latest", "context_length": 4096}]});
    let (address, _seen) = serve_with_ps(vec![(200, chat)], Some(running));
    let output = clawdive().args(["doctor", "--base-url", &address, "--model", "vision"]).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "stdout: {stdout}");
    assert!(
        stdout.contains("FAIL  model: Ollama is running vision with a context of 4096 tokens"),
        "stdout: {stdout}"
    );
}

#[test]
fn missing_key_is_reported_without_a_request() {
    let config = ModelConfig {
        base_url: "http://127.0.0.1:9/v1".into(),
        model: "m".into(),
        api_key_env: "CLAWDIVE_TEST_UNSET_KEY".into(),
        ..Preset::Openai.model_config()
    };
    let model = OpenAiModel::new(config).unwrap().with_client(fast_client());
    let turns = user("hi");
    let error = model.complete(&Request { system: "s", turns: &turns, tools: &[] }).unwrap_err();
    assert!(matches!(error, LlmError::Auth(message) if message.contains("CLAWDIVE_TEST_UNSET_KEY")));
}

#[test]
fn anthropic_round_trip() {
    let (address, seen) = serve(vec![(200, anthropic_reply(json!({"action": "key", "keys": "cmd+c"})))]);
    let config = ModelConfig {
        base_url: address,
        api_key_env: KEY_VARIABLE.into(),
        ..Preset::Anthropic.model_config()
    };
    assert_eq!(config.provider, Provider::Anthropic);
    let model = AnthropicModel::new(config).unwrap().with_client(fast_client());
    let turns = user("hi");
    let tools = tools();
    let reply = model.complete(&Request { system: "sys", turns: &turns, tools: &tools }).unwrap();

    assert_eq!(reply.tool_calls[0].id, "toolu_a");
    assert_eq!(reply.tool_calls[0].arguments, json!({"action": "key", "keys": "cmd+c"}));
    // The thinking block is kept for the next request.
    assert_eq!(reply.raw.as_ref().unwrap()[0]["type"], "thinking");

    let request = seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(request.path, "/v1/messages");
    assert_eq!(request.header("x-api-key"), Some("clawdive"));
    assert_eq!(request.header("anthropic-version"), Some("2026-10-21"));
    // A non-Anthropic host gets neither the beta header nor the beta field.
    assert!(request.header("anthropic-beta").is_none());
    assert!(request.body.get("fallbacks").is_none());
    assert_eq!(request.body["model"], "claude-opus-5-5");
    assert_eq!(request.body["system"], "sys");
    assert_eq!(request.body["tools"][0]["name"], "computer");
    assert!(request.body["tools"][0]["input_schema"]["properties"]["actions"]["items"]["properties"]
        ["action"]
        .is_object());
}

#[test]
fn transient_errors_are_retried() {
    let (address, seen) = serve(vec![
        (529, json!({"type": "error", "error": {"type": "overloaded_error", "message": "busy"}})),
        (429, json!({"error": "slow down"})),
        (200, json!({"choices": [{"message": {"content": "third time lucky"}}]})),
    ]);
    let config = ModelConfig { base_url: address, model: "m".into(), ..Preset::Ollama.model_config() };
    let model = OpenAiModel::new(config).unwrap().with_client(fast_client());
    let turns = user("hi");
    let reply = model.complete(&Request { system: "s", turns: &turns, tools: &[] }).unwrap();
    assert_eq!(reply.text, "third time lucky");
    assert_eq!(seen.try_iter().count(), 3);
}

#[test]
fn client_errors_are_not_retried() {
    let (address, seen) = serve(vec![
        (400, json!({"error": {"message": "bad request"}})),
        (200, json!({"choices": [{"message": {"content": "never served"}}]})),
    ]);
    let config = ModelConfig { base_url: address, model: "m".into(), ..Preset::Ollama.model_config() };
    let model = OpenAiModel::new(config).unwrap().with_client(fast_client());
    let turns = user("hi");
    let error = model.complete(&Request { system: "s", turns: &turns, tools: &[] }).unwrap_err();
    match error {
        LlmError::Http { status, body } => {
            assert_eq!(status, 400);
            assert!(body.contains("bad request"));
        }
        other => panic!("unexpected: {other:?}"),
    }
    assert_eq!(seen.try_iter().count(), 1);
}

#[test]
fn unreachable_server_is_a_transport_error() {
    // Port 9 (discard) is closed on the loopback interface.
    let config = ModelConfig {
        base_url: "http://127.0.0.1:9".into(),
        model: "m".into(),
        ..Preset::Ollama.model_config()
    };
    let model = OpenAiModel::new(config).unwrap().with_client(fast_client());
    let turns = user("hi");
    let error = model.complete(&Request { system: "s", turns: &turns, tools: &[] }).unwrap_err();
    assert!(matches!(error, LlmError::Transport(_)), "{error:?}");
}

/// A config file under which sites and apps that are on no list are used
/// unasked, for tests whose subject is something else. The directory goes
/// when the returned handle does.
fn nothing_listed_is_asked_about() -> (tempfile::TempDir, String) {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    std::fs::write(&config, "[sites]\nunlisted = \"allow\"\n\n[apps]\nunlisted = \"allow\"\n").unwrap();
    let path = config.to_str().unwrap().to_string();
    (directory, path)
}

fn clawdive() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_clawdive"));
    // Keep the developer's own config file and keys out of the test.
    command.env("XDG_CONFIG_HOME", std::env::temp_dir().join("clawdive-test-no-config"));
    command.env_remove("CLAWDIVE_CONFIG");
    command.env("CLAWDIVE_MOCK_DESKTOP", "1");
    // Tests that are not about the approval log keep it off, so nothing is
    // written to the developer's own log.
    command.env("CLAWDIVE_AUDIT_LOG", "off");
    // Nor is a record kept of what the tasks here do; the tests of the
    // record name a folder of their own for it.
    command.env("CLAWDIVE_RECORD", "off");
    // Nor is the developer's own Keychain asked for keys.
    command.env("CLAWDIVE_KEYCHAIN", "off");
    // These tests are about the screen stage unless they say otherwise;
    // the built-in tools would put a command-line stage in front of it.
    command.env("CLAWDIVE_BUILTINS", "off");
    command
}

#[test]
fn binary_keeps_a_record_of_a_task_and_can_show_and_check_it() {
    let (address, _seen) = serve(vec![
        (200, openai_reply(json!({"action": "type", "text": "milk", "note": "Write the list"}))),
        (200, openai_reply(json!({"action": "done", "summary": "Typed the list."}))),
    ]);
    let folder = tempfile::tempdir().unwrap();
    let kept = folder.path().join("record");
    let (_config_kept, config) = nothing_listed_is_asked_about();
    let with_record = || {
        let mut command = clawdive();
        command.env("CLAWDIVE_RECORD", &kept);
        command
    };
    let output = with_record()
        .args(["run", "--config", &config, "--base-url", &address, "--model", "fake"])
        .arg("write a grocery list")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    // The run says where its record is.
    let said = stderr.lines().find(|line| line.starts_with("record: ")).expect("a line naming the record");
    let trace = said.split_whitespace().nth(1).unwrap();
    assert_eq!(trace.len(), 32);

    // The list of tasks.
    let listed = with_record().args(["record", "list", "--config", &config]).output().unwrap();
    let lines = String::from_utf8_lossy(&listed.stdout);
    assert!(lines.contains("done") && lines.contains("terminal") && lines.contains(&trace[..8]), "{lines}");
    assert!(lines.contains("write a grocery list"), "{lines}");
    assert!(String::from_utf8_lossy(&listed.stderr).contains("1 tasks recorded"));

    // What the task did, for a person and as stored.
    let shown = with_record().args(["record", "show", "--config", &config]).output().unwrap();
    let lines = String::from_utf8_lossy(&shown.stdout);
    assert!(lines.contains("task started from terminal: \"write a grocery list\""), "{lines}");
    assert!(lines.contains("step 1: type \"milk\"  (Write the list)"), "{lines}");
    assert!(lines.contains("screenshot ") && lines.contains("for the model"), "{lines}");
    assert!(lines.contains("task ended: done after 2 step(s), 2 model call(s). Typed the list."), "{lines}");
    let stored =
        with_record().args(["record", "show", &trace[..6], "--json", "--config", &config]).output().unwrap();
    let events: Vec<Value> = String::from_utf8_lossy(&stored.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events[0]["event"], "task_started");
    assert!(events.iter().all(|event| event["trace"] == trace));

    // As it was written: the check passes.
    let checked = with_record().args(["record", "verify", "--config", &config]).output().unwrap();
    let lines = String::from_utf8_lossy(&checked.stdout);
    assert!(checked.status.success(), "{lines}");
    assert!(lines.contains("1 tasks, ") && lines.contains("the record is as it was written"), "{lines}");

    // One word changed in the task's file: the check says so and fails.
    let file = std::fs::read_dir(&kept)
        .unwrap()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|path| path.file_name().is_some_and(|name| name != "index.jsonl"))
        .unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("milk", "wine")).unwrap();
    let checked = with_record().args(["record", "verify", "--config", &config]).output().unwrap();
    let lines = String::from_utf8_lossy(&checked.stdout);
    assert!(!checked.status.success());
    assert!(lines.contains("CHANGED: task ") && lines.contains("the record has been changed"), "{lines}");

    // Turned off: nothing is kept, and the commands say so.
    let off = clawdive().args(["record", "list", "--config", &config]).output().unwrap();
    assert!(!off.status.success());
    assert!(String::from_utf8_lossy(&off.stderr).contains("no record of tasks is kept"));
}

#[test]
fn mcp_names_the_record_of_a_task_and_does_not_run_one_it_cannot_record() {
    let folder = tempfile::tempdir().unwrap();
    let kept = folder.path().join("record");
    let (_config_kept, config) = nothing_listed_is_asked_about();
    let hello = |client: &mut McpClient| {
        client.request(
            "initialize",
            json!({"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
        );
        client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    };
    let (model, _seen) =
        serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "Nothing to do."}])))]);
    let mut client = McpClient::start(&model, &["--config", &config], &[("CLAWDIVE_RECORD", kept.as_path())]);
    hello(&mut client);
    let answer =
        client.request("tools/call", json!({"name": "run_task", "arguments": {"task": "look around"}}));
    let content = &answer["result"]["structuredContent"];
    assert_eq!(content["state"], "done", "{answer}");
    let trace = content["record"].as_str().unwrap().to_string();
    assert_eq!(trace.len(), 32);
    let listed = clawdive::record::tasks(&kept).unwrap();
    assert_eq!(
        (listed.len(), listed[0].trace.as_str(), listed[0].origin.as_str()),
        (1, trace.as_str(), "mcp")
    );
    assert!(clawdive::record::check(&kept, None).unwrap().intact());

    // A record that cannot be written: a file is where its folder would be.
    // The task is one nobody watches, so it does not run.
    let blocked = folder.path().join("blocked");
    std::fs::write(&blocked, "in the way").unwrap();
    let (model, seen) =
        serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "Nothing to do."}])))]);
    let mut client =
        McpClient::start(&model, &["--config", &config], &[("CLAWDIVE_RECORD", blocked.as_path())]);
    hello(&mut client);
    let answer =
        client.request("tools/call", json!({"name": "run_task", "arguments": {"task": "look around"}}));
    let content = &answer["result"]["structuredContent"];
    assert_eq!(content["state"], "failed", "{answer}");
    assert!(content["summary"].as_str().unwrap().contains("the record of this task could not be started"));
    assert_eq!(content["record"], Value::Null);
    assert_eq!(seen.try_iter().count(), 0, "the model was not asked");
}

#[test]
fn binary_runs_a_task_end_to_end_against_an_openai_compatible_server() {
    let (address, seen) = serve(vec![
        (200, openai_reply(json!({"action": "click", "x": 100, "y": 100, "note": "Open the menu"}))),
        (200, openai_reply(json!({"action": "type", "text": "hello"}))),
        (200, openai_reply(json!({"action": "done", "summary": "Typed hello."}))),
    ]);
    let trace = tempfile::tempdir().unwrap();
    let output = clawdive()
        .args(["run", "type hello", "--base-url", &format!("{address}/v1"), "--model", "fake-vision"])
        .args(["--confirm-ui", "terminal", "--trace-dir"])
        .arg(trace.path())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "Typed hello.");
    assert!(stderr.contains("[1/40] click at (100, 100)"), "stderr: {stderr}");
    assert!(stderr.contains("Open the menu"));
    assert!(stderr.contains("finished in 3 step(s)"));
    // Each call reports its time and tokens; the run ends with totals.
    assert_eq!(
        stderr.matches("2,000 in (1,500 cached) · 25 out · no price known").count(),
        3,
        "stderr: {stderr}"
    );
    assert!(stderr.contains("usage: 3 model calls, 6,000 in (4,500 cached), 75 out"), "stderr: {stderr}");
    assert!(stderr.contains("cost: unknown; set prices under [model.pricing]"), "stderr: {stderr}");
    assert!(stderr.contains("time: "), "stderr: {stderr}");

    let requests: Vec<Seen> = seen.try_iter().collect();
    assert_eq!(requests.len(), 3);
    // First request: system prompt, then the task with a screenshot.
    let first = &requests[0].body["messages"];
    assert!(first[0]["content"].as_str().unwrap().contains("operating a Mac"));
    assert!(first[1]["content"][0]["text"].as_str().unwrap().contains("Task: type hello"));
    assert!(first[1]["content"][1]["image_url"]["url"]
        .as_str()
        .unwrap()
        .starts_with("data:image/jpeg;base64,/9j/"));
    // Third request carries both earlier tool calls and their results.
    let roles: Vec<&str> = requests[2].body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["system", "user", "assistant", "tool", "user", "assistant", "tool", "user"]);
    assert!(trace.path().join("step-002.jpg").exists());
}

#[test]
fn binary_prices_a_run_from_configured_prices() {
    let (address, _seen) = serve(vec![(200, openai_reply(json!({"action": "done", "summary": "ok"})))]);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    std::fs::write(
        &path,
        format!(
            "[model]\nbase_url = \"{address}\"\nmodel = \"fake\"\n\n\
             [model.pricing]\ninput = 2.0\noutput = 10.0\ncache_read = 0.2\n"
        ),
    )
    .unwrap();
    let output = clawdive().args(["run", "anything", "--config"]).arg(&path).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    // 500 * $2 + 1500 * $0.20 + 25 * $10 per million = $0.00155.
    assert!(
        stderr.contains("cost: $0.0015, estimated from [model.pricing]")
            || stderr.contains("cost: $0.0016, estimated from [model.pricing]"),
        "stderr: {stderr}"
    );
}

#[test]
fn binary_declines_consequential_actions_without_a_terminal() {
    let (address, _seen) = serve(vec![
        (200, openai_reply(json!({"action": "key", "keys": "cmd+delete"}))),
        (200, openai_reply(json!({"action": "done", "summary": "Nothing was deleted."}))),
    ]);
    let output = clawdive()
        .args([
            "run",
            "delete the file",
            "--base-url",
            &address,
            "--model",
            "fake",
            "--confirm-ui",
            "terminal",
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(stderr.contains("needs approval: this shortcut deletes things"), "stderr: {stderr}");
    assert!(stderr.contains("declined by the user"));
}

#[test]
fn binary_reports_configuration_problems() {
    let output = clawdive().args(["run", "anything"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no model server configured"), "stderr: {stderr}");

    let output = clawdive().args(["run", "anything", "--preset", "ollama"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no model selected"));
}

#[test]
fn binary_init_writes_a_loadable_config() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nested").join("config.toml");
    let output = clawdive().args(["init", "--preset", "anthropic", "--path"]).arg(&path).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    // Refuses to overwrite without --force.
    let again = clawdive().args(["init", "--preset", "ollama", "--path"]).arg(&path).output().unwrap();
    assert_eq!(again.status.code(), Some(1));

    let shown = clawdive().args(["config", "--config"]).arg(&path).output().unwrap();
    assert!(shown.status.success(), "{}", String::from_utf8_lossy(&shown.stderr));
    let text = String::from_utf8_lossy(&shown.stdout);
    assert!(text.contains("provider = \"anthropic\""));
    assert!(text.contains("model = \"claude-opus-5-5\""));
}

#[test]
fn binary_doctor_checks_the_model_connection() {
    let (address, _seen) = serve(vec![(200, json!({"choices": [{"message": {"content": "ready"}}]}))]);
    let output = clawdive().args(["doctor", "--base-url", &address, "--model", "fake"]).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "stdout: {stdout}");
    assert!(stdout.contains("ok    screenshot: screen 1512x982 points"), "stdout: {stdout}");
    assert!(stdout.contains("replied \"ready\""), "stdout: {stdout}");
    assert!(stdout.contains("all checks passed"));
}

// ---------------------------------------------------------------------------
// Engine mode: the binary driven by a host over JSON Lines.
// ---------------------------------------------------------------------------

/// A scripted host for `clawdive engine`.
struct EngineHost {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    lines: mpsc::Receiver<Value>,
    /// Every message the engine sent, in order.
    log: Vec<Value>,
    /// The windows this host says are on the screen, front to back.
    windows: Value,
}

impl EngineHost {
    fn start(extra_args: &[&str]) -> EngineHost {
        EngineHost::start_with(extra_args, &[])
    }

    fn start_with(extra_args: &[&str], environment: &[(&str, &std::path::Path)]) -> EngineHost {
        let mut child = clawdive()
            .envs(environment.iter().copied())
            .arg("engine")
            .args(extra_args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("starting the engine");
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stdout).lines() {
                let Ok(line) = line else { return };
                let value =
                    serde_json::from_str::<Value>(&line).unwrap_or_else(|_| panic!("not JSON: {line}"));
                if sender.send(value).is_err() {
                    return;
                }
            }
        });
        let mut host = EngineHost { child, stdin, lines, log: Vec::new(), windows: json!([]) };
        // Like the app, this host can say which windows are on the screen.
        host.send(json!({"type": "hello", "can": ["windows"]}));
        host
    }

    fn send(&mut self, message: Value) {
        use std::io::Write;
        writeln!(self.stdin, "{message}").expect("writing to the engine");
    }

    fn recv(&mut self) -> Value {
        let message = self.lines.recv_timeout(Duration::from_secs(30)).expect("the engine went quiet");
        self.log.push(message.clone());
        message
    }

    /// Runs one task, answering the engine's requests with `answer` until
    /// the engine reports that the task finished. Returns that message.
    fn run(&mut self, task: &str, answer: impl FnMut(&Value, &mut EngineHost) -> Value) -> Value {
        self.run_as(json!({"type": "run", "task": task}), answer)
    }

    /// Like [`EngineHost::run`], with the `run` message given whole.
    fn run_as(&mut self, run: Value, mut answer: impl FnMut(&Value, &mut EngineHost) -> Value) -> Value {
        self.send(run);
        loop {
            let message = self.recv();
            if message["type"] == "finished" {
                return message;
            }
            if message.get("id").is_some() {
                let mut reply = if message["type"] == "windows" {
                    json!({"ok": true, "windows": self.windows})
                } else {
                    answer(&message, self)
                };
                reply["type"] = json!("reply");
                reply["id"] = message["id"].clone();
                self.send(reply);
            }
        }
    }

    fn of_type(&self, kind: &str) -> Vec<&Value> {
        self.log.iter().filter(|message| message["type"] == kind).collect()
    }
}

impl Drop for EngineHost {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A capture reply: a 640x400 image of a screen that is 1280x800 points.
fn capture_reply() -> Value {
    use base64::Engine;
    let image = base64::engine::general_purpose::STANDARD.encode(clawdive::desktop::mock::png(640, 400));
    json!({"ok": true, "image": image, "screen": {"w": 1280, "h": 800}})
}

/// Captures succeed, actions succeed, and the user says `approve`.
fn cooperative(approve: bool) -> impl FnMut(&Value, &mut EngineHost) -> Value {
    move |request, _| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        Some("confirm") => json!({"approved": approve}),
        Some("ask") => json!({"answer": "blue"}),
        _ => json!({"ok": true}),
    }
}

fn openai_batch(actions: Value) -> Value {
    openai_reply(json!({"actions": actions}))
}

#[test]
fn calibrate_finds_the_coordinate_system_a_model_answers_in_and_can_save_it() {
    let click = |x: i64, y: i64| (200, openai_reply(json!({"action": "click", "x": x, "y": y})));
    // The middle of each of the four targets on the built-in picture, in
    // pixels and on the 0 to 1000 grid.
    let pixels = [(254, 110), (155, 193), (1050, 110), (1116, 407)];
    let grid = [(199, 137), (121, 241), (820, 137), (872, 509)];

    // A model that always answers in pixels: right when asked for pixels,
    // far off when its numbers are read as a grid.
    let replies = pixels.iter().chain(pixels.iter()).map(|(x, y)| click(*x, *y)).collect();
    let (address, seen) = serve(replies);
    let output = clawdive()
        .args(["calibrate", "--base-url", &format!("{address}/v1"), "--model", "fake-vision"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}{}", String::from_utf8_lossy(&output.stderr));
    assert!(stdout.contains("image_pixels     4 of 4 clicks landed"), "{stdout}");
    assert!(stdout.contains("normalized_1000  0 of 4 clicks landed"), "{stdout}");
    assert!(stdout.contains("answers in \"image_pixels\", which is what is set"), "{stdout}");
    // Eight calls, each with the picture and one target named, and nothing else.
    let requests: Vec<Seen> = seen.try_iter().collect();
    assert_eq!(requests.len(), 8);
    assert!(requests[0].body.to_string().contains("Click the Save button in the toolbar. Do nothing else."));

    // A model that answers on the grid, with pixels set: it says so, and
    // with --set the config file is changed.
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("config.toml");
    let (address, _seen) = serve(Vec::new());
    std::fs::write(
        &file,
        format!("# mine\n[model]\nprovider = \"openai\"\nbase_url = \"{address}/v1\"\nmodel = \"fake-vision\"\napi_key_env = \"\"\n"),
    )
    .unwrap();
    for set in [false, true] {
        let replies =
            pixels.iter().map(|_| click(10, 700)).chain(grid.iter().map(|(x, y)| click(*x, *y))).collect();
        let (address, _seen) = serve(replies);
        let mut command = clawdive();
        command.args(["calibrate", "--base-url", &format!("{address}/v1"), "--config"]).arg(&file);
        if set {
            command.arg("--set");
        }
        let output = command.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("answers in \"normalized_1000\", but \"image_pixels\" is set"), "{stdout}");
        assert_eq!(output.status.success(), set, "{stdout}");
        let saved = std::fs::read_to_string(&file).unwrap();
        assert_eq!(saved.contains("coordinates = \"normalized_1000\""), set, "{saved}");
        assert!(saved.starts_with("# mine\n"), "{saved}");
    }

    // A model whose clicks land nowhere is called what it is.
    let (address, _seen) = serve((0..8).map(|_| click(5, 5)).collect());
    let output = clawdive()
        .args(["calibrate", "--base-url", &format!("{address}/v1"), "--model", "fake-vision"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("did not land its clicks in either system"));
}

#[test]
fn engine_runs_a_batch_through_the_host() {
    let (address, _seen) = serve(vec![
        (
            200,
            openai_batch(json!([
                {"action": "click", "x": 320, "y": 200, "note": "Focus the field"},
                {"action": "key", "keys": "cmd+a"},
                {"action": "type", "text": "Zürich"}
            ])),
        ),
        (200, openai_batch(json!([{"action": "done", "summary": "Typed it."}]))),
    ]);
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);

    let ready = host.recv();
    assert_eq!(ready["type"], "ready");
    assert_eq!(ready["protocol"], 1);
    assert!(ready["model"].as_str().unwrap().contains("fake"));

    let finished = host.run("type the city", cooperative(true));
    assert_eq!(finished["outcome"], "done");
    assert_eq!(finished["text"], "Typed it.");
    assert_eq!(finished["steps"], 2);
    assert_eq!(finished["usage"]["calls"], 2);
    assert_eq!(finished["usage"]["input"], 4000);
    assert!(finished["timings_ms"]["total"].as_u64().is_some());

    // The host was asked to do exactly the three actions, with positions in
    // screen points (the image is half the screen's size) and keys parsed.
    let actions: Vec<Value> = host.of_type("perform").iter().map(|m| m["action"].clone()).collect();
    assert_eq!(
        actions,
        vec![
            json!({"action": "click", "x": 641, "y": 401, "button": "left", "count": 1}),
            json!({"action": "key", "keys": "cmd+a", "modifiers": ["cmd"], "key": {"char": "a"}}),
            json!({"action": "type", "text": "Zürich", "method": "paste"}),
        ]
    );
    // One screenshot before the task; one look before the click, to see
    // that its target is as the model saw it; then two looks after each
    // action: the second shows that the screen is still, and the last of
    // all is the screenshot the model gets, so none is taken for it.
    assert_eq!(host.of_type("capture").len(), 8);
    let steps: Vec<&str> = host.of_type("step").iter().map(|m| m["action"].as_str().unwrap()).collect();
    assert_eq!(steps, vec!["click at (320, 200)", "press cmd+a", "type \"Zürich\"", "done"]);
    assert_eq!(host.of_type("step")[0]["note"], "Focus the field");
    let calls = host.of_type("call");
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["tokens"]["cache_read"], 1500);
    assert!(calls[0]["model_ms"].as_u64().is_some());

    // The engine stays up for the next task.
    host.send(json!({"type": "stop"}));
    host.send(json!({"type": "bogus"}));
    assert_eq!(host.recv()["type"], "info");
}

#[test]
fn engine_never_asks_the_host_to_perform_a_declined_action() {
    let (address, seen) = serve(vec![
        (
            200,
            openai_batch(json!([
                {"action": "type", "text": "Dear Sam"},
                {"action": "key", "keys": "cmd+return", "note": "Send it"},
                {"action": "type", "text": "after"}
            ])),
        ),
        (200, openai_batch(json!([{"action": "done", "summary": "Not sent."}]))),
    ]);
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    let ready = host.recv();
    assert_eq!(ready["type"], "ready");
    // The app's shortcut comes parsed, in the form of a key action.
    assert_eq!(
        ready["shortcut"],
        json!({"action": "key", "keys": "ctrl+alt+c", "modifiers": ["alt", "ctrl"], "key": {"char": "c"}})
    );
    // So does the shortcut for a spoken task, with how speech becomes text.
    assert_eq!(ready["voice_shortcut"]["keys"], "ctrl+alt+v");
    assert_eq!(ready["voice"], json!({"engine": "apple", "language": "", "on_device_only": true}));
    let finished = host.run("send the mail", cooperative(false));
    assert_eq!(finished["outcome"], "done");

    // The routine first action ran; the send was put to the user, declined,
    // and neither it nor anything after it reached the host.
    let performed: Vec<&str> =
        host.of_type("perform").iter().map(|m| m["action"]["action"].as_str().unwrap()).collect();
    assert_eq!(performed, vec!["type"]);
    assert_eq!(host.of_type("perform")[0]["action"]["text"], "Dear Sam");
    let confirms = host.of_type("confirm");
    assert_eq!(confirms.len(), 1);
    assert_eq!(confirms[0]["action"], "press cmd+return");
    assert_eq!(confirms[0]["reason"], "this shortcut sends or submits in many apps");
    assert_eq!(confirms[0]["note"], "Send it");
    assert_eq!(host.of_type("skipped").len(), 1);

    // The model was told.
    let requests: Vec<Seen> = seen.try_iter().collect();
    assert!(requests[1].body.to_string().contains("The user declined this action."));
}

#[test]
fn engine_asks_the_host_which_page_is_in_front_and_names_site_and_app_in_the_prompt() {
    let script = || {
        serve(vec![
            (200, openai_batch(json!([{"action": "click", "x": 320, "y": 200}]))),
            (200, openai_batch(json!([{"action": "done", "summary": "Clicked."}]))),
        ])
    };
    // Safari fills the screen and shows a page of a shop.
    let safari = || json!([{"app": "Safari", "bundle": "com.apple.Safari", "x": 0, "y": 0, "w": 1280, "h": 800, "layer": 0}]);
    let browsing = |approve: bool| {
        move |request: &Value, _: &mut EngineHost| match request["type"].as_str() {
            Some("capture") => capture_reply(),
            Some("page") => json!({"ok": true, "address": "https://www.shop.example/cart?item=1"}),
            Some("confirm") => json!({"approved": approve}),
            _ => json!({"ok": true}),
        }
    };

    // Nothing is listed: the app and the site are put to the user in one
    // prompt, which carries both for a host that offers to list them.
    let (address, _seen) = script();
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": ["page", "windows"]}));
    host.windows = safari();
    let finished = host.run("buy it", browsing(true));
    assert_eq!(finished["outcome"], "done");
    let confirms = host.of_type("confirm");
    assert_eq!(confirms.len(), 1);
    assert_eq!(
        confirms[0]["action"],
        "click at (320, 200), in Safari, which is not on your list of apps, at shop.example, which is not on \
         your list of sites"
    );
    assert_eq!(confirms[0]["reason"], "your list of apps does not cover this use of the app");
    assert_eq!(confirms[0]["site"], "shop.example");
    assert_eq!(confirms[0]["app"], json!({"name": "Safari", "right": "full", "bundle": "com.apple.Safari"}));
    assert!(!host.of_type("page").is_empty());
    assert_eq!(host.of_type("perform").len(), 1);

    // The site is blocked and the app allowed: nobody is asked, nothing is
    // done on the page, and the model is told why.
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    std::fs::write(&config, "[sites]\nblock = [\"shop.example\"]\n\n[apps]\nfull = [\"Safari\"]\n").unwrap();
    let (address, seen) = script();
    let mut host =
        EngineHost::start(&["--base-url", &address, "--model", "fake", "--config", config.to_str().unwrap()]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": ["page", "windows"]}));
    host.windows = safari();
    host.run("buy it", browsing(true));
    assert!(host.of_type("confirm").is_empty());
    assert!(host.of_type("perform").is_empty());
    let requests: Vec<Seen> = seen.try_iter().collect();
    let told = requests[1].body.to_string();
    assert!(told.contains("shows a page of shop.example, and nothing is done on it"), "{told}");
    // The first screenshot went out with the page blanked and said so.
    assert!(requests[0].body.to_string().contains("a page of shop.example, a site you may not use"));
    let infos: Vec<String> =
        host.of_type("info").iter().filter_map(|info| info["text"].as_str().map(str::to_string)).collect();
    assert!(infos.iter().any(|info| info.contains("the page of shop.example")), "{infos:?}");

    // A host that has not said it can tell which page is in front is not
    // asked, so that one written before this request existed is not left
    // waiting.
    let (_kept, config) = nothing_listed_is_asked_about();
    let (address, _seen) = script();
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake", "--config", &config]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": ["windows"]}));
    host.windows = safari();
    host.run("buy it", browsing(true));
    assert!(host.of_type("page").is_empty());
    assert!(host.of_type("confirm").is_empty());
    assert_eq!(host.of_type("perform").len(), 1);
}

#[test]
fn engine_reads_bundle_identifiers_from_the_host_and_asks_which_app_a_name_stands_for() {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    std::fs::write(
        &config,
        "[sites]\nunlisted = \"allow\"\n\n[apps]\nfull = [\"com.apple.Safari\"]\nnever =          [\"com.apple.MobileSMS\"]\n",
    )
    .unwrap();
    let (address, seen) = serve(vec![
        (200, openai_batch(json!([{"action": "click", "x": 320, "y": 200}]))),
        (200, openai_batch(json!([{"action": "open_app", "app": "Messages"}]))),
        (200, openai_batch(json!([{"action": "open_app", "app": "Mail"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Looked."}]))),
    ]);
    let mut host =
        EngineHost::start(&["--base-url", &address, "--model", "fake", "--config", config.to_str().unwrap()]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": ["windows", "app"]}));
    // Safari under a name the list does not have, known by its identifier.
    // What is not an identifier is not taken for one.
    host.windows = json!([
        {"app": "Safari-Browser", "bundle": "com.apple.Safari", "x": 0, "y": 0, "w": 1280, "h": 800, "layer": 0},
        {"app": "Other", "bundle": "not an identifier", "x": 0, "y": 0, "w": 10, "h": 10, "layer": 0},
    ]);
    let finished = host.run("look", |request: &Value, _: &mut EngineHost| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        Some("app") if request["name"] == "Messages" => json!({"ok": true, "bundle": "com.apple.MobileSMS"}),
        // An app the host does not know: no identifier.
        Some("app") => json!({"ok": true}),
        Some("confirm") => json!({"approved": false}),
        _ => json!({"ok": true}),
    });
    assert_eq!(finished["outcome"], "done");
    // The click in Safari ran unasked. Messages was refused unasked. Mail
    // is on no list, by name or identifier: asked about, and declined.
    let performed: Vec<&str> =
        host.of_type("perform").iter().map(|m| m["action"]["action"].as_str().unwrap()).collect();
    assert_eq!(performed, vec!["click"]);
    let confirms = host.of_type("confirm");
    assert_eq!(confirms.len(), 1);
    assert_eq!(confirms[0]["action"], "open app \"Mail\", which is not on your list of apps");
    // No identifier is known for Mail here, so the prompt carries none.
    assert_eq!(confirms[0]["app"], json!({"name": "Mail", "right": "full"}));
    let asked: Vec<&str> = host.of_type("app").iter().map(|m| m["name"].as_str().unwrap()).collect();
    assert!(asked.contains(&"Messages") && asked.contains(&"Mail"), "{asked:?}");
    let requests: Vec<Seen> = seen.try_iter().collect();
    let told = requests[2].body.to_string();
    assert!(told.contains("Messages is on the user's list of apps that ClawDive never uses"), "{told}");
}

#[test]
fn engine_goes_by_the_lists_as_they_are_when_a_task_starts() {
    // The engine keeps running while the user changes a list from a
    // terminal. The next task goes by the changed list.
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    let lists = |never: &str| {
        format!("[sites]\nunlisted = \"allow\"\n\n[apps]\nunlisted = \"allow\"\nnever = [{never}]\n")
    };
    std::fs::write(&config, lists("")).unwrap();
    let (address, _seen) = serve(vec![
        (200, openai_batch(json!([{"action": "open_app", "app": "Messages"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Opened."}]))),
        (200, openai_batch(json!([{"action": "open_app", "app": "Messages"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Could not."}]))),
    ]);
    let mut host =
        EngineHost::start(&["--base-url", &address, "--model", "fake", "--config", config.to_str().unwrap()]);
    assert_eq!(host.recv()["type"], "ready");
    host.run("open it", cooperative(true));
    assert_eq!(host.of_type("perform").len(), 1);

    std::fs::write(&config, lists("\"Messages\"")).unwrap();
    let finished = host.run("open it", cooperative(true));
    assert_eq!(host.of_type("perform").len(), 1, "the app on the list of those never used was opened");
    assert!(finished["text"].as_str().unwrap().starts_with("Not achieved:"), "{finished}");
}

#[test]
fn engine_works_the_next_task_with_the_model_the_settings_name_by_then() {
    // The app's engine kept the model it was started with. A model changed
    // from a terminal was in the settings and not in use, and the task's
    // log named the old one. It also named the main model alone, when
    // another did the work.
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    let (address, seen) = serve(vec![
        (200, openai_batch(json!([{"action": "done", "summary": "One."}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Two."}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Three."}]))),
    ]);
    let settings = |model: &str, rest: &str| {
        format!("[model]\nprovider = \"openai\"\nbase_url = \"{address}\"\nmodel = \"{model}\"\n{rest}")
    };
    std::fs::write(&config, settings("first", "")).unwrap();
    let mut host = EngineHost::start(&["--config", config.to_str().unwrap()]);
    assert_eq!(host.recv()["type"], "ready");
    host.run("say one", cooperative(true));
    assert_eq!(seen.recv().unwrap().body["model"], "first");
    let told = host.of_type("models");
    assert_eq!(told.len(), 1);
    assert_eq!(told[0]["model"], format!("openai-compatible:first at {address}"));
    assert_eq!(told[0]["text"], format!("model: openai-compatible:first at {address}"));

    // Another model, and one of its own for finding positions.
    let pointer =
        format!("\n[models.pointer]\nprovider = \"openai\"\nbase_url = \"{address}\"\nmodel = \"finder\"\n");
    std::fs::write(&config, settings("second", &pointer)).unwrap();
    host.run("say two", cooperative(true));
    assert_eq!(seen.recv().unwrap().body["model"], "second");
    let told = host.of_type("models");
    assert_eq!(told.len(), 2);
    assert_eq!(told[1]["model"], format!("openai-compatible:second at {address}"));
    assert_eq!(
        told[1]["text"],
        format!(
            "models: screen openai-compatible:second at {address}; commands and window outlines \
             openai-compatible:second at {address}; positions openai-compatible:finder at {address}"
        )
    );

    // And the first one again, which is still there.
    std::fs::write(&config, settings("first", "")).unwrap();
    host.run("say three", cooperative(true));
    assert_eq!(seen.recv().unwrap().body["model"], "first");
    assert_eq!(host.of_type("models").len(), 3);
}

/// Calls a tool of the server for other agents at `url`, as an agent
/// would, and returns the result.
fn agent_call(url: &str, tool: &str, arguments: Value) -> Value {
    let message = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": tool, "arguments": arguments},
    });
    let response = ureq::post(url)
        .timeout(Duration::from_secs(60))
        .set("Authorization", &format!("Bearer {MCP_TOKEN}"))
        .set("Content-Type", "application/json")
        .send_string(&message.to_string())
        .expect("the server for other agents did not answer");
    let answer: Value = serde_json::from_str(&response.into_string().unwrap()).unwrap();
    answer["result"].clone()
}

/// An engine set to serve other agents itself, and where it does.
fn engine_serving_agents(model: &str, can: Value, extra: &str) -> (EngineHost, String, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    std::fs::write(&config, format!("{extra}\n[mcp]\nin_app = true\nlisten = \"127.0.0.1:0\"\n")).unwrap();
    let mut host = EngineHost::start_with(
        &[
            "--base-url",
            model,
            "--model",
            "fake",
            "--completion-check",
            "off",
            "--config",
            config.to_str().unwrap(),
        ],
        &[("CLAWDIVE_MCP_TOKEN", std::path::Path::new(MCP_TOKEN))],
    );
    host.send(json!({"type": "hello", "can": can}));
    assert_eq!(host.recv()["type"], "ready");
    let agents = host.recv();
    assert_eq!(agents["type"], "agents", "{agents}");
    let url = agents["address"].as_str().unwrap_or_default().to_string();
    (host, url, directory)
}

#[test]
fn the_app_runs_a_task_from_another_agent_through_its_own_engine() {
    let (address, _seen) = serve(vec![
        (200, openai_batch(json!([{"action": "key", "keys": "cmd+l"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "The address bar has the focus."}]))),
    ]);
    let (mut host, url, _directory) = engine_serving_agents(&address, json!(["windows", "agent_tasks"]), "");
    assert!(url.starts_with("http://127.0.0.1:") && url.ends_with("/mcp"), "{url}");

    // The agent starts a task and waits for it. Meanwhile the app is asked
    // whether the task may begin, shows its steps and performs its actions.
    let agent = {
        let url = url.clone();
        thread::spawn(move || {
            agent_call(&url, "run_task", json!({"task": "focus the address bar", "wait_secs": 30}))
        })
    };
    let finished =
        host.run_as(json!({"type": "hello", "can": ["windows", "agent_tasks"]}), cooperative(true));
    assert_eq!(finished["outcome"], "done", "{finished}");
    let begun = host.of_type("begin");
    assert_eq!(begun.len(), 1);
    assert_eq!(
        (begun[0]["task"].as_str(), begun[0]["origin"].as_str()),
        (Some("focus the address bar"), Some("agent"))
    );
    assert_eq!(host.of_type("perform").len(), 1);
    assert!(!host.of_type("step").is_empty());
    // The agent hears the same.
    let result = agent.join().unwrap();
    let content = &result["structuredContent"];
    assert_eq!(content["state"], "done", "{result}");
    assert_eq!(content["summary"], "The address bar has the focus.", "{result}");
    assert_eq!(content["steps"], 2);
}

#[test]
fn a_task_from_another_agent_waits_for_the_apps_word_and_for_a_free_mac() {
    let (address, _seen) =
        serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "Nothing to do."}])))]);
    let (mut host, url, _directory) = engine_serving_agents(&address, json!(["windows", "agent_tasks"]), "");

    // The app is recording, say, and does not let the task begin. Nothing
    // is performed, and the agent is told why.
    let agent = {
        let url = url.clone();
        thread::spawn(move || agent_call(&url, "run_task", json!({"task": "tidy up", "wait_secs": 30})))
    };
    let begin = host.recv();
    assert_eq!(begin["type"], "begin", "{begin}");
    host.send(json!({"type": "reply", "id": begin["id"], "ok": false, "error": "A task is being recorded."}));
    let result = agent.join().unwrap();
    assert_eq!(result["structuredContent"]["state"], "failed", "{result}");
    assert_eq!(result["isError"], true);
    assert!(result["content"][0]["text"].as_str().unwrap().contains("A task is being recorded."), "{result}");
    assert!(host.of_type("capture").is_empty() && host.of_type("perform").is_empty());

    // While a task of the app's own runs, an agent's task is turned away.
    host.send(json!({"type": "run", "task": "look around"}));
    let capture = loop {
        let message = host.recv();
        if message["type"] == "capture" {
            break message;
        }
    };
    let busy = agent_call(&url, "run_task", json!({"task": "tidy up", "wait_secs": 30}));
    assert_eq!(busy["structuredContent"]["state"], "failed", "{busy}");
    assert!(busy["content"][0]["text"].as_str().unwrap().contains("busy with a task"), "{busy}");
    // The app's task goes on as if nothing had been asked.
    let mut reply = capture_reply();
    reply["type"] = json!("reply");
    reply["id"] = capture["id"].clone();
    host.send(reply);
    let finished =
        host.run_as(json!({"type": "hello", "can": ["windows", "agent_tasks"]}), cooperative(true));
    assert_eq!(
        (finished["outcome"].as_str(), finished["text"].as_str()),
        (Some("done"), Some("Nothing to do."))
    );
}

#[test]
fn an_agents_task_is_approved_and_stopped_in_the_app_like_one_of_its_own() {
    let (address, _seen) = serve(vec![
        (200, openai_batch(json!([{"action": "key", "keys": "cmd+return"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "The message was not sent."}]))),
        (200, openai_batch(json!([{"action": "key", "keys": "cmd+l"}]))),
    ]);
    let (mut host, url, _directory) = engine_serving_agents(&address, json!(["windows", "agent_tasks"]), "");
    let hello = || json!({"type": "hello", "can": ["windows", "agent_tasks"]});

    // What needs a yes is asked in the app. A no there holds for the agent.
    let agent = {
        let url = url.clone();
        thread::spawn(move || agent_call(&url, "run_task", json!({"task": "send it", "wait_secs": 30})))
    };
    let finished = host.run_as(hello(), cooperative(false));
    assert_eq!(host.of_type("confirm").len(), 1);
    assert!(host.of_type("perform").is_empty());
    assert!(finished["text"].as_str().unwrap().starts_with("Not achieved:"), "{finished}");
    let result = agent.join().unwrap();
    assert!(
        result["structuredContent"]["summary"].as_str().unwrap().starts_with("Not achieved:"),
        "{result}"
    );

    // Stop in the app ends the agent's task, and the agent is told where
    // it was stopped.
    let agent = {
        let url = url.clone();
        thread::spawn(move || agent_call(&url, "run_task", json!({"task": "focus the bar", "wait_secs": 30})))
    };
    let finished = host.run_as(hello(), |request, host| {
        if request["type"] == "perform" {
            host.send(json!({"type": "stop"}));
        }
        cooperative(true)(request, host)
    });
    assert_eq!(finished["outcome"], "stopped", "{finished}");
    let result = agent.join().unwrap();
    assert_eq!(result["structuredContent"]["state"], "stopped", "{result}");
    assert!(result["content"][0]["text"].as_str().unwrap().contains("at the Mac"), "{result}");
}

#[test]
fn other_agents_are_served_from_the_app_only_where_the_user_said_so() {
    // Not asked for: no word of it, and the first message after `ready` is
    // the answer to a task.
    let (address, _seen) = serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "ok"}])))]);
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.run("anything", cooperative(true));
    assert!(host.of_type("agents").is_empty());

    // Asked for with the approval gate off: not served, and the app is told.
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    std::fs::write(
        &config,
        "[agent]\nconfirm = \"never\"\n\n[mcp]\nin_app = true\nlisten = \"127.0.0.1:0\"\n",
    )
    .unwrap();
    let mut host = EngineHost::start_with(
        &["--base-url", &address, "--model", "fake", "--config", config.to_str().unwrap()],
        &[("CLAWDIVE_MCP_TOKEN", std::path::Path::new(MCP_TOKEN))],
    );
    assert_eq!(host.recv()["type"], "ready");
    let agents = host.recv();
    assert_eq!(
        (agents["type"].as_str(), agents["serving"].as_bool()),
        (Some("agents"), Some(false)),
        "{agents}"
    );
    assert!(agents["error"].as_str().unwrap().contains("confirm = \"never\""), "{agents}");

    // An app that cannot show such tasks is not given any.
    let (mut host, url, _directory) = engine_serving_agents(&address, json!(["windows"]), "");
    let refused = agent_call(&url, "run_task", json!({"task": "tidy up", "wait_secs": 30}));
    assert_eq!(refused["structuredContent"]["state"], "failed", "{refused}");
    assert!(refused["content"][0]["text"].as_str().unwrap().contains("cannot run tasks from other agents"));
    host.send(json!({"type": "stop"}));
}

#[test]
fn engine_asks_the_host_what_a_click_lands_on_if_the_host_can_say() {
    let script = || {
        serve(vec![
            (200, openai_batch(json!([{"action": "click", "x": 320, "y": 200}]))),
            (200, openai_batch(json!([{"action": "done", "summary": "Clicked."}]))),
        ])
    };
    let answering = |inspect: Value, approve: bool| {
        move |request: &Value, _: &mut EngineHost| match request["type"].as_str() {
            Some("capture") => capture_reply(),
            Some("inspect") => inspect.clone(),
            Some("confirm") => json!({"approved": approve}),
            _ => json!({"ok": true}),
        }
    };

    // A host that says it can tell. The model did not mark the click, the
    // host says it lands on a Send button, and the user says no.
    let (address, _seen) = script();
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": ["inspect", "windows"]}));
    let send_button = json!({"ok": true, "role": "AXButton", "label": "Send"});
    let finished = host.run("send it", answering(send_button.clone(), false));
    assert_eq!(finished["outcome"], "done");
    // Asked about the point the click would go to, in screen points.
    let inspects = host.of_type("inspect");
    assert_eq!(inspects.len(), 1);
    assert_eq!((inspects[0]["x"].as_u64(), inspects[0]["y"].as_u64()), (Some(641), Some(401)));
    let confirms = host.of_type("confirm");
    assert_eq!(confirms.len(), 1);
    assert_eq!(confirms[0]["action"], "click at (320, 200), on the button \"Send\"");
    assert_eq!(confirms[0]["reason"], "the button or link this presses sends, pays, deletes or publishes");
    assert!(host.of_type("perform").is_empty());

    // Approved, it runs.
    let (address, _seen) = script();
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": ["inspect", "windows"]}));
    host.run("send it", answering(send_button.clone(), true));
    assert_eq!(host.of_type("confirm").len(), 1);
    assert_eq!(host.of_type("perform").len(), 1);

    // A host that has not said it can tell is not asked, so that a host
    // written before this request existed is not left waiting. The click
    // then runs as it always did.
    let (address, _seen) = script();
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.run("send it", answering(send_button, false));
    assert!(host.of_type("inspect").is_empty());
    assert!(host.of_type("confirm").is_empty());
    assert_eq!(host.of_type("perform").len(), 1);

    // Nothing the host can name, or an ordinary button: no question.
    for reply in [
        json!({"ok": false, "error": "nothing there"}),
        json!({"ok": true, "role": "AXButton", "label": "Cancel"}),
        json!({"ok": true, "role": "AXTextArea", "label": "Send"}),
    ] {
        let (address, _seen) = script();
        let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
        assert_eq!(host.recv()["type"], "ready");
        host.send(json!({"type": "hello", "can": ["inspect", "windows"]}));
        host.run("click it", answering(reply.clone(), false));
        assert_eq!(host.of_type("inspect").len(), 1, "{reply}");
        assert!(host.of_type("confirm").is_empty(), "{reply}");
        assert_eq!(host.of_type("perform").len(), 1, "{reply}");
    }
}

/// The first image in a request to the model, decoded.
fn image_sent(body: &Value) -> image::RgbImage {
    use base64::Engine;
    fn find(value: &Value) -> Option<&str> {
        match value {
            Value::String(text) => text.strip_prefix("data:image/jpeg;base64,"),
            Value::Array(items) => items.iter().find_map(find),
            Value::Object(fields) => fields.values().find_map(find),
            _ => None,
        }
    }
    let encoded = find(body).expect("the request carries no image");
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).unwrap();
    image::load_from_memory(&bytes).unwrap().to_rgb8()
}

#[test]
fn engine_blanks_private_windows_and_secrets_before_the_model_sees_the_screen() {
    let (address, seen) = serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "Looked."}])))]);
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": ["windows", "read_text"]}));
    // The screen is 1280x800 points and the capture half that in pixels. A
    // password manager's window is on it, and a line with a token.
    host.windows = json!([
        {"app": "Finder", "x": 0, "y": 0, "w": 300, "h": 800, "layer": 0, "covers": true},
        {"app": "1Password", "x": 640.5, "y": 400, "w": 400, "h": 200, "layer": 0, "covers": true},
    ]);
    let finished = host.run("look", |request, _| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        Some("read_text") => json!({"ok": true, "lines": [
            {"text": "Welcome", "x": 400, "y": 40, "w": 200, "h": 30},
            {"text": "token: ghp_abcdefghijklmnopqrstuvwxyz0123456789", "x": 400, "y": 100, "w": 400, "h": 40},
        ]}),
        _ => json!({"ok": true}),
    });
    assert_eq!(finished["outcome"], "done");

    // The host was told which apps to leave out of the capture itself.
    let captures = host.of_type("capture");
    let without: Vec<&str> =
        captures[0]["without_apps"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(without.contains(&"1Password") && without.contains(&"Keychain Access"), "{without:?}");
    // The windows are listed twice: once at the start, for which browser
    // the task is to use, and once for the screenshot.
    assert_eq!(host.of_type("windows").len(), 2);
    assert_eq!(host.of_type("read_text").len(), 1);

    // What reached the model server: black where the window and the token
    // are, untouched elsewhere.
    let request = seen.try_iter().next().unwrap();
    let image = image_sent(&request.body);
    assert_eq!((image.width(), image.height()), (640, 400));
    let black = |x: u32, y: u32| image.get_pixel(x, y).0.iter().all(|channel| *channel < 24);
    assert!(black(420, 250) && black(321, 201) && black(519, 299), "the private window");
    assert!(black(300, 60) && black(201, 51) && black(399, 69), "the line with the token");
    assert!(!black(100, 100) && !black(300, 30) && !black(600, 350) && !black(310, 250));
    assert!(request.body.to_string().contains("Black rectangles in this screenshot"));
    // The user is told what was kept back.
    let infos: Vec<&str> = host.of_type("info").iter().filter_map(|m| m["text"].as_str()).collect();
    assert!(
        infos.iter().any(|text| text.contains("the windows of 1Password") && text.contains("1 GitHub token")),
        "{infos:?}"
    );

    // A host that cannot say where the windows are gets no task done while
    // apps are private: no screenshot goes to the model.
    let (address, seen) = serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "Looked."}])))]);
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": []}));
    let finished = host.run("look", cooperative(true));
    assert_eq!(finished["outcome"], "failed");
    assert!(finished["text"].as_str().unwrap().contains("private apps"), "{finished}");
    assert!(seen.try_iter().next().is_none());

    // A window the host describes without a size makes its list unusable.
    let (address, seen) = serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "Looked."}])))]);
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.windows = json!([{"app": "1Password", "x": 0, "y": 0}]);
    let finished = host.run("look", cooperative(true));
    assert_eq!(finished["outcome"], "failed");
    assert!(seen.try_iter().next().is_none());
}

#[test]
fn engine_turns_a_final_line_break_in_pasted_text_into_return() {
    // An address and a line break, which needs no approval: pasted, the
    // break would be dropped by the address bar and nothing would load.
    let (address, _seen) = serve(vec![
        (200, openai_batch(json!([{"action": "type", "text": "https://example.com/feed\n"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Loaded."}]))),
    ]);
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    let finished = host.run("load the feed", cooperative(true));
    assert_eq!(finished["outcome"], "done");
    let actions: Vec<Value> = host.of_type("perform").iter().map(|m| m["action"].clone()).collect();
    assert_eq!(
        actions,
        vec![
            json!({"action": "type", "text": "https://example.com/feed", "method": "paste"}),
            json!({"action": "key", "keys": "return", "modifiers": [], "key": {"named": "return", "mac_key_code": 36}}),
        ]
    );
    // The user was shown one step, the one the model asked for.
    let steps: Vec<&str> = host.of_type("step").iter().map(|m| m["action"].as_str().unwrap()).collect();
    assert_eq!(steps, vec!["type \"https://example.com/feed\\n\"", "done"]);
}

#[test]
fn engine_says_why_the_screen_could_not_be_checked() {
    // A host that reads text and fails: no screenshot goes out, and the
    // person is told what the host said, not only that something failed.
    let (address, seen) = serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "Looked."}])))]);
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": ["windows", "read_text"]}));
    let finished = host.run("look", |request, _| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        Some("read_text") => json!({"ok": false, "error": "the text could not be read: out of memory"}),
        _ => json!({"ok": true}),
    });
    assert_eq!(finished["outcome"], "failed");
    let text = finished["text"].as_str().unwrap();
    assert!(text.contains("could not be checked for secrets"), "{text}");
    assert!(text.contains("the text could not be read: out of memory"), "{text}");
    assert!(seen.try_iter().next().is_none());

    // The same for a window list the host fails to give: the reason is
    // passed on before the task ends.
    let (address, seen) = serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "Looked."}])))]);
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.windows = Value::Null;
    let finished = host.run("look", cooperative(true));
    assert_eq!(finished["outcome"], "failed");
    let infos: Vec<&str> = host.of_type("info").iter().filter_map(|m| m["text"].as_str()).collect();
    assert!(
        infos
            .iter()
            .any(|text| text.contains("the list of windows could not be read") && text.contains("has no")),
        "{infos:?}"
    );
    assert!(seen.try_iter().next().is_none());
}

#[test]
fn engine_asks_before_return_presses_a_button_the_host_says_deletes() {
    // A dialog is up whose default button is "Delete". The model presses
    // Return. The host says what Return would press, and the user is asked.
    let replies = || {
        vec![
            (200, openai_batch(json!([{"action": "key", "keys": "return"}]))),
            (200, openai_batch(json!([{"action": "done", "summary": "Left alone."}]))),
        ]
    };
    let (address, _seen) = serve(replies());
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": ["windows", "focus"]}));
    host.run("tidy up", |request, _| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        Some("focus") => json!({
            "ok": true, "secure": false, "role": "AXTextField",
            "focused": {"role": "AXTextField", "label": "Name"},
            "default_button": {"role": "AXButton", "label": "Delete"},
        }),
        Some("confirm") => json!({"approved": false}),
        _ => json!({"ok": true}),
    });
    let asked = host.of_type("confirm");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["action"], "press return, which presses the button \"Delete\"");
    assert_eq!(asked[0]["reason"], "the button or link this presses sends, pays, deletes or publishes");
    assert!(host.of_type("perform").is_empty());

    // A host from before this was asked for says only whether the field
    // is a password field. Return is then pressed as before.
    let (address, _seen) = serve(replies());
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": ["windows", "focus"]}));
    host.run("tidy up", |request, _| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        Some("focus") => json!({"ok": true, "secure": false, "role": "AXTextField"}),
        _ => json!({"ok": true}),
    });
    assert!(host.of_type("confirm").is_empty());
    assert_eq!(host.of_type("perform").len(), 1);
}

#[test]
fn engine_asks_the_host_about_password_fields_and_yields_to_the_user() {
    // The host can say where the keyboard's focus is. It is in a password
    // field, so nothing is typed and the model is told why.
    let (address, seen) = serve(vec![
        (200, openai_batch(json!([{"action": "type", "text": "hunter2"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Left to the user."}]))),
    ]);
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": ["windows", "focus"]}));
    let finished = host.run("log in", |request, _| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        Some("focus") => json!({"ok": true, "secure": true, "role": "AXTextField"}),
        _ => json!({"ok": true}),
    });
    assert_eq!(finished["outcome"], "done");
    assert_eq!(host.of_type("focus").len(), 1);
    assert!(host.of_type("perform").is_empty());
    let requests: Vec<Seen> = seen.try_iter().collect();
    assert!(requests[1].body.to_string().contains("ClawDive does not type into those"));

    // The host reports that the user took the mouse after the first
    // action. The second is held back and the model looks again.
    let (address, seen) = serve(vec![
        (200, openai_batch(json!([{"action": "key", "keys": "cmd+n"}]))),
        (200, openai_batch(json!([{"action": "key", "keys": "cmd+a"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Stopped there."}]))),
    ]);
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[model]\nprovider = \"openai\"\nbase_url = \"{address}\"\nmodel = \"fake\"\n\n\
             [agent]\nresume_after_secs = 0\n"
        ),
    )
    .unwrap();
    let mut host = EngineHost::start(&["--config", config.to_str().unwrap()]);
    assert_eq!(host.recv()["type"], "ready");
    let finished = host.run("make a note", |request, host| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        Some("perform") => {
            host.send(json!({"type": "user_input"}));
            json!({"ok": true})
        }
        _ => json!({"ok": true}),
    });
    assert_eq!(finished["outcome"], "done");
    assert_eq!(host.of_type("perform").len(), 1);
    let infos: Vec<&str> = host.of_type("info").iter().filter_map(|m| m["text"].as_str()).collect();
    assert!(
        infos.iter().any(|text| text.starts_with("paused: you are using the mouse or keyboard")),
        "{infos:?}"
    );
    let requests: Vec<Seen> = seen.try_iter().collect();
    assert!(requests[2].body.to_string().contains("the user used the mouse or keyboard themselves"));
}

#[test]
fn engine_works_from_the_window_outline_when_the_host_can_read_one() {
    let tree = || {
        json!({"ok": true, "app": "Notes", "window": "Groceries", "elements": [
            {"depth": 0, "role": "AXButton", "label": "Save", "x": 100, "y": 200, "w": 80, "h": 20},
            {"depth": 0, "role": "AXTextField", "label": "Title", "value": "Groceries",
             "x": 100, "y": 240, "w": 300, "h": 20},
            {"depth": 0, "role": "AXSecureTextField", "label": "Password", "value": "hunter2",
             "secure": true, "x": 100, "y": 280, "w": 300, "h": 20},
        ]})
    };

    // The host can describe the window in front. The model is sent that in
    // words and no picture, and clicks a button by its name in the outline.
    let (address, seen) = serve(vec![
        (200, openai_batch(json!([{"action": "click", "ref": "e1"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Saved."}]))),
    ]);
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": ["windows", "tree"]}));
    let finished = host.run("save the note", |request, _| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        Some("tree") => tree(),
        _ => json!({"ok": true}),
    });
    assert_eq!(finished["outcome"], "done", "{finished}");
    assert!(!host.of_type("tree").is_empty());
    // The click went to the middle of the button named.
    let performed = host.of_type("perform");
    assert_eq!(performed.len(), 1);
    assert_eq!(performed[0]["action"]["action"], "click");
    assert_eq!(performed[0]["action"]["x"], 140);
    assert_eq!(performed[0]["action"]["y"], 210);
    let requests: Vec<Seen> = seen.try_iter().collect();
    for request in &requests {
        let body = request.body.to_string();
        assert!(!body.contains("image_url"), "{body}");
        // What a field that hides its text holds is not passed on.
        assert!(!body.contains("hunter2"), "{body}");
    }
    let first = requests[0].body.to_string();
    assert!(first.contains(r#"[e1] button \"Save\""#), "{first}");
    assert!(first.contains(r#"field \"Title\" = \"Groceries\""#), "{first}");

    // A host that has not said it can read an outline is not asked for one,
    // and the model gets a screenshot.
    let (address, seen) =
        serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "Nothing to do."}])))]);
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    let finished = host.run("save the note", |request, _| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        Some("tree") => tree(),
        _ => json!({"ok": true}),
    });
    assert_eq!(finished["outcome"], "done", "{finished}");
    assert!(host.of_type("tree").is_empty());
    let requests: Vec<Seen> = seen.try_iter().collect();
    assert!(requests[0].body.to_string().contains("image_url"));
}

#[test]
fn engine_has_a_model_on_this_machine_read_the_screen_before_it_is_sent() {
    // The guard is a second server. It is given the text on the screen by
    // app, and calls what Messages shows private.
    let verdict = json!({"answers": [
        {"section": 1, "private": true, "why": "a personal chat"},
        {"section": 2, "private": false, "why": ""},
    ]})
    .to_string();
    let (guard, read) = serve(vec![(
        200,
        json!({"choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": verdict}}]}),
    )]);
    let (address, seen) = serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "Looked."}])))]);
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    // Both servers are on this machine, where nothing would be checked:
    // `always` has it checked all the same.
    std::fs::write(
        &config,
        format!(
            "[model]\nprovider = \"openai\"\nbase_url = \"{address}\"\nmodel = \"fake\"\n\n\
             [models.guard]\nprovider = \"openai\"\nbase_url = \"{guard}\"\nmodel = \"small\"\n\n\
             [privacy.guard]\nalways = true\n\n[approval]\naudit_log = \"off\"\n"
        ),
    )
    .unwrap();
    let mut host = EngineHost::start(&["--config", config.to_str().unwrap()]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": ["windows", "read_text"]}));
    host.windows = json!([
        {"app": "Messages", "x": 0, "y": 0, "w": 600, "h": 800, "layer": 0, "covers": true},
        {"app": "Safari", "x": 600, "y": 0, "w": 680, "h": 800, "layer": 0, "covers": true},
    ]);
    let finished = host.run("look", |request, _| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        Some("read_text") => json!({"ok": true, "lines": [
            {"text": "Mum: the biopsy came back", "x": 100, "y": 200, "w": 300, "h": 30},
            {"text": "Weather for Bern", "x": 800, "y": 200, "w": 300, "h": 30},
        ]}),
        // The user says no.
        Some("confirm") => json!({"ok": true, "approved": false}),
        _ => json!({"ok": true}),
    });
    assert_eq!(finished["outcome"], "done", "{finished}");

    // The guard was sent words, and nothing else.
    let read = read.try_iter().next().unwrap().body;
    let text = read.to_string();
    assert!(text.contains("=== Section 1: Messages ===\\nMum: the biopsy came back"), "{text}");
    assert!(text.contains("=== Section 2: Safari ===\\nWeather for Bern"), "{text}");
    assert!(!text.contains("image_url") && read.get("tools").is_none(), "{text}");
    // The user was asked before anything left.
    let asked = host.of_type("confirm");
    assert_eq!(asked.len(), 1);
    let action = asked[0]["action"].as_str().unwrap();
    assert!(
        action.starts_with(
            "send what Messages shows on the screen, which the privacy check calls private (a personal chat), to "
        ),
        "{action}"
    );
    assert_eq!(asked[0]["reason"], "the privacy check on this Mac did not clear what would be sent");
    // After the no, what reached the model has Messages blanked and Safari not.
    let request = seen.try_iter().next().unwrap();
    let image = image_sent(&request.body);
    let black = |x: u32, y: u32| image.get_pixel(x, y).0.iter().all(|channel| *channel < 24);
    assert!(black(100, 100) && black(290, 390) && !black(400, 100));
    assert!(!request.body.to_string().contains("biopsy"));
    let infos: Vec<&str> = host.of_type("info").iter().filter_map(|m| m["text"].as_str()).collect();
    assert!(infos.iter().any(|text| text.starts_with("kept on this Mac: what Messages shows")), "{infos:?}");
}

#[test]
fn engine_checks_the_result_of_a_task_the_host_says_nobody_watches() {
    let verdict =
        json!({"verdict": "unclear", "missing": "Nothing shows that the note was saved."}).to_string();
    let replies = || {
        vec![
            (200, openai_batch(json!([{"action": "done", "summary": "Saved the note."}]))),
            (
                200,
                json!({"choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": verdict}}]}),
            ),
        ]
    };
    // A scheduled task: the host says that nobody is watching.
    let (address, seen) = serve(replies());
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    let finished =
        host.run_as(json!({"type": "run", "task": "save the note", "unwatched": true}), |request, _| {
            match request["type"].as_str() {
                Some("capture") => capture_reply(),
                _ => json!({"ok": true}),
            }
        });
    assert_eq!(finished["outcome"], "done", "{finished}");
    assert_eq!(finished["text"], "Saved the note.");
    assert_eq!(finished["check"]["verdict"], "unclear");
    assert_eq!(finished["check"]["note"], "Nothing shows that the note was saved.");
    assert_eq!(seen.try_iter().count(), 2);
    let infos: Vec<&str> = host.of_type("info").iter().filter_map(|m| m["text"].as_str()).collect();
    assert!(infos.iter().any(|text| text.contains("it could not tell")), "{infos:?}");

    // A task the user started at the Mac is not checked.
    let (address, seen) = serve(replies());
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    let finished = host.run("save the note", |request, _| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        _ => json!({"ok": true}),
    });
    assert_eq!(finished["outcome"], "done");
    assert_eq!(finished["check"], Value::Null);
    assert_eq!(seen.try_iter().count(), 1);
}

#[test]
fn engine_records_a_task_from_the_app_and_names_the_record_when_it_ends() {
    let (address, _seen) =
        serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "Looked."}])))]);
    let folder = tempfile::tempdir().unwrap();
    let kept = folder.path().join("record");
    let mut host = EngineHost::start_with(
        &["--base-url", &address, "--model", "fake"],
        &[("CLAWDIVE_RECORD", kept.as_path())],
    );
    assert_eq!(host.recv()["type"], "ready");
    let finished = host.run("look", |request, _| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        _ => json!({"ok": true}),
    });
    assert_eq!(finished["outcome"], "done");
    let trace = finished["record"].as_str().unwrap();
    let listed = clawdive::record::tasks(&kept).unwrap();
    assert_eq!((listed[0].trace.as_str(), listed[0].origin.as_str()), (trace, "app"));
    assert_eq!(listed[0].outcome.as_deref(), Some("done"));
    assert!(clawdive::record::check(&kept, None).unwrap().intact());
}

#[test]
fn engine_stops_between_actions_when_the_host_says_stop() {
    let (address, _seen) = serve(vec![(
        200,
        openai_batch(json!([
            {"action": "key", "keys": "cmd+a"},
            {"action": "key", "keys": "cmd+c"},
            {"action": "key", "keys": "cmd+v"}
        ])),
    )]);
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    let finished = host.run("copy it", |request, host| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        Some("perform") => {
            // The user hits stop while the first action is running.
            host.send(json!({"type": "stop"}));
            json!({"ok": true})
        }
        _ => json!({"ok": true}),
    });
    assert_eq!(finished["outcome"], "stopped");
    assert_eq!(finished["text"], "stopped by the user");
    assert_eq!(host.of_type("perform").len(), 1);
}

#[test]
fn engine_passes_host_failures_and_answers_back_to_the_model() {
    let (address, seen) = serve(vec![
        (200, openai_batch(json!([{"action": "open_app", "app": "Nope"}]))),
        (200, openai_batch(json!([{"action": "ask", "question": "Which colour?"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "ok"}]))),
    ]);
    let (_kept, config) = nothing_listed_is_asked_about();
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake", "--config", &config]);
    assert_eq!(host.recv()["type"], "ready");
    let finished = host.run("try", |request, _| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        Some("perform") => json!({"ok": false, "error": "no application named Nope"}),
        Some("ask") => json!({"answer": "blue"}),
        _ => json!({"ok": true}),
    });
    assert_eq!(finished["outcome"], "done");
    assert_eq!(host.of_type("ask")[0]["question"], "Which colour?");
    let requests: Vec<Seen> = seen.try_iter().collect();
    assert!(requests[1].body.to_string().contains("The action failed: no application named Nope"));
    assert!(requests[2].body.to_string().contains("The user answered: blue"));
}

#[test]
fn engine_fails_the_task_when_the_host_cannot_capture() {
    let (address, _seen) = serve(vec![]);
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    let finished =
        host.run("anything", |_, _| json!({"ok": false, "error": "Screen Recording is not granted"}));
    assert_eq!(finished["outcome"], "failed");
    assert!(finished["text"].as_str().unwrap().contains("Screen Recording is not granted"));
    assert_eq!(finished["usage"]["calls"], 0);
}

#[test]
fn engine_reports_a_bad_configuration_as_a_fatal_line() {
    let output = clawdive().arg("engine").stdin(std::process::Stdio::null()).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let line: Value = serde_json::from_slice(&output.stdout).expect("one JSON line");
    assert_eq!(line["type"], "fatal");
    assert!(line["error"].as_str().unwrap().contains("no model server configured"));
}

#[test]
fn engine_exits_when_the_host_closes_the_connection() {
    let (address, _seen) = serve(vec![]);
    let mut child = clawdive()
        .args(["engine", "--base-url", &address, "--model", "fake"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdin.take());
    let status = child.wait().unwrap();
    assert!(status.success());
}

// ---------------------------------------------------------------------------
// Remote approval through ntfy.
// ---------------------------------------------------------------------------

use clawdive::approval::{ApprovalUi, Ntfy, SideChannel};
use clawdive::config::{ApprovalConfig, AskWhere, Detail, NtfyConfig};
use clawdive::ui::{PendingConfirm, Report, Ui};
use clawdive_core::action::{Action, Step};
use clawdive_core::policy::Reason;
use std::sync::{Arc, Mutex};

/// What the person holding the phone does.
#[derive(Clone, Copy)]
enum Phone {
    Allow,
    Deny,
    /// Never taps anything.
    Silent,
    /// An answer arrives with a code that is not this question's.
    WrongCode,
    /// Taps Allow, but only after the reply topic has been listened to this
    /// many times.
    AllowAfterPolls(usize),
    /// A reply with the right code that the server took in long after the
    /// question ran out, and delivers now.
    AllowTooLate,
}

const TOPIC: &str = "clawdive-test-0123456789abcdef";

/// A stand-in ntfy server with a scripted phone behind it.
struct FakeNtfy {
    address: String,
    /// Every message published, in order.
    published: Arc<Mutex<Vec<Value>>>,
    /// The `authorization` header of every request, in order.
    authorizations: Arc<Mutex<Vec<Option<String>>>>,
    /// The query string of every check of the reply topic.
    polls: Arc<Mutex<Vec<String>>>,
}

impl FakeNtfy {
    fn start(phone: Phone) -> FakeNtfy {
        let server = tiny_http::Server::http("127.0.0.1:0").expect("binding a local port");
        let address = format!("http://{}", server.server_addr().to_ip().expect("an IP address"));
        let published = Arc::new(Mutex::new(Vec::new()));
        let authorizations = Arc::new(Mutex::new(Vec::new()));
        let polls = Arc::new(Mutex::new(Vec::new()));
        let (published_in, authorizations_in, polls_in) =
            (published.clone(), authorizations.clone(), polls.clone());
        thread::spawn(move || {
            // The code of the question that is open, taken from its buttons.
            let mut code = String::new();
            while let Ok(Some(mut request)) = server.recv_timeout(Duration::from_secs(30)) {
                let authorization = request
                    .headers()
                    .iter()
                    .find(|header| header.field.equiv("authorization"))
                    .map(|header| header.value.to_string());
                authorizations_in.lock().unwrap().push(authorization);
                let url = request.url().to_string();
                let reply = if *request.method() == tiny_http::Method::Post && url == "/" {
                    let mut text = String::new();
                    let _ = request.as_reader().read_to_string(&mut text);
                    let message: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                    if let Some(body) = message.pointer("/actions/0/body").and_then(Value::as_str) {
                        code = body.trim_start_matches("allow ").to_string();
                    }
                    published_in.lock().unwrap().push(message);
                    json!({"id": "m1", "time": 1_700_000_000, "event": "message"}).to_string()
                } else if url.starts_with(&format!("/{TOPIC}-reply/json")) {
                    let mut polls = polls_in.lock().unwrap();
                    polls.push(url.clone());
                    // As ntfy sends a reply: with its own id and the second
                    // it took it in, one after the question.
                    let stamped = |text: String, time: i64| {
                        json!({"id": "reply7", "time": time, "event": "message", "message": text}).to_string()
                            + "\n"
                    };
                    let answer = |text: String| stamped(text, 1_700_000_001);
                    match phone {
                        Phone::AllowTooLate => stamped(format!("allow {code}"), 1_700_090_000),
                        Phone::Allow => answer(format!("allow {code}")),
                        Phone::Deny => answer(format!("deny {code}")),
                        Phone::Silent => String::new(),
                        Phone::WrongCode => answer("allow 00000000000000000000000000000000".to_string()),
                        Phone::AllowAfterPolls(count) if polls.len() > count => {
                            answer(format!("allow {code}"))
                        }
                        Phone::AllowAfterPolls(_) => String::new(),
                    }
                } else {
                    let _ =
                        request.respond(tiny_http::Response::from_string("not found").with_status_code(404));
                    continue;
                };
                let _ = request.respond(tiny_http::Response::from_string(reply));
            }
        });
        FakeNtfy { address, published, authorizations, polls }
    }

    fn config(&self, ask: AskWhere, timeout_secs: u64) -> ApprovalConfig {
        ApprovalConfig {
            ask,
            timeout_secs,
            ntfy: NtfyConfig { server: self.address.clone(), topic: TOPIC.into(), ..NtfyConfig::default() },
            audit_log: "off".into(),
        }
    }

    fn published(&self) -> Vec<Value> {
        self.published.lock().unwrap().clone()
    }
}

/// What the screen's prompt does when it is raced against the phone.
#[derive(Clone, Copy, PartialEq)]
enum Screen {
    /// Cannot be raced at all (like a prompt that reads the terminal).
    Blocking(bool),
    /// Can be raced, and the user at the Mac answers at once.
    Answers(bool),
    /// Can be raced, and nobody is at the Mac.
    NobodyThere,
}

struct ScreenUi {
    screen: Screen,
    infos: Vec<String>,
    blocking_confirms: usize,
    cancelled: Arc<Mutex<bool>>,
}

impl ScreenUi {
    fn new(screen: Screen) -> ScreenUi {
        ScreenUi { screen, infos: Vec::new(), blocking_confirms: 0, cancelled: Arc::new(Mutex::new(false)) }
    }
}

struct ScreenPrompt {
    answer: Option<bool>,
    cancelled: Arc<Mutex<bool>>,
}

impl PendingConfirm for ScreenPrompt {
    fn poll(&mut self, wait: Duration) -> Option<bool> {
        if self.answer.is_none() {
            thread::sleep(wait.min(Duration::from_millis(20)));
        }
        self.answer
    }

    fn cancel(&mut self) {
        *self.cancelled.lock().unwrap() = true;
    }
}

impl Ui for ScreenUi {
    fn confirm(&mut self, _: &Step, _: Reason) -> bool {
        self.blocking_confirms += 1;
        matches!(self.screen, Screen::Blocking(true) | Screen::Answers(true))
    }

    fn ask(&mut self, _: &str) -> Option<String> {
        None
    }

    fn report(&mut self, report: &Report) {
        if let Report::Info(text) = report {
            self.infos.push(text.clone());
        }
    }

    fn begin_confirm<'a>(&'a mut self, _: &Step, _: Reason) -> Option<Box<dyn PendingConfirm + 'a>> {
        let answer = match self.screen {
            Screen::Blocking(_) => return None,
            Screen::Answers(answer) => Some(answer),
            Screen::NobodyThere => None,
        };
        Some(Box::new(ScreenPrompt { answer, cancelled: self.cancelled.clone() }))
    }
}

fn send_step() -> Step {
    Step {
        action: Action::Type { text: "the launch codes".into() },
        declared_consequential: true,
        note: Some("Reply to Sam".into()),
        lands_on: None,
        off_site: None,
        off_app: None,
        caution: None,
    }
}

/// Puts one approval question through `ApprovalUi` and returns the answer.
fn approve(ntfy: &FakeNtfy, config: &ApprovalConfig, screen: &mut ScreenUi) -> bool {
    let fast = Ntfy::new(&config.ntfy).unwrap().with_reconnect_delay(Duration::from_millis(20));
    let mut ui = ApprovalUi::new(screen, config, "answer Sam").unwrap().with_ntfy(fast);
    let _ = ntfy;
    ui.confirm(&send_step(), Reason::DeclaredByModel)
}

#[test]
fn phone_allows_an_action() {
    let ntfy = FakeNtfy::start(Phone::Allow);
    let mut screen = ScreenUi::new(Screen::Blocking(false));
    assert!(approve(&ntfy, &ntfy.config(AskWhere::Remote, 5), &mut screen));
    // The screen was not asked: the Mac may have none.
    assert_eq!(screen.blocking_confirms, 0);
    assert!(screen.infos.iter().any(|info| info == "allowed from your phone"), "{:?}", screen.infos);

    // The question, and then how it ended.
    let published = ntfy.published();
    assert_eq!(published.len(), 2, "{published:?}");
    let question = &published[0];
    assert_eq!(question["topic"], TOPIC);
    assert_eq!(question["title"], "ClawDive asks: type \"the launch codes\"");
    assert_eq!(question["priority"], 4);
    let text = question["message"].as_str().unwrap();
    // What is to be done, what a yes does, why it is asked, what it is
    // for, which task, and for how long the question stands.
    assert!(text.starts_with("type \"the launch codes\"\n\nIf you allow: this action runs."), "{text}");
    assert!(text.contains("\nAsked because the model marked this action as consequential."), "{text}");
    assert!(text.contains("\nThe model says: Reply to Sam"), "{text}");
    assert!(text.contains("\n\nTask: answer Sam\n"), "{text}");
    assert!(text.contains("\n\nYou can answer for 5 s, until "), "{text}");
    assert!(text.ends_with("Each button works once. No answer declines."), "{text}");
    // The end takes the question's place where the phone's app can do
    // that, by its sequence; it has no buttons, and does not ring.
    let outcome = &published[1];
    assert_eq!(outcome["title"], "Allowed from your phone");
    assert_eq!(outcome["sequence_id"], question["sequence_id"]);
    assert!(question["sequence_id"].as_str().unwrap().starts_with("clawdive-"));
    assert!(outcome.get("actions").is_none());
    assert_eq!(outcome["priority"], 2);
    assert!(outcome["message"]
        .as_str()
        .unwrap()
        .contains("The buttons of the question do nothing any more."));

    // Two buttons that post this question's code to the reply topic.
    let actions = question["actions"].as_array().unwrap();
    assert_eq!(actions.len(), 2);
    let allow = actions[0]["body"].as_str().unwrap();
    let deny = actions[1]["body"].as_str().unwrap();
    let code = allow.strip_prefix("allow ").unwrap();
    assert_eq!(code.len(), 32);
    assert_eq!(deny, format!("deny {code}"));
    for action in actions {
        assert_eq!(action["action"], "http");
        assert_eq!(action["method"], "POST");
        assert_eq!(action["url"], format!("{}/{TOPIC}-reply", ntfy.address));
        assert!(action.get("headers").is_none());
    }
    // Replies are read from just before the question was accepted.
    let listened = ntfy.polls.lock().unwrap()[0].clone();
    assert!(listened.ends_with("/json?since=1699999998"), "{listened}");
}

#[test]
fn phone_denies_an_action() {
    let ntfy = FakeNtfy::start(Phone::Deny);
    let mut screen = ScreenUi::new(Screen::Blocking(true));
    assert!(!approve(&ntfy, &ntfy.config(AskWhere::Remote, 5), &mut screen));
    assert!(screen.infos.iter().any(|info| info == "declined from your phone"));
}

#[test]
fn no_answer_or_a_wrong_code_declines() {
    for phone in [Phone::Silent, Phone::WrongCode] {
        let ntfy = FakeNtfy::start(phone);
        let mut screen = ScreenUi::new(Screen::Blocking(true));
        assert!(!approve(&ntfy, &ntfy.config(AskWhere::Remote, 1), &mut screen));
        assert!(screen.infos.iter().any(|info| info.contains("no answer in time")), "{:?}", screen.infos);
        // It kept listening until the time ran out.
        assert!(ntfy.polls.lock().unwrap().len() > 3);
        // And the phone is told that the question is over.
        let published = ntfy.published();
        assert_eq!(published.len(), 2, "{published:?}");
        assert_eq!(published[1]["title"], "Expired and declined: nobody answered in 1 s");
        assert_eq!(published[1]["sequence_id"], published[0]["sequence_id"]);
    }
}

#[test]
fn a_reply_the_server_took_in_after_the_question_ran_out_does_not_count() {
    // The code is right. The server's own stamp on the reply is a day
    // after the question: a reply held back and delivered late, or one
    // replayed. It is not an answer.
    let ntfy = FakeNtfy::start(Phone::AllowTooLate);
    let mut screen = ScreenUi::new(Screen::Blocking(true));
    assert!(!approve(&ntfy, &ntfy.config(AskWhere::Remote, 1), &mut screen));
    assert!(screen.infos.iter().any(|info| info.contains("no answer in time")), "{:?}", screen.infos);
    assert!(!screen.infos.iter().any(|info| info.contains("from your phone")), "{:?}", screen.infos);
}

#[test]
fn a_prompt_on_the_phone_says_which_task_and_which_step_it_belongs_to() {
    use clawdive::approval::Origin;
    use clawdive::ui::{Context, Report};
    let ntfy = FakeNtfy::start(Phone::Deny);
    let config = ntfy.config(AskWhere::Remote, 300);
    let mut screen = ScreenUi::new(Screen::Blocking(true));
    let fast = Ntfy::new(&config.ntfy).unwrap().with_reconnect_delay(Duration::from_millis(20));
    let mut ui = ApprovalUi::new(&mut screen, &config, "weekly report")
        .unwrap()
        .with_ntfy(fast)
        .with_origin(Origin::Schedule);
    // What the agent tells its interface as a saved task runs.
    ui.context(&Context::SavedTask { name: "Weekly report".into(), steps: 4 });
    ui.context(&Context::SavedSteps { from: 3, to: 3, about: "Send the mail to the team".into() });
    ui.report(&Report::Step { number: 7, max: 40, note: None, action: "type".into() });
    assert!(!ui.confirm(&send_step(), Reason::EveryAction));
    drop(ui);
    let text = ntfy.published()[0]["message"].as_str().unwrap().to_string();
    assert!(
        text.contains(
            "Task: \"Weekly report\", a saved task of 4 steps, started by its schedule, with nobody at the \
             Mac asking for it now.\nIt is at step 3: Send the mail to the team\nStep 7 of at most 40 in this \
             run."
        ),
        "{text}"
    );
    assert!(
        text.contains("If you allow: this one action runs. The next one is asked about again."),
        "{text}"
    );
    assert!(text.contains("You can answer for 5 min, until "), "{text}");

    // With little detail asked for, nothing of the task or the action
    // goes through the server: what kind of action, what kind of task.
    let ntfy = FakeNtfy::start(Phone::Deny);
    let mut config = ntfy.config(AskWhere::Remote, 300);
    config.ntfy.detail = clawdive::config::Detail::Minimal;
    let mut screen = ScreenUi::new(Screen::Blocking(true));
    let fast = Ntfy::new(&config.ntfy).unwrap().with_reconnect_delay(Duration::from_millis(20));
    let mut ui = ApprovalUi::new(&mut screen, &config, "weekly report")
        .unwrap()
        .with_ntfy(fast)
        .with_origin(Origin::Agent("OpenClaw 2026.12.4".into()));
    ui.context(&Context::SavedTask { name: "Weekly report".into(), steps: 4 });
    assert!(!ui.confirm(&send_step(), Reason::EveryAction));
    drop(ui);
    let published = ntfy.published();
    let all = published.iter().map(Value::to_string).collect::<String>();
    for kept in ["launch codes", "Weekly report", "Reply to Sam", "weekly report"] {
        assert!(!all.contains(kept), "{kept} went through the server: {all}");
    }
    assert_eq!(published[0]["title"], "ClawDive asks: allow typing text?");
    let text = published[0]["message"].as_str().unwrap();
    assert!(
        text.contains(
            "Task: a saved task, handed over by another agent, which calls itself \"OpenClaw 2026.12.4\"."
        ),
        "{text}"
    );
    assert_eq!(published[1]["message"].as_str().unwrap().lines().next(), Some("typing text"));
}

#[test]
fn a_question_reads_well_on_a_phone_and_does_not_arrive_with_the_last_answer() {
    let ntfy = FakeNtfy::start(Phone::Allow);
    let config = ntfy.config(AskWhere::Remote, 300);
    let mut screen = ScreenUi::new(Screen::Blocking(true));
    let gap = Duration::from_millis(400);
    let fast = Ntfy::new(&config.ntfy)
        .unwrap()
        .with_reconnect_delay(Duration::from_millis(20))
        .with_question_gap(gap);
    let task = format!("Open Gmail and write to me. {}", "Say hello. ".repeat(40));
    let mut ui = ApprovalUi::new(&mut screen, &config, &task)
        .unwrap()
        .with_ntfy(fast)
        .with_origin(clawdive::approval::Origin::Agent("openclaw-bundle-mcp 0.0.0".into()));
    let mut step = send_step();
    step.action = Action::Type { text: "https://mail.example.com/#compose\n".into() };
    assert!(ui.confirm(&step, Reason::Site));
    // The answer has just been announced. The next question waits a
    // moment, so that the phone does not get the two at once and show
    // one alert for both.
    let asked = std::time::Instant::now();
    assert!(ui.confirm(&step, Reason::Site));
    assert!(asked.elapsed() >= gap - Duration::from_millis(50), "{:?}", asked.elapsed());
    drop(ui);

    let published = ntfy.published();
    // The Return key is said in words, in the title and where the answer
    // is announced as in the text: not as a line break spelt out.
    let title = published[0]["title"].as_str().unwrap();
    assert!(title.contains("then press Return"), "{title}");
    let announced = published[1]["message"].as_str().unwrap();
    assert!(announced.starts_with("type \"https://mail.example.com/#compose\", then press Return"));
    for text in [title, announced] {
        assert!(!text.contains("\\n"), "{text}");
    }
    // Who started the task has a line of its own, after a task's text
    // that was cut short.
    let text = published[0]["message"].as_str().unwrap();
    assert!(
        text.contains(
            "…\nIt was handed over by another agent, which calls itself \"openclaw-bundle-mcp 0.0.0\"."
        ),
        "{text}"
    );
}

/// An interface with nobody behind it to answer a question, as the MCP
/// server's is: it counts the questions that were handed on to it.
struct NobodyHere {
    asked: usize,
}

impl Ui for NobodyHere {
    fn confirm(&mut self, _: &Step, _: Reason) -> bool {
        false
    }

    fn ask(&mut self, _: &str) -> Option<String> {
        self.asked += 1;
        None
    }

    fn has_someone_to_ask(&self) -> bool {
        false
    }

    fn report(&mut self, _: &Report) {}
}

/// Puts one question of the model's through `ApprovalUi` over a stand-in
/// phone. Returns the answer, why the task was stopped if it was, how often
/// the question went on to the interface below, and what was published.
fn question_over(
    phone: Phone,
    ask: AskWhere,
    timeout_secs: u64,
    someone_at_the_mac: bool,
) -> (Option<String>, Option<String>, usize, Vec<Value>) {
    let ntfy = FakeNtfy::start(phone);
    let config = ntfy.config(ask, timeout_secs);
    let fast = || {
        Ntfy::new(&config.ntfy)
            .unwrap()
            .with_reconnect_delay(Duration::from_millis(20))
            .with_question_gap(Duration::ZERO)
    };
    let origin = clawdive::approval::Origin::Agent("OpenClaw".into());
    let (answer, stopped, handed_on) = if someone_at_the_mac {
        let mut screen = ScreenUi::new(Screen::Blocking(true));
        let mut ui =
            ApprovalUi::new(&mut screen, &config, "mail Sam").unwrap().with_ntfy(fast()).with_origin(origin);
        let answer = ui.ask("Please click Allow in the dialog, then tell me.");
        (answer, ui.stopped(), 0)
    } else {
        let mut nobody = NobodyHere { asked: 0 };
        let (answer, stopped) = {
            let mut ui = ApprovalUi::new(&mut nobody, &config, "mail Sam")
                .unwrap()
                .with_ntfy(fast())
                .with_origin(origin);
            let answer = ui.ask("Please click Allow in the dialog, then tell me.");
            let stopped = ui.stopped();
            // Asked once more, the reason is gone: it ends one task.
            assert_eq!(ui.stopped(), None);
            (answer, stopped)
        };
        (answer, stopped, nobody.asked)
    };
    (answer, stopped, handed_on, ntfy.published())
}

#[test]
fn a_question_of_the_models_is_answered_on_the_phone_with_a_button() {
    // Done: the task goes on, and the model is told how little was said.
    let (answer, stopped, handed_on, published) = question_over(Phone::Allow, AskWhere::Both, 20, false);
    assert_eq!(answer.as_deref(), Some(clawdive::approval::QUESTION_DONE));
    assert_eq!((stopped, handed_on), (None, 0));
    assert_eq!(published[0]["title"], "ClawDive has a question");
    let labels: Vec<&str> =
        published[0]["actions"].as_array().unwrap().iter().map(|a| a["label"].as_str().unwrap()).collect();
    assert_eq!(labels, vec!["Done, carry on", "Stop"]);
    let text = published[0]["message"].as_str().unwrap();
    assert!(
        text.starts_with("Please click Allow in the dialog, then tell me.\n\nDone, carry on: "),
        "{text}"
    );
    assert!(text.contains("\nStop: the task ends."), "{text}");
    assert!(
        text.contains("the question goes back to the agent that started the task, and the task ends."),
        "{text}"
    );
    assert!(text.contains("\n\nTask: mail Sam\nIt was handed over by another agent"), "{text}");
    // How it ended follows under the same name, without buttons.
    assert_eq!(published[1]["title"], "Answered from your phone: done, carry on");
    assert_eq!(published[1]["sequence_id"], published[0]["sequence_id"]);
    assert!(published[1].get("actions").is_none(), "{}", published[1]);

    // Stop: no answer for the model, and the run is told to end.
    let (answer, stopped, handed_on, published) = question_over(Phone::Deny, AskWhere::Both, 20, false);
    assert_eq!(answer, None);
    assert_eq!(stopped.as_deref(), Some("stopped by the user on their phone"));
    assert_eq!(handed_on, 0);
    assert_eq!(published[1]["title"], "Stopped from your phone");

    // Nobody answers: the question goes on to where it went before.
    let (answer, stopped, handed_on, published) = question_over(Phone::Silent, AskWhere::Both, 1, false);
    assert_eq!((answer, stopped, handed_on), (None, None, 1));
    assert_eq!(published[1]["title"], "Expired: nobody answered in 1 s");
    assert!(published[1]["message"].as_str().unwrap().contains("goes back to the agent"), "{}", published[1]);
}

#[test]
fn a_question_gets_buttons_only_where_nobody_at_the_mac_is_asked_too() {
    // Asked at the Mac and on the phone: the phone is told, and the answer
    // is typed at the Mac.
    let (_, _, _, published) = question_over(Phone::Allow, AskWhere::Both, 20, true);
    assert_eq!(published.len(), 1, "{published:?}");
    assert!(published[0].get("actions").is_none(), "{}", published[0]);
    // The phone alone: buttons, whoever might be at the Mac.
    let (answer, _, _, published) = question_over(Phone::Allow, AskWhere::Remote, 20, true);
    assert_eq!(answer.as_deref(), Some(clawdive::approval::QUESTION_DONE));
    assert_eq!(published[0]["actions"].as_array().unwrap().len(), 2);
    assert!(published[0]["message"].as_str().unwrap().contains("the question is asked at the Mac."));
}

#[test]
fn each_question_gets_its_own_code() {
    let ntfy = FakeNtfy::start(Phone::Allow);
    let config = ntfy.config(AskWhere::Remote, 5);
    let mut screen = ScreenUi::new(Screen::Blocking(false));
    assert!(approve(&ntfy, &config, &mut screen));
    assert!(approve(&ntfy, &config, &mut screen));
    let published = ntfy.published();
    assert_ne!(published[0]["actions"][0]["body"], published[1]["actions"][0]["body"]);
}

#[test]
fn an_unreachable_server_declines_or_falls_back_to_the_screen() {
    let unreachable = ApprovalConfig {
        ask: AskWhere::Remote,
        timeout_secs: 2,
        ntfy: NtfyConfig {
            server: "http://127.0.0.1:9".into(),
            topic: TOPIC.into(),
            ..NtfyConfig::default()
        },
        audit_log: "off".into(),
    };
    // Phone only: nobody can say yes.
    let mut screen = ScreenUi::new(Screen::Blocking(true));
    let mut ui = ApprovalUi::new(&mut screen, &unreachable, "answer Sam").unwrap();
    assert!(!ui.confirm(&send_step(), Reason::DeclaredByModel));
    assert_eq!(screen.blocking_confirms, 0);
    assert!(screen.infos.iter().any(|info| info.contains("could not send the approval request")));

    // Phone and screen: the screen can still be asked.
    let both = ApprovalConfig { ask: AskWhere::Both, ..unreachable };
    let mut screen = ScreenUi::new(Screen::Blocking(true));
    let mut ui = ApprovalUi::new(&mut screen, &both, "answer Sam").unwrap();
    assert!(ui.confirm(&send_step(), Reason::DeclaredByModel));
    assert_eq!(screen.blocking_confirms, 1);
}

#[test]
fn asked_on_both_the_phone_answers_first_and_the_screen_prompt_is_taken_down() {
    let ntfy = FakeNtfy::start(Phone::AllowAfterPolls(2));
    let mut screen = ScreenUi::new(Screen::NobodyThere);
    assert!(approve(&ntfy, &ntfy.config(AskWhere::Both, 5), &mut screen));
    assert!(*screen.cancelled.lock().unwrap());
    assert!(screen.infos.iter().any(|info| info == "allowed from your phone"));
}

#[test]
fn asked_on_both_the_screen_answers_first_and_the_phone_is_told() {
    for answer in [true, false] {
        let ntfy = FakeNtfy::start(Phone::Silent);
        let mut screen = ScreenUi::new(Screen::Answers(answer));
        assert_eq!(approve(&ntfy, &ntfy.config(AskWhere::Both, 5), &mut screen), answer);
        assert!(!*screen.cancelled.lock().unwrap());
        let published = ntfy.published();
        assert_eq!(published.len(), 2);
        let title = if answer { "Allowed on the Mac" } else { "Declined on the Mac" };
        assert_eq!(published[1]["title"], title);
        assert_eq!(published[1]["sequence_id"], published[0]["sequence_id"]);
    }
}

#[test]
fn asked_on_both_with_nobody_anywhere_declines() {
    let ntfy = FakeNtfy::start(Phone::Silent);
    let mut screen = ScreenUi::new(Screen::NobodyThere);
    assert!(!approve(&ntfy, &ntfy.config(AskWhere::Both, 1), &mut screen));
    assert!(*screen.cancelled.lock().unwrap(), "the screen prompt is taken down on timeout");
}

#[test]
fn minimal_detail_keeps_the_action_out_of_the_notification() {
    let ntfy = FakeNtfy::start(Phone::Allow);
    let mut config = ntfy.config(AskWhere::Remote, 5);
    config.ntfy.detail = Detail::Minimal;
    let mut screen = ScreenUi::new(Screen::Blocking(false));
    assert!(approve(&ntfy, &config, &mut screen));
    let text = ntfy.published()[0]["message"].as_str().unwrap().to_string();
    assert!(!text.contains("launch codes") && !text.contains("Sam"), "{text}");
    assert!(text.contains("typing text"));
}

#[test]
fn an_access_token_is_sent_with_every_request_and_given_to_the_buttons() {
    let ntfy = FakeNtfy::start(Phone::Allow);
    let mut config = ntfy.config(AskWhere::Remote, 5);
    // Cargo sets this to "clawdive" for the test process.
    config.ntfy.token_env = KEY_VARIABLE.into();
    let mut screen = ScreenUi::new(Screen::Blocking(false));
    assert!(approve(&ntfy, &config, &mut screen));
    let seen = ntfy.authorizations.lock().unwrap().clone();
    assert!(seen.len() >= 2);
    assert!(seen.iter().all(|header| header.as_deref() == Some("Bearer clawdive")), "{seen:?}");
    assert_eq!(ntfy.published()[0]["actions"][0]["headers"]["Authorization"], "Bearer clawdive");
}

fn approval_config_file(
    directory: &std::path::Path,
    model: &str,
    ntfy: &FakeNtfy,
    ask: &str,
) -> std::path::PathBuf {
    let path = directory.join("config.toml");
    std::fs::write(
        &path,
        format!(
            "[model]\nbase_url = \"{model}\"\nmodel = \"fake\"\n\n[approval]\nask = \"{ask}\"\ntimeout_secs = 20\n\n\
             [approval.ntfy]\nserver = \"{}\"\ntopic = \"{TOPIC}\"\n",
            ntfy.address
        ),
    )
    .unwrap();
    path
}

#[test]
fn binary_takes_approval_from_the_phone() {
    for (phone, allowed) in [(Phone::Allow, true), (Phone::Deny, false)] {
        let (model, _seen) = serve(vec![
            (200, openai_batch(json!([{"action": "key", "keys": "cmd+delete", "note": "Delete the file"}]))),
            (200, openai_batch(json!([{"action": "done", "summary": "Finished the job."}]))),
        ]);
        let ntfy = FakeNtfy::start(phone);
        let directory = tempfile::tempdir().unwrap();
        let config = approval_config_file(directory.path(), &model, &ntfy, "remote");
        let output = clawdive()
            .args(["run", "delete it", "-v", "--config"])
            .arg(&config)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "stderr: {stderr}");
        assert!(stderr.contains("approval prompts go to your phone"), "stderr: {stderr}");
        assert_eq!(stderr.contains("allowed from your phone"), allowed, "stderr: {stderr}");
        assert_eq!(stderr.contains("declined by the user"), !allowed, "stderr: {stderr}");

        // The question, how it ended, then a notification that the task ended.
        let published = ntfy.published();
        assert_eq!(published.len(), 3, "{published:?}");
        let question = published[0]["message"].as_str().unwrap();
        assert!(question.contains("press cmd+delete"));
        // Who started the task, and which step of the run this is.
        assert!(
            question.contains("Task: delete it\nIt was started from a terminal on the Mac."),
            "{question}"
        );
        assert!(question.contains("Step 1 of at most 40 in this run."), "{question}");
        let outcome = if allowed { "Allowed from your phone" } else { "Declined from your phone" };
        assert_eq!(published[1]["title"], outcome);
        assert_eq!(published[2]["title"], "ClawDive finished");
        // A task that ends right after a no was not achieved.
        let ended = if allowed { "Finished the job." } else { "Not achieved: Finished the job." };
        assert_eq!(published[2]["message"], ended);
    }
}

#[test]
fn engine_takes_approval_from_the_phone_and_cancels_the_hosts_prompt() {
    let (model, _seen) = serve(vec![
        (200, openai_batch(json!([{"action": "key", "keys": "cmd+delete"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "ok"}]))),
    ]);
    let ntfy = FakeNtfy::start(Phone::Allow);
    let directory = tempfile::tempdir().unwrap();
    let config = approval_config_file(directory.path(), &model, &ntfy, "both");
    let mut host = EngineHost::start(&["--config", config.to_str().unwrap()]);
    assert_eq!(host.recv()["type"], "ready");

    // The host shows its prompt but nobody is at the Mac to answer it.
    host.send(json!({"type": "run", "task": "delete it"}));
    let finished = loop {
        let message = host.recv();
        match message["type"].as_str() {
            Some("finished") => break message,
            Some("capture") => {
                let mut reply = capture_reply();
                reply["type"] = json!("reply");
                reply["id"] = message["id"].clone();
                host.send(reply);
            }
            Some("perform") => host.send(json!({"type": "reply", "id": message["id"], "ok": true})),
            Some("windows") => {
                host.send(json!({"type": "reply", "id": message["id"], "ok": true, "windows": []}));
            }
            _ => {}
        }
    };
    assert_eq!(finished["outcome"], "done");
    let confirms = host.of_type("confirm");
    assert_eq!(confirms.len(), 1);
    // The phone's answer ended the question, so the host is told to take its
    // prompt down, and the action then ran.
    let cancels = host.of_type("cancel");
    assert_eq!(cancels.len(), 1);
    assert_eq!(cancels[0]["id"], confirms[0]["id"]);
    assert_eq!(host.of_type("perform").len(), 1);
}

#[test]
fn key_list_says_where_each_key_the_configuration_names_is_found() {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    std::fs::write(
        &config,
        "[model]\nprovider = \"openai\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"m\"\n\
         api_key_env = \"CLAWDIVE_TEST_MAIN_KEY\"\n\n[models.commander]\nprovider = \"openai\"\n\
         base_url = \"http://127.0.0.1:9/v1\"\nmodel = \"small\"\napi_key_env = \"CLAWDIVE_TEST_SMALL_KEY\"\n",
    )
    .unwrap();
    // One key in the environment, the other in the env file next to the
    // configuration, where the Mac app used to put it.
    let home = directory.path().join("home");
    std::fs::create_dir_all(home.join("clawdive")).unwrap();
    std::fs::write(home.join("clawdive/env"), "CLAWDIVE_TEST_SMALL_KEY=sk-from-the-file\n").unwrap();
    let run = |arguments: &[&str]| {
        clawdive()
            .env("XDG_CONFIG_HOME", &home)
            .env("CLAWDIVE_TEST_MAIN_KEY", "sk-from-the-environment")
            .args(arguments)
            .arg("--config")
            .arg(&config)
            .output()
            .unwrap()
    };
    let listed = run(&["key", "list"]);
    assert!(listed.status.success(), "{}", String::from_utf8_lossy(&listed.stderr));
    let text = String::from_utf8_lossy(&listed.stdout);
    assert!(text.contains("CLAWDIVE_TEST_MAIN_KEY: set in the environment"), "{text}");
    assert!(text.contains("CLAWDIVE_TEST_SMALL_KEY: in the env file next to the configuration"), "{text}");
    // No value is ever printed.
    assert!(!text.contains("sk-from"), "{text}");

    let json: Value = serde_json::from_slice(&run(&["key", "list", "--json"]).stdout).unwrap();
    assert_eq!(
        json["keys"],
        json!([
            {"name": "CLAWDIVE_TEST_MAIN_KEY", "source": "environment"},
            {"name": "CLAWDIVE_TEST_SMALL_KEY", "source": "file"},
        ])
    );

    // A key that is nowhere.
    let missing = clawdive()
        .env("XDG_CONFIG_HOME", &home)
        .args(["key", "list", "--config"])
        .arg(&config)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&missing.stdout).contains("CLAWDIVE_TEST_MAIN_KEY: not found"));
}

#[test]
fn a_key_in_the_env_file_is_used_for_the_model_without_being_in_the_environment() {
    let (address, seen) = serve(vec![(200, openai_reply(json!({"action": "done", "summary": "ok"})))]);
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("clawdive")).unwrap();
    std::fs::write(home.path().join("clawdive/env"), "export CLAWDIVE_TEST_FILE_KEY=\"sk-kept-in-a-file\"\n")
        .unwrap();
    let output = clawdive()
        .env("XDG_CONFIG_HOME", home.path())
        .args(["run", "anything", "--base-url", &address, "--model", "fake"])
        .args(["--api-key-env", "CLAWDIVE_TEST_FILE_KEY"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let request = seen.try_iter().next().unwrap();
    assert_eq!(request.header("authorization"), Some("Bearer sk-kept-in-a-file"));
}

#[cfg(not(target_os = "macos"))]
#[test]
fn the_keychain_and_the_service_say_plainly_that_they_are_for_macos() {
    let set = clawdive()
        .args(["key", "set", "OPENAI_API_KEY"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(!set.status.success());
    let text = String::from_utf8_lossy(&set.stderr);
    assert!(text.contains("the Keychain is a macOS feature"), "{text}");
    assert!(text.contains("NAME=value"), "{text}");
    for command in ["install", "status", "uninstall", "restart"] {
        let output = clawdive().args(["service", command]).output().unwrap();
        assert!(!output.status.success(), "{command}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("works on macOS only"), "{command}");
    }
}

/// On a Mac the service commands reach the real `launchctl`. Nothing is
/// installed here; the commands that only look must work and say so.
#[cfg(target_os = "macos")]
#[test]
fn service_status_and_uninstall_work_when_nothing_is_installed() {
    let home = tempfile::tempdir().unwrap();
    let run =
        |command: &str| clawdive().env("HOME", home.path()).args(["service", command]).output().unwrap();
    let status = run("status");
    assert_eq!(status.status.code(), Some(1), "{}", String::from_utf8_lossy(&status.stderr));
    assert!(String::from_utf8_lossy(&status.stdout).contains("The service is not installed."));
    let restart = run("restart");
    assert!(String::from_utf8_lossy(&restart.stderr).contains("the service is not installed"));
    // A build inside a source tree is not installed as a service.
    std::fs::create_dir_all(home.path().join(".config/clawdive")).unwrap();
    std::fs::write(home.path().join(".config/clawdive/mcp-token"), "t0ken").unwrap();
    let install = clawdive()
        .env("HOME", home.path())
        .env_remove("XDG_CONFIG_HOME")
        .args(["service", "install", "--base-url", "http://127.0.0.1:9/v1", "--model", "m"])
        .output()
        .unwrap();
    assert!(!install.status.success());
    let text = String::from_utf8_lossy(&install.stderr);
    assert!(text.contains("a build inside a source tree"), "{text}");
    assert!(!home.path().join("Library/LaunchAgents/dev.clawdive.mcp.plist").exists());
}

#[test]
fn a_recording_is_sent_to_the_voice_model_and_its_text_printed() {
    let (address, seen) =
        serve(vec![(200, json!({"text": " Open Notes and start a note titled Groceries. \n"}))]);
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    std::fs::write(
        &config,
        format!(
            "[model]\nprovider = \"openai\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"m\"\n\n\
             [voice]\nengine = \"model\"\nlanguage = \"de-CH\"\n\n\
             [models.voice]\nprovider = \"openai\"\nbase_url = \"{address}/v1\"\nmodel = \"whisper-test\"\n\
             api_key_env = \"CLAWDIVE_TEST_VOICE_KEY\"\n"
        ),
    )
    .unwrap();
    let recording = directory.path().join("My dictation.wav");
    let audio: Vec<u8> = b"RIFF".iter().copied().chain((0..=255u8).cycle().take(4000)).collect();
    std::fs::write(&recording, &audio).unwrap();

    let output = clawdive()
        .env("CLAWDIVE_TEST_VOICE_KEY", "sk-voice")
        .arg("transcribe")
        .arg(&recording)
        .arg("--config")
        .arg(&config)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "Open Notes and start a note titled Groceries.\n");

    let request = seen.try_iter().next().unwrap();
    assert_eq!(request.path, "/v1/audio/transcriptions");
    assert_eq!(request.header("authorization"), Some("Bearer sk-voice"));
    let content_type = request.header("content-type").unwrap();
    let boundary = content_type.strip_prefix("multipart/form-data; boundary=").expect(content_type);
    // The form as the server received it: the model, the language's two
    // letters, and the recording byte for byte under a neutral file name.
    let body = &request.raw;
    let text = String::from_utf8_lossy(body);
    assert!(text.contains("name=\"model\"\r\n\r\nwhisper-test\r\n"), "{text}");
    assert!(text.contains("name=\"language\"\r\n\r\nde\r\n"));
    assert!(text.contains("name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n"));
    assert!(!text.contains("My dictation"));
    assert!(text.ends_with(&format!("--{boundary}--\r\n")));
    assert!(body.windows(audio.len()).any(|window| window == audio.as_slice()));

    // With macOS's own recognition chosen, nothing is sent anywhere.
    let apple = directory.path().join("apple.toml");
    std::fs::write(
        &apple,
        "[model]\nprovider = \"openai\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"m\"\n",
    )
    .unwrap();
    let output = clawdive().arg("transcribe").arg(&recording).arg("--config").arg(&apple).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("engine = \"apple\""));
    assert!(seen.try_iter().next().is_none());
}

#[test]
fn the_version_names_the_commit_it_was_built_from() {
    let output = clawdive().arg("--version").output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    // "clawdive 0.2.0 (1a2b3c4d5)": two builds of one version can be told apart.
    let rest = text
        .strip_prefix(concat!("clawdive ", env!("CARGO_PKG_VERSION")))
        .unwrap_or_else(|| panic!("{text}"));
    if !rest.is_empty() {
        let commit = rest
            .strip_prefix(" (")
            .and_then(|rest| rest.strip_suffix(')'))
            .unwrap_or_else(|| panic!("{text}"));
        assert!(commit.len() >= 7 && commit.chars().all(|c| c.is_ascii_hexdigit()), "{text}");
    }
}

#[test]
fn approval_commands() {
    let output = clawdive().args(["approval", "new-topic"]).output().unwrap();
    assert!(output.status.success());
    let topic = String::from_utf8_lossy(&output.stdout).trim().to_string();
    assert!(topic.starts_with("clawdive-") && topic.len() == 41, "{topic}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Treat it as a password"));

    let ntfy = FakeNtfy::start(Phone::Allow);
    let (model, _seen) = serve(vec![]);
    let directory = tempfile::tempdir().unwrap();
    let config = approval_config_file(directory.path(), &model, &ntfy, "screen");
    let output = clawdive().args(["approval", "test", "--config"]).arg(&config).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "allowed");
    assert_eq!(ntfy.published()[0]["title"], "ClawDive: test prompt");
}

#[test]
fn binary_refuses_remote_approval_without_a_secret_topic() {
    let output = clawdive()
        .args(["run", "x", "--base-url", "http://127.0.0.1:9", "--model", "m", "--approval", "remote"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("remote approval needs a topic"));
}

/// The records in an approval log, one per line.
fn audit_records(path: &std::path::Path) -> Vec<Value> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|_| panic!("not JSON: {line}")))
        .collect()
}

fn is_rfc3339_utc(value: &Value) -> bool {
    let text = value.as_str().unwrap_or_default();
    let bytes = text.as_bytes();
    bytes.len() == 20
        && text.ends_with('Z')
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[16] == b':'
}

#[test]
fn the_log_says_when_each_prompt_was_raised_and_how_and_where_it_was_settled() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("logs/approvals.jsonl");
    let logged =
        |config: ApprovalConfig| ApprovalConfig { audit_log: path.to_str().unwrap().into(), ..config };

    // Allowed on the phone.
    let ntfy = FakeNtfy::start(Phone::Allow);
    assert!(approve(
        &ntfy,
        &logged(ntfy.config(AskWhere::Remote, 5)),
        &mut ScreenUi::new(Screen::Blocking(false))
    ));
    // Denied on the phone.
    let ntfy = FakeNtfy::start(Phone::Deny);
    assert!(!approve(
        &ntfy,
        &logged(ntfy.config(AskWhere::Remote, 5)),
        &mut ScreenUi::new(Screen::Blocking(true))
    ));
    // Asked on both, answered at the Mac.
    let ntfy = FakeNtfy::start(Phone::Silent);
    assert!(approve(
        &ntfy,
        &logged(ntfy.config(AskWhere::Both, 5)),
        &mut ScreenUi::new(Screen::Answers(true))
    ));
    // Nobody answers.
    let ntfy = FakeNtfy::start(Phone::Silent);
    assert!(!approve(
        &ntfy,
        &logged(ntfy.config(AskWhere::Remote, 1)),
        &mut ScreenUi::new(Screen::Blocking(true))
    ));
    // The screen alone: no ntfy server is involved at all.
    let screen_only = logged(ApprovalConfig { ask: AskWhere::Screen, ..ApprovalConfig::default() });
    let mut screen = ScreenUi::new(Screen::Blocking(true));
    let mut ui = ApprovalUi::new(&mut screen, &screen_only, "answer Sam").unwrap();
    assert!(ui.confirm(&send_step(), Reason::SendShortcut));
    // The phone cannot be reached and there is no second channel.
    let unreachable = logged(ApprovalConfig {
        ask: AskWhere::Remote,
        timeout_secs: 2,
        ntfy: NtfyConfig {
            server: "http://127.0.0.1:9".into(),
            topic: TOPIC.into(),
            ..NtfyConfig::default()
        },
        audit_log: String::new(),
    });
    let mut screen = ScreenUi::new(Screen::Blocking(true));
    let mut ui = ApprovalUi::new(&mut screen, &unreachable, "answer Sam").unwrap();
    assert!(!ui.confirm(&send_step(), Reason::DeclaredByModel));

    // Two records per prompt, in order: raised, then settled.
    let records = audit_records(&path);
    assert_eq!(records.len(), 12, "{records:?}");
    let expected = [
        (json!(["phone"]), "approved", json!("phone")),
        (json!(["phone"]), "declined", json!("phone")),
        (json!(["phone", "screen"]), "approved", json!("screen")),
        (json!(["phone"]), "timed_out", Value::Null),
        (json!(["screen"]), "approved", json!("screen")),
        (json!(["phone"]), "not_delivered", Value::Null),
    ];
    let mut ids = std::collections::HashSet::new();
    for (pair, (asked_on, outcome, answered_on)) in records.chunks(2).zip(expected) {
        let (requested, settled) = (&pair[0], &pair[1]);
        assert_eq!(requested["event"], "requested");
        assert_eq!(requested["asked_on"], asked_on);
        assert_eq!(requested["task"], "answer Sam");
        assert_eq!(requested["action"], "type \"the launch codes\"");
        assert_eq!(requested["note"], "Reply to Sam");
        assert!(requested["reason"].as_str().is_some_and(|reason| !reason.is_empty()));
        assert!(is_rfc3339_utc(&requested["at"]), "{requested}");

        assert_eq!(settled["event"], outcome, "{settled}");
        assert_eq!(settled["answered_on"], answered_on, "{settled}");
        assert_eq!(settled["id"], requested["id"]);
        assert!(is_rfc3339_utc(&settled["at"]), "{settled}");
        assert!(settled["waited_ms"].is_u64());
        assert!(ids.insert(requested["id"].as_str().unwrap().to_string()), "ids repeat");
    }
    assert_eq!(records[6]["timeout_secs"], 1);
    assert!(records[7]["waited_ms"].as_u64().unwrap() >= 1000);

    // The log quotes what was to be typed, so only its owner may read it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn nothing_is_approved_off_the_record() {
    // The log's directory cannot be made, because a file is in the way.
    let directory = tempfile::tempdir().unwrap();
    let blocker = directory.path().join("blocker");
    std::fs::write(&blocker, "").unwrap();
    let config = ApprovalConfig {
        audit_log: blocker.join("approvals.jsonl").to_str().unwrap().into(),
        ..ApprovalConfig::default()
    };
    let mut screen = ScreenUi::new(Screen::Blocking(true));
    let mut ui = ApprovalUi::new(&mut screen, &config, "answer Sam").unwrap();
    assert!(!ui.confirm(&send_step(), Reason::DeclaredByModel));
    // The user was not even asked, and was told why.
    assert_eq!(screen.blocking_confirms, 0);
    assert!(
        screen.infos.iter().any(|info| info.contains("approval log could not be written")),
        "{:?}",
        screen.infos
    );

    // With the log turned off, the same prompt goes through.
    let config = ApprovalConfig { audit_log: "off".into(), ..ApprovalConfig::default() };
    let mut screen = ScreenUi::new(Screen::Blocking(true));
    let mut ui = ApprovalUi::new(&mut screen, &config, "answer Sam").unwrap();
    assert!(ui.confirm(&send_step(), Reason::DeclaredByModel));
}

#[test]
fn binary_logs_phone_approvals_and_shows_the_log() {
    let (model, _seen) = serve(vec![
        (200, openai_batch(json!([{"action": "key", "keys": "cmd+delete", "note": "Delete the file"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Finished the job."}]))),
    ]);
    let ntfy = FakeNtfy::start(Phone::Allow);
    let directory = tempfile::tempdir().unwrap();
    let config = approval_config_file(directory.path(), &model, &ntfy, "remote");
    let log = directory.path().join("approvals.jsonl");
    let output = clawdive()
        .env("CLAWDIVE_AUDIT_LOG", &log)
        .args(["run", "delete the old report", "--config"])
        .arg(&config)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));

    let records = audit_records(&log);
    assert_eq!(records.len(), 2, "{records:?}");
    assert_eq!(records[0]["event"], "requested");
    assert_eq!(records[0]["task"], "delete the old report");
    assert_eq!(records[0]["action"], "press cmd+delete");
    assert_eq!(records[0]["asked_on"], json!(["phone"]));
    assert_eq!(records[0]["timeout_secs"], 20);
    assert_eq!(records[1]["event"], "approved");
    assert_eq!(records[1]["answered_on"], "phone");
    // How the task was started, and all that ntfy says of the reply: its
    // message and when the server took it in.
    assert_eq!(records[0]["origin"], "terminal");
    assert_eq!(records[1]["answered_by"]["ntfy_message"], "reply7");
    assert_eq!(records[1]["answered_by"]["ntfy_time"], "2023-11-14T22:13:21Z");

    // `approval log` reads it back, one line per prompt.
    let output = clawdive()
        .env("CLAWDIVE_AUDIT_LOG", &log)
        .args(["approval", "log", "--config"])
        .arg(&config)
        .output()
        .unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 1, "{stdout}");
    assert!(lines[0].starts_with(records[0]["at"].as_str().unwrap()), "{stdout}");
    for part in ["approved", "phone", "press cmd+delete"] {
        assert!(lines[0].contains(part), "{stdout}");
    }
    assert!(String::from_utf8_lossy(&output.stderr).contains("1 prompts recorded"));

    // `approval verify` finds the chain whole, and the entry the phone was
    // shown in it. With the Keychain off there is no record to hold the
    // log's end against, and that is said.
    let shown = format!("{}:{}", records[0]["seq"], &records[0]["chain"].as_str().unwrap()[..12]);
    let verify = |file: &std::path::Path, expect: &str| {
        let output = clawdive()
            .env("CLAWDIVE_AUDIT_LOG", file)
            .args(["approval", "verify", "--expect", expect, "--config"])
            .arg(&config)
            .output()
            .unwrap();
        (output.status.success(), String::from_utf8_lossy(&output.stdout).into_owned())
    };
    let (sound, said) = verify(&log, &shown);
    assert!(sound, "{said}");
    assert!(said.contains("chain: intact, 2 entries"), "{said}");
    assert!(said.contains("given: entry 1 is in the log with that hash"), "{said}");
    assert!(said.contains("Keychain: no record"), "{said}");
    // The answer turned from approved into declined by hand: it shows.
    let forged = directory.path().join("forged.jsonl");
    let text = std::fs::read_to_string(&log).unwrap();
    std::fs::write(&forged, text.replacen("\"event\":\"approved\"", "\"event\":\"declined\"", 1)).unwrap();
    let (sound, said) = verify(&forged, &shown);
    assert!(!sound && said.contains("chain: BROKEN"), "{said}");
    // A hash from the phone that the log does not hold.
    let (sound, said) = verify(&log, "1:0123456789ab");
    assert!(!sound && said.contains("MISMATCH"), "{said}");

    // Turned off, there is nothing to show, and that is said.
    let output = clawdive().args(["approval", "log", "--config"]).arg(&config).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("turned off"));
}

#[test]
fn prompts_answered_on_the_screen_are_logged_too() {
    // The command line, with nobody at the terminal: declined on the screen.
    let (model, _seen) = serve(vec![
        (200, openai_batch(json!([{"action": "key", "keys": "cmd+return", "note": "Send it"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Not sent."}]))),
    ]);
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("approvals.jsonl");
    let output = clawdive()
        .env("CLAWDIVE_AUDIT_LOG", &log)
        .args(["run", "send the mail", "--base-url", &model, "--model", "fake", "--confirm-ui", "terminal"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    let records = audit_records(&log);
    assert_eq!(records.len(), 2, "{records:?}");
    assert_eq!(records[0]["asked_on"], json!(["screen"]));
    assert_eq!(records[0]["reason"], "this shortcut sends or submits in many apps");
    assert_eq!(records[1]["event"], "declined");
    assert_eq!(records[1]["answered_on"], "screen");

    // The app: its user allows the action in the host's own prompt.
    let (model, _seen) = serve(vec![
        (200, openai_batch(json!([{"action": "key", "keys": "cmd+return", "note": "Send it"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Sent."}]))),
    ]);
    let log = directory.path().join("engine.jsonl");
    let mut host =
        EngineHost::start_with(&["--base-url", &model, "--model", "fake"], &[("CLAWDIVE_AUDIT_LOG", &log)]);
    assert_eq!(host.recv()["type"], "ready");
    let finished = host.run("send the mail", cooperative(true));
    assert_eq!(finished["outcome"], "done");
    let records = audit_records(&log);
    assert_eq!(records.len(), 2, "{records:?}");
    assert_eq!(records[0]["task"], "send the mail");
    assert_eq!(records[1]["event"], "approved");
    assert_eq!(records[1]["answered_on"], "screen");
}

/// A scripted client for `clawdive mcp`.
struct McpClient {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    lines: mpsc::Receiver<Value>,
    /// Notifications the server sent, in order.
    notifications: Vec<Value>,
    next_id: i64,
}

/// The `_meta` a client on the stateless protocol revision sends.
fn modern_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": {"name": "modern-test", "version": "2"},
    })
}

/// A task another agent starts has its result checked by one more model
/// call. The tests of everything else do without it, so that their
/// scripted model servers are asked only for the task itself; the check
/// has tests of its own, which ask for it.
fn without_the_check<'a>(extra_args: &[&str]) -> &'a [&'a str] {
    if extra_args.contains(&"--completion-check") {
        &[]
    } else {
        &["--completion-check", "off"]
    }
}

impl McpClient {
    fn start(model: &str, extra_args: &[&str], environment: &[(&str, &std::path::Path)]) -> McpClient {
        let mut child = clawdive()
            .envs(environment.iter().copied())
            // A system dialog would block a test machine that has a screen.
            .args(["mcp", "--base-url", model, "--model", "fake", "--confirm-ui", "terminal"])
            .args(without_the_check(extra_args))
            .args(extra_args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("starting the MCP server");
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stdout).lines() {
                let Ok(line) = line else { return };
                // Everything on standard output must be a protocol message.
                let value =
                    serde_json::from_str::<Value>(&line).unwrap_or_else(|_| panic!("not JSON: {line}"));
                assert_eq!(value["jsonrpc"], "2.0", "{line}");
                if sender.send(value).is_err() {
                    return;
                }
            }
        });
        McpClient { child, stdin, lines, notifications: Vec::new(), next_id: 0 }
    }

    /// A client that has done the handshake of the older protocol revisions.
    fn connected(model: &str, extra_args: &[&str], environment: &[(&str, &std::path::Path)]) -> McpClient {
        let mut client = McpClient::start(model, extra_args, environment);
        let hello = client.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "legacy-test", "version": "1"},
            }),
        );
        assert_eq!(hello["result"]["protocolVersion"], "2025-06-18", "{hello}");
        client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        client
    }

    fn send(&mut self, message: &Value) {
        use std::io::Write;
        writeln!(self.stdin.as_mut().expect("the connection is open"), "{message}")
            .expect("writing to the server");
    }

    /// Sends a request without waiting for its answer. Returns its id.
    fn begin(&mut self, method: &str, params: Value) -> i64 {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
    }

    /// Waits for the answer to request `id`, keeping notifications aside.
    fn answer(&mut self, id: i64) -> Value {
        loop {
            let message = self.lines.recv_timeout(Duration::from_secs(30)).expect("the server went quiet");
            if message.get("method").is_some() {
                self.notifications.push(message);
            } else if message["id"] == id {
                return message;
            } else {
                panic!("an answer to a request that is not waiting: {message}");
            }
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.begin(method, params);
        self.answer(id)
    }

    /// Calls a tool and returns its result.
    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let answer = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        assert!(answer.get("error").is_none(), "{answer}");
        answer["result"].clone()
    }

    /// Polls until the task is no longer running, and returns that result.
    fn wait_for_the_end(&mut self) -> Value {
        for _ in 0..40 {
            let result = self.call("task_status", json!({"wait_secs": 1}));
            if result["structuredContent"]["state"] != "running" {
                return result;
            }
        }
        panic!("the task never ended");
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Model replies that keep a task busy for a long time, a little at a time.
fn slow_script() -> Vec<(u16, Value)> {
    (0..30).map(|_| (200, openai_batch(json!([{"action": "wait", "ms": 400}])))).collect()
}

#[test]
fn mcp_has_the_result_of_a_task_checked_before_it_calls_it_done() {
    // A reply of the model as plain text: the check's answer.
    let says = |verdict: &str, missing: &str| {
        let answer = json!({"verdict": verdict, "missing": missing}).to_string();
        json!({"choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": answer}}]})
    };
    // The model calls the task done, the check finds it is not, the model
    // goes back to work, and the second check confirms it.
    let (model, seen) = serve(vec![
        (200, openai_batch(json!([{"action": "type", "text": "milk"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Wrote and saved the list."}]))),
        (200, says("not_done", "The list was typed but no step saved it.")),
        (200, openai_batch(json!([{"action": "key", "keys": "cmd+s"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Wrote the list and saved it."}]))),
        (200, says("done", "")),
    ]);
    let (_kept, config) = nothing_listed_is_asked_about();
    // No flag for it: a task another agent starts is checked by default.
    let mut client = McpClient::start(&model, &["--config", &config, "--completion-check", "unwatched"], &[]);
    client.request(
        "initialize",
        json!({"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
    );
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let answer = client.request(
        "tools/call",
        json!({"name": "run_task", "arguments": {"task": "write a grocery list and save it"}}),
    );
    let result = &answer["result"];
    let content = &result["structuredContent"];
    assert_eq!(content["state"], "done", "{result}");
    assert_eq!(content["summary"], "Wrote the list and saved it.");
    assert_eq!(content["steps"], 4);
    assert_eq!(content["model_calls"], 6);
    assert_eq!(content["check"]["verdict"], "confirmed");
    assert_eq!(content["check"]["note"], "");
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("Done in 4 step(s)"), "{text}");
    assert!(text.contains("A check of the result by a second model call confirmed it."), "{text}");

    let requests: Vec<Seen> = seen.try_iter().collect();
    // The check is a call of its own: one message with the evidence, the
    // last screenshot, and no tools.
    let check = &requests[2].body;
    assert_eq!(check["messages"].as_array().unwrap().len(), 2, "{check}");
    assert!(check.get("tools").is_none());
    let shown = check.to_string();
    assert!(shown.contains("You did not do the work") && shown.contains("write a grocery list and save it"));
    assert!(shown.contains("Wrote and saved the list.") && shown.contains("image_url"));
    // What it found went back to the model that did the work.
    assert!(requests[3].body.to_string().contains("The list was typed but no step saved it."));
}

#[test]
fn mcp_says_so_when_a_check_does_not_confirm_the_result() {
    let says = |verdict: &str, missing: &str| {
        let answer = json!({"verdict": verdict, "missing": missing}).to_string();
        json!({"choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": answer}}]})
    };
    let (model, _seen) = serve(vec![
        (200, openai_batch(json!([{"action": "done", "summary": "Sent the mail."}]))),
        (200, says("not_done", "No step sent anything.")),
        (200, openai_batch(json!([{"action": "done", "summary": "It is sent."}]))),
        (200, says("not_done", "Still no step sent anything.")),
    ]);
    let (_kept, config) = nothing_listed_is_asked_about();
    let mut client = McpClient::start(&model, &["--config", &config, "--completion-check", "unwatched"], &[]);
    client.request(
        "initialize",
        json!({"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
    );
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let answer = client
        .request("tools/call", json!({"name": "run_task", "arguments": {"task": "send Sam the notes"}}));
    let result = &answer["result"];
    let content = &result["structuredContent"];
    assert_eq!(content["state"], "done", "{result}");
    assert_eq!(content["check"]["verdict"], "not_confirmed");
    assert_eq!(content["check"]["note"], "Still no step sent anything.");
    let summary = content["summary"].as_str().unwrap();
    assert!(summary.starts_with("Not confirmed. A check of the result found: Still no step sent anything."));
    assert!(summary.ends_with("The agent's own summary: It is sent."), "{summary}");
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("Ended in 2 step(s)") && text.contains("Not confirmed."), "{text}");
}

#[test]
fn mcp_runs_a_task_for_a_client_of_the_older_protocol() {
    let (model, seen) = serve(vec![
        (
            200,
            openai_batch(json!([
                {"action": "open_app", "app": "Notes", "note": "Open Notes"},
                {"action": "type", "text": "milk"}
            ])),
        ),
        (200, openai_batch(json!([{"action": "done", "summary": "Typed the list."}]))),
    ]);
    let (_kept, config) = nothing_listed_is_asked_about();
    let mut client = McpClient::start(&model, &["--config", &config], &[]);

    // The handshake. A revision the server does not know gets its newest
    // handshake-based one back.
    let hello = client.request(
        "initialize",
        json!({"protocolVersion": "2031-01-01", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
    );
    let result = &hello["result"];
    assert_eq!(result["protocolVersion"], "2025-11-25");
    assert_eq!(result["serverInfo"]["name"], "clawdive");
    assert_eq!(result["capabilities"], json!({"tools": {}}));
    assert!(result["instructions"].as_str().unwrap().contains("run_task"));
    assert!(result.get("resultType").is_none(), "{result}");
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    assert_eq!(client.request("ping", json!({}))["result"], json!({}));

    let listed = client.request("tools/list", json!({}));
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["run_task", "task_status", "stop_task"]);

    // One call runs the whole task, with progress on the way.
    let answer = client.request(
        "tools/call",
        json!({
            "name": "run_task",
            "arguments": {"task": "write a grocery list"},
            "_meta": {"progressToken": "p1"},
        }),
    );
    let result = &answer["result"];
    assert_eq!(result["isError"], false, "{result}");
    assert!(result.get("resultType").is_none());
    let content = &result["structuredContent"];
    assert_eq!(content["state"], "done");
    assert_eq!(content["steps"], 2);
    assert_eq!(content["summary"], "Typed the list.");
    assert_eq!(content["task"], "write a grocery list");
    assert_eq!(content["model_calls"], 2);
    assert_eq!(content["dry_run"], false);
    assert_eq!(content["waiting_for_approval"], Value::Null);
    assert!(content["task_id"].as_str().unwrap().starts_with("task-"));
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("Done in 2 step(s)") && text.ends_with("Typed the list."), "{text}");

    let progress: Vec<&Value> =
        client.notifications.iter().filter(|message| message["method"] == "notifications/progress").collect();
    assert!(!progress.is_empty());
    assert_eq!(progress[0]["params"]["progressToken"], "p1");
    assert_eq!(progress[0]["params"]["progress"], 1);
    assert_eq!(progress[0]["params"]["total"], 40);
    assert_eq!(progress[0]["params"]["message"], "open app \"Notes\" (Open Notes)");

    // The task's text reached the model, and the finished task can still be
    // looked at.
    let requests: Vec<Seen> = seen.try_iter().collect();
    assert!(requests[0].body.to_string().contains("write a grocery list"));
    let again = client.call("task_status", json!({"task_id": content["task_id"], "wait_secs": 0}));
    assert_eq!(again["structuredContent"]["state"], "done");
}

#[test]
fn mcp_serves_the_stateless_protocol_revision() {
    let (model, _seen) =
        serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "Nothing to do."}])))]);
    // No handshake: every request says what it speaks.
    let mut client = McpClient::start(&model, &[], &[]);

    let found = client.request("server/discover", json!({"_meta": modern_meta()}));
    let result = &found["result"];
    assert_eq!(result["resultType"], "complete", "{found}");
    assert_eq!(result["supportedVersions"][0], "2026-07-28");
    assert_eq!(result["capabilities"], json!({"tools": {}}));
    assert_eq!(result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "clawdive");
    assert!(result["ttlMs"].as_u64().unwrap() > 0);
    assert_eq!(result["cacheScope"], "public");

    let listed = client.request("tools/list", json!({"_meta": modern_meta()}));
    assert_eq!(listed["result"]["resultType"], "complete");
    assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), 3);
    assert!(listed["result"]["ttlMs"].is_u64());
    assert_eq!(listed["result"]["cacheScope"], "public");

    let called = client.request(
        "tools/call",
        json!({"name": "run_task", "arguments": {"task": "check the screen"}, "_meta": modern_meta()}),
    );
    assert_eq!(called["result"]["resultType"], "complete", "{called}");
    assert_eq!(called["result"]["structuredContent"]["state"], "done");
    assert_eq!(called["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "clawdive");

    // A revision the server does not speak is refused with the ones it does.
    let mut meta = modern_meta();
    meta["io.modelcontextprotocol/protocolVersion"] = json!("2099-01-01");
    let refused = client.request("tools/list", json!({"_meta": meta}));
    assert_eq!(refused["error"]["code"], -32022, "{refused}");
    assert_eq!(refused["error"]["data"]["requested"], "2099-01-01");
    assert_eq!(refused["error"]["data"]["supported"][0], "2026-07-28");

    // A request without the client's capabilities is malformed.
    let malformed = client
        .request("tools/list", json!({"_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"}}));
    assert_eq!(malformed["error"]["code"], -32602, "{malformed}");
    // `ping` is gone from this revision.
    assert_eq!(client.request("ping", json!({"_meta": modern_meta()}))["error"]["code"], -32601);
}

#[test]
fn mcp_answers_protocol_errors() {
    let (model, _seen) = serve(vec![]);
    let mut client = McpClient::connected(&model, &[], &[]);
    assert_eq!(client.request("resources/list", json!({}))["error"]["code"], -32601);
    let unknown = client.request("tools/call", json!({"name": "format_disk", "arguments": {}}));
    assert_eq!(unknown["error"]["code"], -32602, "{unknown}");

    // Not JSON, and not an object.
    client.send(&json!("just a string"));
    let reply = client.lines.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(reply["error"]["code"], -32600, "{reply}");
    assert_eq!(reply["id"], Value::Null);
    {
        use std::io::Write;
        writeln!(client.stdin.as_mut().unwrap(), "{{ not json").unwrap();
    }
    let reply = client.lines.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(reply["error"]["code"], -32700, "{reply}");

    // Mistakes in a tool's arguments go back to the calling model as a
    // result it can read, and start nothing.
    for (tool, arguments, expected) in [
        ("run_task", json!({}), "`task` must say what to do"),
        ("run_task", json!({"task": "   "}), "`task` must say what to do"),
        ("run_task", json!({"task": "x", "wait_secs": -5}), "`wait_secs` must be"),
        ("run_task", json!({"task": "x".repeat(8001)}), "longer than 8000"),
        ("task_status", json!({}), "No task has been started yet"),
        ("stop_task", json!({"task_id": "task-nope"}), "There is no task \"task-nope\""),
    ] {
        let result = client.call(tool, arguments);
        assert_eq!(result["isError"], true, "{result}");
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(expected), "{text}");
        assert!(result.get("structuredContent").is_none());
    }
}

#[test]
fn mcp_task_outlives_the_call_and_is_polled_then_stopped() {
    let (model, _seen) = serve(slow_script());
    let mut client = McpClient::connected(&model, &[], &[]);

    // The call comes back before the task ends, so that no client times out.
    let started = std::time::Instant::now();
    let result = client.call("run_task", json!({"task": "wait around", "wait_secs": 1}));
    assert!(started.elapsed() < Duration::from_secs(8));
    let content = &result["structuredContent"];
    assert_eq!(content["state"], "running", "{result}");
    assert_eq!(result["isError"], false);
    let id = content["task_id"].as_str().unwrap().to_string();
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("is still running") && text.contains(&format!("task_id \"{id}\"")), "{text}");

    // Only one task at a time.
    let busy = client.call("run_task", json!({"task": "something else"}));
    assert_eq!(busy["isError"], true);
    assert!(busy["content"][0]["text"].as_str().unwrap().contains("still running"), "{busy}");

    // Looking without waiting, and waiting a little.
    let look = client.call("task_status", json!({"wait_secs": 0}));
    assert_eq!(look["structuredContent"]["state"], "running");
    // The first step can take a while on a slow machine: a screenshot is
    // prepared before it. The task runs for twelve seconds at least.
    let mut tries = 0;
    let later = loop {
        let later = client.call("task_status", json!({"task_id": id, "wait_secs": 1}));
        assert_eq!(later["structuredContent"]["state"], "running", "{later}");
        tries += 1;
        if later["structuredContent"]["steps"].as_u64().unwrap() >= 1 || tries >= 10 {
            break later;
        }
    };
    assert!(later["structuredContent"]["steps"].as_u64().unwrap() >= 1, "{later}");
    assert_eq!(later["structuredContent"]["activity"], "wait 400 ms");

    // Stopping it.
    let stopped = client.call("stop_task", json!({}));
    let content = &stopped["structuredContent"];
    assert_eq!(content["state"], "stopped", "{stopped}");
    assert_eq!(content["summary"], "stop_task was called");
    assert_eq!(content["task_id"], id.as_str());
    // Stopping twice is harmless, and the next task can start.
    assert_eq!(client.call("stop_task", json!({}))["structuredContent"]["state"], "stopped");
    let next = client.call("run_task", json!({"task": "again", "wait_secs": 0}));
    assert_eq!(next["structuredContent"]["state"], "running");
    assert_ne!(next["structuredContent"]["task_id"], id.as_str());
    // The earlier task is no longer remembered.
    assert_eq!(client.call("task_status", json!({"task_id": id}))["isError"], true);
}

#[test]
fn mcp_cancelling_the_call_that_started_a_task_stops_the_task() {
    let (model, _seen) = serve(slow_script());
    let mut client = McpClient::connected(&model, &[], &[]);
    let call = client.begin("tools/call", json!({"name": "run_task", "arguments": {"task": "wait around"}}));
    thread::sleep(Duration::from_millis(800));
    client
        .send(&json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": call}}));

    // The cancelled call gets no answer (`answer` would panic on one), and
    // the task winds down.
    let ended = client.wait_for_the_end();
    assert_eq!(ended["structuredContent"]["state"], "stopped", "{ended}");
    assert_eq!(ended["structuredContent"]["summary"], "the client cancelled the call that started the task");

    // Cancelling a call that only waits does not stop anything.
    let started = client.call("run_task", json!({"task": "wait again", "wait_secs": 0}));
    assert_eq!(started["structuredContent"]["state"], "running");
    let waiting = client.begin("tools/call", json!({"name": "task_status", "arguments": {"wait_secs": 30}}));
    client.send(
        &json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": waiting}}),
    );
    thread::sleep(Duration::from_millis(600));
    assert_eq!(client.call("task_status", json!({"wait_secs": 0}))["structuredContent"]["state"], "running");
}

#[test]
fn mcp_stops_the_task_and_exits_when_the_client_goes_away() {
    let (model, seen) = serve(slow_script());
    let mut client = McpClient::connected(&model, &[], &[]);
    let started = client.call("run_task", json!({"task": "wait around", "wait_secs": 0}));
    assert_eq!(started["structuredContent"]["state"], "running");
    thread::sleep(Duration::from_millis(600));

    // The client closes its end. Nobody is watching the Mac's task now.
    drop(client.stdin.take());
    let closed = std::time::Instant::now();
    let status = loop {
        if let Some(status) = client.child.try_wait().unwrap() {
            break status;
        }
        assert!(closed.elapsed() < Duration::from_secs(10), "the server kept running");
        thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success());
    // It stopped long before the thirty model calls the script had for it.
    assert!(seen.try_iter().count() < 15);
}

#[test]
fn mcp_keeps_the_approval_gate_and_records_who_started_what() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("approvals.jsonl");
    let delete = || {
        vec![
            (200, openai_batch(json!([{"action": "key", "keys": "cmd+delete", "note": "Delete the file"}]))),
            (200, openai_batch(json!([{"action": "done", "summary": "Finished."}]))),
        ]
    };

    // Nobody can be asked: no dialog on this machine and no phone. The
    // action is declined, and the caller is told.
    let (model, seen) = serve(delete());
    let mut client = McpClient::connected(&model, &[], &[("CLAWDIVE_AUDIT_LOG", &log)]);
    let result = client.call("run_task", json!({"task": "delete the old report"}));
    let content = &result["structuredContent"];
    assert_eq!(content["state"], "done", "{result}");
    assert_eq!(content["approvals"], json!({"asked": 1, "approved": 0, "declined": 1}));
    assert!(result["content"][0]["text"].as_str().unwrap().contains("1 asked, 0 allowed, 1 declined"));
    let requests: Vec<Seen> = seen.try_iter().collect();
    assert!(requests[1].body.to_string().contains("The user declined this action."));
    drop(client);

    // With a phone set up, the owner allows it there. The caller has no say
    // in that: the tool takes no argument that reaches the gate.
    let (model, _seen) = serve(delete());
    let ntfy = FakeNtfy::start(Phone::Allow);
    let config = approval_config_file(directory.path(), &model, &ntfy, "remote");
    let mut client =
        McpClient::start(&model, &["--config", config.to_str().unwrap()], &[("CLAWDIVE_AUDIT_LOG", &log)]);
    let result = client.request(
        "tools/call",
        json!({
            "name": "run_task",
            "arguments": {"task": "delete the old report", "confirm": "never", "approval": "screen"},
            "_meta": modern_meta(),
        }),
    );
    let content = &result["result"]["structuredContent"];
    assert_eq!(content["state"], "done", "{result}");
    assert_eq!(content["approvals"], json!({"asked": 1, "approved": 1, "declined": 0}));
    assert!(ntfy.published()[0]["message"].as_str().unwrap().contains("press cmd+delete"));

    // The record: each task's start with who said they asked, then its
    // prompt and how that was settled.
    let records = audit_records(&log);
    let events: Vec<&str> = records.iter().map(|record| record["event"].as_str().unwrap()).collect();
    assert_eq!(
        events,
        vec!["task_started", "requested", "declined", "task_started", "requested", "approved"]
    );
    assert_eq!(records[0]["origin"], "mcp");
    assert_eq!(records[0]["task"], "delete the old report");
    assert_eq!(records[0]["client"], json!({"name": "legacy-test", "version": "1"}));
    assert_eq!(records[0]["task_id"], result_task_id(&records[0]));
    assert!(is_rfc3339_utc(&records[0]["at"]));
    assert_eq!(records[2]["answered_on"], "screen");
    assert_eq!(records[3]["client"]["name"], "modern-test");
    assert_eq!(records[3]["task_id"], content["task_id"]);
    assert_eq!(records[5]["answered_on"], "phone");
    // `approval log` still lists the prompts, and is not confused by the
    // new kind of record.
    let output = clawdive().env("CLAWDIVE_AUDIT_LOG", &log).args(["approval", "log"]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).lines().count(), 2);
}

/// The task id of a `task_started` record, checked for its shape.
fn result_task_id(record: &Value) -> Value {
    let id = record["task_id"].as_str().unwrap();
    assert!(id.starts_with("task-") && id.len() == 17, "{id}");
    json!(id)
}

#[test]
fn mcp_hands_a_question_from_the_model_back_to_the_caller() {
    let (model, _seen) = serve(vec![
        (200, openai_batch(json!([{"action": "ask", "question": "Which of the two Sams?"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "should not get here"}]))),
    ]);
    let mut client = McpClient::connected(&model, &[], &[]);
    let result = client.call("run_task", json!({"task": "mail Sam"}));
    let content = &result["structuredContent"];
    assert_eq!(content["state"], "needs_input", "{result}");
    assert_eq!(content["question"], "Which of the two Sams?");
    assert_eq!(content["summary"], Value::Null);
    assert_eq!(result["isError"], false);
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("needs an answer: Which of the two Sams?") && text.contains("start a new task"),
        "{text}"
    );
}

#[test]
fn mcp_reports_a_failed_task_and_a_dry_run() {
    // The model server refuses the key.
    let (model, _seen) = serve(vec![(401, json!({"error": {"message": "bad key"}}))]);
    let mut client = McpClient::connected(&model, &[], &[]);
    let result = client.call("run_task", json!({"task": "anything"}));
    assert_eq!(result["isError"], true, "{result}");
    assert_eq!(result["structuredContent"]["state"], "failed");
    assert!(result["content"][0]["text"].as_str().unwrap().starts_with("Failed after 0 step(s)"), "{result}");
    drop(client);

    let (model, _seen) = serve(vec![
        (200, openai_batch(json!([{"action": "type", "text": "hello"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Typed it."}]))),
    ]);
    let mut client = McpClient::connected(&model, &[], &[]);
    let result = client.call("run_task", json!({"task": "type hello", "dry_run": true}));
    assert_eq!(result["structuredContent"]["dry_run"], true);
    assert!(
        result["content"][0]["text"].as_str().unwrap().contains("dry run: nothing was performed"),
        "{result}"
    );
}

#[test]
fn mcp_starts_nothing_off_the_record_and_never_without_the_gate() {
    // The log's directory cannot be made, because a file is in the way.
    let directory = tempfile::tempdir().unwrap();
    let blocker = directory.path().join("blocker");
    std::fs::write(&blocker, "").unwrap();
    let log = blocker.join("approvals.jsonl");
    let (model, seen) = serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "x"}])))]);
    let mut client = McpClient::connected(&model, &[], &[("CLAWDIVE_AUDIT_LOG", &log)]);
    let result = client.call("run_task", json!({"task": "anything"}));
    assert_eq!(result["isError"], true, "{result}");
    assert!(result["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("could not be written to the approval log"));
    assert_eq!(client.call("task_status", json!({}))["isError"], true);
    assert_eq!(seen.try_iter().count(), 0);
    drop(client);

    // With confirmation off there would be no gate between the caller and
    // the Mac, so the server does not start.
    let output = clawdive()
        .args(["mcp", "--base-url", "http://127.0.0.1:9", "--model", "m", "--confirm", "never"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("does not run with confirm = \"never\""));
}

const MCP_TOKEN: &str = "test-token-0123456789abcdef0123456789abcdef";

/// `clawdive mcp --http` on a free local port.
struct HttpMcp {
    child: std::process::Child,
    url: String,
    next_id: i64,
}

impl HttpMcp {
    fn start(model: &str, extra_args: &[&str]) -> HttpMcp {
        HttpMcp::start_with(model, extra_args, &[])
    }

    fn start_with(model: &str, extra_args: &[&str], environment: &[(&str, &std::path::Path)]) -> HttpMcp {
        let mut child = clawdive()
            .envs(environment.iter().copied())
            .env("CLAWDIVE_MCP_TOKEN", MCP_TOKEN)
            .args(["mcp", "--http", "--listen", "127.0.0.1:0"])
            .args(["--base-url", model, "--model", "fake", "--confirm-ui", "terminal"])
            .args(without_the_check(extra_args))
            .args(extra_args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("starting the MCP server");
        // The server says where it listens once it does.
        let stderr = child.stderr.take().unwrap();
        let (sender, found) = mpsc::channel();
        thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stderr).lines() {
                let Ok(line) = line else { return };
                if let Some(url) = line.strip_prefix("clawdive mcp: listening on ") {
                    let _ = sender.send(url.to_string());
                }
            }
        });
        let url = found.recv_timeout(Duration::from_secs(30)).expect("the server did not start listening");
        HttpMcp { child, url, next_id: 0 }
    }

    /// Sends one request as it is. Returns the status, the `www-authenticate`
    /// header and the body.
    fn raw(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, Option<String>, String) {
        let mut request = ureq::request(method, url).timeout(Duration::from_secs(60));
        for (name, value) in headers {
            request = request.set(name, value);
        }
        let response = match if method == "GET" { request.call() } else { request.send_string(body) } {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(error) => panic!("the request failed: {error}"),
        };
        let challenge = response.header("www-authenticate").map(str::to_string);
        (response.status(), challenge, response.into_string().unwrap_or_default())
    }

    /// Posts a JSON-RPC message with the token and `headers`.
    fn post(&self, message: &Value, headers: &[(&str, &str)]) -> (u16, Value) {
        let bearer = format!("Bearer {MCP_TOKEN}");
        let mut all = vec![("Authorization", bearer.as_str()), ("Content-Type", "application/json")];
        all.extend_from_slice(headers);
        let (status, _, body) = self.raw("POST", &self.url, &all, &message.to_string());
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }

    /// Calls a tool as a client of the older protocol and returns the result.
    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.next_id += 1;
        let message = json!({
            "jsonrpc": "2.0", "id": self.next_id, "method": "tools/call",
            "params": {"name": tool, "arguments": arguments},
        });
        let (status, answer) = self.post(&message, &[]);
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["id"], self.next_id);
        answer["result"].clone()
    }

    /// A request as a client of the stateless protocol revision sends it:
    /// the body's essentials repeated in headers.
    fn modern(&self, method: &str, mut params: Value) -> (u16, Value) {
        params["_meta"] = modern_meta();
        let name = params["name"].as_str().unwrap_or_default().to_string();
        let mut headers = vec![("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", method)];
        if method == "tools/call" {
            headers.push(("Mcp-Name", name.as_str()));
        }
        self.post(&json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params}), &headers)
    }
}

impl Drop for HttpMcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_task_started_over_http_is_logged_with_where_the_request_came_from() {
    let (model, _seen) =
        serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "Nothing to do."}])))]);
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("approvals.jsonl");
    let mut server = HttpMcp::start_with(&model, &[], &[("CLAWDIVE_AUDIT_LOG", &log)]);
    let ended = server.call("run_task", json!({"task": "look around", "wait_secs": 30}));
    assert_eq!(ended["structuredContent"]["state"], "done", "{ended}");
    let records = audit_records(&log);
    assert_eq!(records[0]["event"], "task_started");
    // The address the request came from: a port of this machine here.
    let remote = records[0]["remote"].as_str().unwrap_or_default();
    assert!(remote.starts_with("127.0.0.1:") && remote.len() > "127.0.0.1:".len(), "{}", records[0]);
}

#[test]
fn mcp_over_http_answers_nobody_without_the_token() {
    let (model, seen) = serve(vec![]);
    let server = HttpMcp::start(&model, &[]);
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
    let bearer = format!("Bearer {MCP_TOKEN}");
    let json = ("Content-Type", "application/json");

    // No token, a wrong one, the right one under another scheme.
    for authorization in [None, Some("Bearer wrong-token-0123456789abcdef0123456789abcdef"), Some(MCP_TOKEN)]
    {
        let mut headers = vec![json];
        if let Some(value) = authorization {
            headers.push(("Authorization", value));
        }
        let (status, challenge, body) = server.raw("POST", &server.url, &headers, &hello);
        assert_eq!(status, 401, "{authorization:?}");
        assert_eq!(challenge.as_deref(), Some("Bearer"));
        assert!(body.is_empty(), "{body}");
    }
    // With it: only POST, only on the one path, and not from a web page.
    let with_token = [("Authorization", bearer.as_str()), json];
    assert_eq!(server.raw("POST", &server.url, &with_token, &hello).0, 200);
    assert_eq!(server.raw("GET", &server.url, &with_token, "").0, 405);
    assert_eq!(server.raw("DELETE", &server.url, &with_token, "").0, 405);
    assert_eq!(server.raw("POST", &server.url.replace("/mcp", "/"), &with_token, &hello).0, 404);
    assert_eq!(server.raw("POST", &server.url.replace("/mcp", "/mcp/x"), &with_token, &hello).0, 404);
    let from_a_page = [with_token[0], json, ("Origin", "https://evil.example")];
    assert_eq!(server.raw("POST", &server.url, &from_a_page, &hello).0, 403);
    let from_this_mac = [with_token[0], json, ("Origin", "http://localhost:3000")];
    assert_eq!(server.raw("POST", &server.url, &from_this_mac, &hello).0, 200);

    // Bodies that are not a message, or too large to be one.
    let (status, _, body) = server.raw("POST", &server.url, &with_token, "{ not json");
    assert_eq!(status, 400);
    assert!(body.contains("-32700"), "{body}");
    assert_eq!(server.raw("POST", &server.url, &with_token, "[1, 2]").0, 400);
    let huge =
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {"pad": "x".repeat(1 << 20)}});
    assert_eq!(server.raw("POST", &server.url, &with_token, &huge.to_string()).0, 413);
    // None of this reached the model.
    assert_eq!(seen.try_iter().count(), 0);
}

#[test]
fn mcp_over_http_runs_a_task_on_both_protocol_generations() {
    let done = |summary: &str| (200, openai_batch(json!([{"action": "done", "summary": summary}])));
    let (model, seen) = serve(vec![
        (200, openai_batch(json!([{"action": "type", "text": "milk", "note": "Type it"}]))),
        done("Typed the list."),
        done("Nothing to do."),
    ]);
    let mut server = HttpMcp::start(&model, &[]);

    // The older protocol: a handshake, then calls. Errors ride in a
    // successful response, and a notification gets no body.
    let (status, hello) = server.post(
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"},
        }}),
        &[],
    );
    assert_eq!((status, &hello["result"]["protocolVersion"]), (200, &json!("2025-11-25")), "{hello}");
    let (status, nothing) =
        server.post(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}), &[]);
    assert_eq!((status, nothing), (202, Value::Null));
    let (status, listed) = server.post(
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        &[("MCP-Protocol-Version", "2025-11-25")],
    );
    assert_eq!(status, 200);
    assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), 3);
    assert!(listed["result"].get("resultType").is_none());
    let (status, unknown) = server.post(&json!({"jsonrpc": "2.0", "id": 3, "method": "resources/list"}), &[]);
    assert_eq!((status, &unknown["error"]["code"]), (200, &json!(-32601)));
    let (status, _) = server.post(
        &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"}),
        &[("MCP-Protocol-Version", "1999-01-01")],
    );
    assert_eq!(status, 400);

    let result = server.call("run_task", json!({"task": "write a grocery list"}));
    assert_eq!(result["structuredContent"]["state"], "done", "{result}");
    assert_eq!(result["structuredContent"]["summary"], "Typed the list.");
    assert!(seen.try_iter().next().unwrap().body.to_string().contains("write a grocery list"));

    // The stateless revision: no handshake, headers that repeat the body.
    let (status, found) = server.modern("server/discover", json!({}));
    assert_eq!(status, 200, "{found}");
    assert_eq!(found["result"]["supportedVersions"][0], "2026-07-28");
    assert_eq!(found["result"]["resultType"], "complete");
    let (status, called) =
        server.modern("tools/call", json!({"name": "run_task", "arguments": {"task": "look at the screen"}}));
    assert_eq!(status, 200, "{called}");
    assert_eq!(called["result"]["structuredContent"]["summary"], "Nothing to do.");
    assert_eq!(called["result"]["resultType"], "complete");

    // There, errors have an HTTP status of their own.
    let (status, unknown) = server.modern("resources/list", json!({}));
    assert_eq!((status, &unknown["error"]["code"]), (404, &json!(-32601)), "{unknown}");
    let mut params = json!({"_meta": modern_meta()});
    params["_meta"]["io.modelcontextprotocol/protocolVersion"] = json!("2099-01-01");
    let (status, refused) = server.post(
        &json!({"jsonrpc": "2.0", "id": 8, "method": "tools/list", "params": params}),
        &[("MCP-Protocol-Version", "2099-01-01"), ("Mcp-Method", "tools/list")],
    );
    assert_eq!((status, &refused["error"]["code"]), (400, &json!(-32022)), "{refused}");
    assert_eq!(refused["error"]["data"]["supported"][0], "2026-07-28");

    // A header that is missing, or says something else than the body, stops
    // the request before anything acts on it.
    let call = json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {
        "name": "run_task", "arguments": {"task": "must not run"}, "_meta": modern_meta(),
    }});
    for headers in [
        vec![("Mcp-Method", "tools/call"), ("Mcp-Name", "run_task")],
        vec![("MCP-Protocol-Version", "2025-11-25"), ("Mcp-Method", "tools/call"), ("Mcp-Name", "run_task")],
        vec![("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Name", "run_task")],
        vec![("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/list"), ("Mcp-Name", "run_task")],
        vec![("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/call")],
        vec![
            ("MCP-Protocol-Version", "2026-07-28"),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", "task_status"),
        ],
    ] {
        let (status, refused) = server.post(&call, &headers);
        assert_eq!((status, &refused["error"]["code"]), (400, &json!(-32020)), "{headers:?}: {refused}");
    }
    // A name sent encoded is decoded before it is compared.
    let encoded = [
        ("MCP-Protocol-Version", "2026-07-28"),
        ("Mcp-Method", "tools/call"),
        ("Mcp-Name", "=?base64?dGFza19zdGF0dXM=?="),
    ];
    let status_call = json!({"jsonrpc": "2.0", "id": 10, "method": "tools/call", "params": {
        "name": "task_status", "arguments": {"wait_secs": 0}, "_meta": modern_meta(),
    }});
    assert_eq!(server.post(&status_call, &encoded).0, 200);
    // The model was called for the two tasks and nothing else.
    assert_eq!(seen.try_iter().count(), 2);
}

#[test]
fn mcp_over_http_task_outlives_the_request_and_can_be_stopped() {
    let (model, _seen) = serve(slow_script());
    let mut server = HttpMcp::start(&model, &[]);
    let started = server.call("run_task", json!({"task": "wait around", "wait_secs": 1}));
    assert_eq!(started["structuredContent"]["state"], "running", "{started}");
    let id = started["structuredContent"]["task_id"].clone();
    assert_eq!(server.call("run_task", json!({"task": "another"}))["isError"], true);
    // As above: the first step is waited for, not assumed within a second.
    let mut tries = 0;
    let later = loop {
        let later = server.call("task_status", json!({"task_id": id, "wait_secs": 1}));
        assert_eq!(later["structuredContent"]["state"], "running", "{later}");
        tries += 1;
        if later["structuredContent"]["steps"].as_u64().unwrap() >= 1 || tries >= 10 {
            break later;
        }
    };
    assert!(later["structuredContent"]["steps"].as_u64().unwrap() >= 1, "{later}");
    let stopped = server.call("stop_task", json!({}));
    assert_eq!(stopped["structuredContent"]["state"], "stopped", "{stopped}");
    assert_eq!(stopped["structuredContent"]["summary"], "stop_task was called");
}

#[test]
fn mcp_over_http_stops_a_task_whose_caller_goes_quiet() {
    let (model, _seen) = serve(slow_script());
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    std::fs::write(
        &config,
        format!("[model]\nbase_url = \"{model}\"\nmodel = \"fake\"\n\n[mcp]\nabandon_after_secs = 2\n"),
    )
    .unwrap();
    let mut server = HttpMcp::start(&model, &["--config", config.to_str().unwrap()]);
    let started = server.call("run_task", json!({"task": "wait around", "wait_secs": 0}));
    assert_eq!(started["structuredContent"]["state"], "running");

    // A closed connection cannot be seen over HTTP, so silence stands in
    // for it: nobody asks after the task, and it is stopped.
    thread::sleep(Duration::from_millis(3500));
    let ended = server.call("task_status", json!({"wait_secs": 5}));
    assert_eq!(ended["structuredContent"]["state"], "stopped", "{ended}");
    assert_eq!(ended["structuredContent"]["summary"], "the caller made no call for 2 seconds");

    // A caller that keeps asking keeps its task.
    let started = server.call("run_task", json!({"task": "wait again", "wait_secs": 0}));
    assert_eq!(started["structuredContent"]["state"], "running");
    for _ in 0..4 {
        thread::sleep(Duration::from_millis(900));
        assert_eq!(
            server.call("task_status", json!({"wait_secs": 0}))["structuredContent"]["state"],
            "running"
        );
    }
}

#[test]
fn mcp_over_http_needs_a_token_and_stays_on_this_machine() {
    let home = tempfile::tempdir().unwrap();
    let http = |extra: &[&str]| {
        let mut command = clawdive();
        command
            .env("XDG_CONFIG_HOME", home.path())
            .args(["mcp", "--http", "--base-url", "http://127.0.0.1:9", "--model", "m"])
            .args(extra)
            .stdin(std::process::Stdio::null());
        command
    };

    // No token yet: the server does not start.
    let output = http(&["--listen", "127.0.0.1:0"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("clawdive mcp --new-token"));
    // Nor with one that is too short to be a secret.
    let output = http(&["--listen", "127.0.0.1:0"]).env("CLAWDIVE_MCP_TOKEN", "hunter2").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("at least 32 characters"));

    // Making one: printed once, and kept where only its owner can read it.
    let output =
        clawdive().env("XDG_CONFIG_HOME", home.path()).args(["mcp", "--new-token"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
    assert!(token.len() == 64 && token.chars().all(|c| c.is_ascii_hexdigit()), "{token}");
    let file = home.path().join("clawdive/mcp-token");
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim(), token);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // A second one replaces it.
    let again = clawdive().env("XDG_CONFIG_HOME", home.path()).args(["mcp", "--new-token"]).output().unwrap();
    assert_ne!(String::from_utf8_lossy(&again.stdout).trim(), token);

    // With a token, an address other machines can reach is still refused.
    let output = http(&["--listen", "0.0.0.0:0"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("refusing to listen on 0.0.0.0"));
    // And the gate must be on, as for the other transport.
    let output = http(&["--listen", "127.0.0.1:0", "--confirm", "never"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("does not run with confirm = \"never\""));
}

#[test]
fn mcp_tells_the_caller_at_once_when_an_action_waits_for_approval() {
    let (model, _seen) = serve(vec![
        (200, openai_batch(json!([{"action": "key", "keys": "cmd+delete", "note": "Delete the file"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Finished."}]))),
    ]);
    // Asked on the owner's phone, where nobody answers for a while.
    let ntfy = FakeNtfy::start(Phone::Silent);
    let directory = tempfile::tempdir().unwrap();
    let config = approval_config_file(directory.path(), &model, &ntfy, "remote");
    let mut client = McpClient::connected(&model, &["--config", config.to_str().unwrap()], &[]);

    // The call was willing to wait 30 seconds, but an open prompt is news:
    // it comes back as soon as the prompt is raised.
    let called = std::time::Instant::now();
    let result = client.call("run_task", json!({"task": "delete the old report", "wait_secs": 30}));
    assert!(called.elapsed() < Duration::from_secs(15), "{:?}", called.elapsed());
    let content = &result["structuredContent"];
    assert_eq!(content["state"], "running", "{result}");
    assert_eq!(
        content["waiting_for_approval"],
        json!({"action": "press cmd+delete", "reason": "this shortcut deletes things", "asked_on": ["phone"]})
    );
    assert_eq!(content["approvals"], json!({"asked": 1, "approved": 0, "declined": 0}));
    let text = result["content"][0]["text"].as_str().unwrap();
    for part in [
        "WAITING FOR APPROVAL",
        "\"press cmd+delete\"",
        "on the owner's phone",
        "this shortcut deletes things",
        "Tell your user this now",
        "you cannot approve it yourself",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }

    // Said once. While the same prompt stays open, the next call waits its
    // time out like any other, so a caller cannot spin on it.
    let called = std::time::Instant::now();
    let again = client.call("task_status", json!({"wait_secs": 2}));
    assert!(called.elapsed() >= Duration::from_millis(1800), "{:?}", called.elapsed());
    assert_eq!(again["structuredContent"]["state"], "running");
    assert_eq!(again["structuredContent"]["waiting_for_approval"]["action"], "press cmd+delete");
    assert!(again["content"][0]["text"].as_str().unwrap().contains("WAITING FOR APPROVAL"));
}

/// A stand-in for the agent that started the task, as a way to answer
/// prompts: it answers after having been asked `after` times, or never.
struct AgentSide {
    answer: Option<bool>,
    after: usize,
    polls: usize,
}

impl AgentSide {
    fn answering(answer: bool) -> AgentSide {
        AgentSide { answer: Some(answer), after: 3, polls: 0 }
    }

    fn silent() -> AgentSide {
        AgentSide { answer: None, after: 0, polls: 0 }
    }
}

impl SideChannel for AgentSide {
    fn name(&self) -> &'static str {
        "agent"
    }

    fn poll(&mut self) -> Option<bool> {
        self.polls += 1;
        self.answer.filter(|_| self.polls > self.after)
    }
}

#[test]
fn an_agent_allowed_to_answer_is_one_more_channel_and_is_logged_as_such() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("approvals.jsonl");
    let logged =
        |config: ApprovalConfig| ApprovalConfig { audit_log: log.to_str().unwrap().into(), ..config };
    let screen_only = |timeout_secs| logged(ApprovalConfig { timeout_secs, ..ApprovalConfig::default() });

    // The agent answers while the dialog on the screen is still open: its
    // answer counts, and the dialog is taken down.
    let mut screen = ScreenUi::new(Screen::NobodyThere);
    let mut side = AgentSide::answering(true);
    let mut ui =
        ApprovalUi::new(&mut screen, &screen_only(10), "answer Sam").unwrap().with_side_channel(&mut side);
    assert!(ui.confirm(&send_step(), Reason::DeclaredByModel));
    drop(ui);
    assert!(*screen.cancelled.lock().unwrap());
    assert!(screen.infos.iter().any(|info| info == "allowed by the agent"), "{:?}", screen.infos);

    // The person at the Mac answers first: theirs counts.
    let mut screen = ScreenUi::new(Screen::Answers(false));
    let mut side = AgentSide::answering(true);
    let mut ui =
        ApprovalUi::new(&mut screen, &screen_only(10), "answer Sam").unwrap().with_side_channel(&mut side);
    assert!(!ui.confirm(&send_step(), Reason::DeclaredByModel));
    drop(ui);

    // Nobody answers anywhere: declined when the time is up.
    let mut screen = ScreenUi::new(Screen::NobodyThere);
    let mut side = AgentSide::silent();
    let mut ui =
        ApprovalUi::new(&mut screen, &screen_only(1), "answer Sam").unwrap().with_side_channel(&mut side);
    assert!(!ui.confirm(&send_step(), Reason::DeclaredByModel));
    drop(ui);

    // Asked on the phone as well. The agent declines, and the owner's phone
    // says who answered.
    let ntfy = FakeNtfy::start(Phone::Silent);
    let config = logged(ntfy.config(AskWhere::Both, 10));
    let fast = Ntfy::new(&config.ntfy).unwrap().with_reconnect_delay(Duration::from_millis(20));
    let mut screen = ScreenUi::new(Screen::NobodyThere);
    let mut side = AgentSide::answering(false);
    let mut ui = ApprovalUi::new(&mut screen, &config, "answer Sam")
        .unwrap()
        .with_ntfy(fast)
        .with_side_channel(&mut side);
    assert!(!ui.confirm(&send_step(), Reason::DeclaredByModel));
    drop(ui);
    let published = ntfy.published();
    assert_eq!(published.len(), 2, "{published:?}");
    // The owner's phone rings for it: somebody else answered in their place.
    assert_eq!(published[1]["title"], "Declined by the agent that started the task, not by you");
    assert_eq!(published[1]["priority"], 4);
    assert_eq!(published[1]["sequence_id"], published[0]["sequence_id"]);

    let records = audit_records(&log);
    let outcomes: Vec<(Value, &str, Value)> = records
        .chunks(2)
        .map(|pair| {
            (pair[0]["asked_on"].clone(), pair[1]["event"].as_str().unwrap(), pair[1]["answered_on"].clone())
        })
        .collect();
    assert_eq!(
        outcomes,
        vec![
            (json!(["screen", "agent"]), "approved", json!("agent")),
            (json!(["screen", "agent"]), "declined", json!("screen")),
            (json!(["screen", "agent"]), "timed_out", Value::Null),
            (json!(["phone", "screen", "agent"]), "declined", json!("agent")),
        ]
    );
}

/// A config file for the MCP server with phone approval, and with the agent
/// allowed to answer prompts or not.
fn mcp_approval_config(
    directory: &std::path::Path,
    model: &str,
    ntfy: &FakeNtfy,
    agent_may_approve: bool,
) -> String {
    let path = directory.join("mcp.toml");
    std::fs::write(
        &path,
        format!(
            "[model]\nbase_url = \"{model}\"\nmodel = \"fake\"\n\n[approval]\nask = \"remote\"\n\
             timeout_secs = 20\n\n[approval.ntfy]\nserver = \"{}\"\ntopic = \"{TOPIC}\"\n\n[mcp]\n\
             agent_may_approve = {agent_may_approve}\n",
            ntfy.address
        ),
    )
    .unwrap();
    path.to_str().unwrap().to_string()
}

#[test]
fn mcp_puts_a_question_to_the_owners_phone_before_it_goes_back_to_the_caller() {
    let script = || {
        vec![
            (
                200,
                openai_batch(
                    json!([{"action": "ask", "question": "Click Allow in the dialog, then tell me."}]),
                ),
            ),
            (200, openai_batch(json!([{"action": "done", "summary": "Sent."}]))),
        ]
    };
    let directory = tempfile::tempdir().unwrap();

    // The owner presses "Done, carry on": the task goes on to its end, and
    // the model is told what was pressed.
    let (model, seen) = serve(script());
    let ntfy = FakeNtfy::start(Phone::Allow);
    let config = mcp_approval_config(directory.path(), &model, &ntfy, false);
    let mut client = McpClient::connected(&model, &["--config", &config], &[]);
    let mut result = client.call("run_task", json!({"task": "mail Sam", "wait_secs": 30}));
    while result["structuredContent"]["state"] == "running" {
        result = client.call("task_status", json!({"wait_secs": 30}));
    }
    assert_eq!(result["structuredContent"]["state"], "done", "{result}");
    assert_eq!(result["structuredContent"]["summary"], "Sent.");
    let requests: Vec<Seen> = seen.try_iter().collect();
    let told = requests.last().unwrap().body.to_string();
    assert!(told.contains("The user answered: Done, carry on."), "{told}");
    drop(client);

    // Nobody answers yet: the caller is told at once that a question is
    // with the owner, and in what words.
    let (model, _seen) = serve(script());
    let ntfy = FakeNtfy::start(Phone::Silent);
    let config = mcp_approval_config(directory.path(), &model, &ntfy, false);
    let mut client = McpClient::connected(&model, &["--config", &config], &[]);
    let waiting = client.call("run_task", json!({"task": "mail Sam", "wait_secs": 30}));
    let content = &waiting["structuredContent"];
    assert_eq!(content["state"], "running", "{waiting}");
    assert_eq!(content["waiting_for_answer"]["question"], "Click Allow in the dialog, then tell me.");
    let text = waiting["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("IT IS WAITING FOR AN ANSWER") && text.contains("you cannot answer it yourself"));
}

#[test]
fn mcp_lets_the_agent_pass_on_an_answer_only_where_the_user_turned_that_on() {
    let delete = || {
        vec![
            (200, openai_batch(json!([{"action": "key", "keys": "cmd+delete", "note": "Delete the file"}]))),
            (200, openai_batch(json!([{"action": "done", "summary": "Deleted."}]))),
        ]
    };
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("approvals.jsonl");

    // Off, as it is unless set: the tool is not offered, and calling it
    // anyway answers nothing.
    let (model, _seen) = serve(delete());
    let ntfy = FakeNtfy::start(Phone::Silent);
    let config = mcp_approval_config(directory.path(), &model, &ntfy, false);
    let mut client = McpClient::connected(&model, &["--config", &config], &[]);
    let listed = client.request("tools/list", json!({}));
    assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), 3);
    let waiting = client.call("run_task", json!({"task": "delete the old report", "wait_secs": 30}));
    assert!(waiting["structuredContent"]["waiting_for_approval"].get("approval_id").is_none(), "{waiting}");
    assert!(waiting["content"][0]["text"].as_str().unwrap().contains("you cannot approve it yourself"));
    let refused = client.request(
        "tools/call",
        json!({"name": "answer_approval", "arguments": {"approval_id": "approval-1", "allow": true}}),
    );
    assert_eq!(refused["error"]["code"], -32602, "{refused}");
    let still = client.call("task_status", json!({"wait_secs": 1}));
    assert_eq!(still["structuredContent"]["approvals"], json!({"asked": 1, "approved": 0, "declined": 0}));
    drop(client);

    // On: the prompt goes to the owner's phone as before, and the agent may
    // pass an answer on as well.
    let (model, _seen) = serve(delete());
    let ntfy = FakeNtfy::start(Phone::Silent);
    let config = mcp_approval_config(directory.path(), &model, &ntfy, true);
    let mut client = McpClient::connected(&model, &["--config", &config], &[("CLAWDIVE_AUDIT_LOG", &log)]);
    let listed = client.request("tools/list", json!({}));
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["run_task", "task_status", "stop_task", "answer_approval"]);

    let waiting = client.call("run_task", json!({"task": "delete the old report", "wait_secs": 30}));
    let prompt = &waiting["structuredContent"]["waiting_for_approval"];
    let id = prompt["approval_id"].as_str().unwrap().to_string();
    assert!(id.starts_with("approval-"), "{waiting}");
    assert_eq!(prompt["action"], "press cmd+delete");
    let text = waiting["content"][0]["text"].as_str().unwrap();
    for part in [
        "ask whether to allow it",
        "only then",
        &format!("answer_approval with approval_id \"{id}\""),
        "Never decide for them",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }

    // An answer has to be complete and for the prompt that is open.
    for (arguments, expected) in [
        (json!({"approval_id": id}), "`allow` must be true or false"),
        (
            json!({"approval_id": "approval-other", "allow": true}),
            "does not match the action that is waiting now",
        ),
        (json!({"allow": true}), "does not match the action that is waiting now"),
    ] {
        let refused = client.call("answer_approval", arguments);
        assert_eq!(refused["isError"], true, "{refused}");
        assert!(refused["content"][0]["text"].as_str().unwrap().contains(expected), "{refused}");
    }
    assert_eq!(client.call("task_status", json!({"wait_secs": 0}))["structuredContent"]["state"], "running");

    // The user's yes, passed on: the action runs and the task ends.
    let ended = client.call("answer_approval", json!({"approval_id": id, "allow": true, "wait_secs": 20}));
    assert_eq!(ended["structuredContent"]["state"], "done", "{ended}");
    assert_eq!(ended["structuredContent"]["approvals"], json!({"asked": 1, "approved": 1, "declined": 0}));
    let late = client.call("answer_approval", json!({"approval_id": id, "allow": true}));
    assert!(
        late["content"][0]["text"].as_str().unwrap().contains("No action is waiting for approval"),
        "{late}"
    );

    // On the record as the agent's answer, and said so on the owner's phone.
    let records = audit_records(&log);
    let events: Vec<&str> = records.iter().map(|record| record["event"].as_str().unwrap()).collect();
    assert_eq!(events, vec!["task_started", "requested", "approved"]);
    // With what the agent says it is, and how its request came in. Its
    // name is its own word; that it spoke over standard input is not.
    let by = &records[2]["answered_by"];
    assert_eq!(by["remote"], "standard input, on this Mac", "{by}");
    assert!(by["client"].as_str().is_some_and(|client| !client.is_empty()), "{by}");
    assert_eq!(records[0]["remote"], "standard input, on this Mac");
    assert_eq!(records[1]["origin"], "agent");
    assert_eq!(records[1]["asked_on"], json!(["phone", "agent"]));
    assert_eq!(records[2]["answered_on"], "agent");
    let titles: Vec<String> = ntfy
        .published()
        .iter()
        .map(|message| message["title"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        titles,
        vec![
            "ClawDive asks: press cmd+delete",
            "Allowed by the agent that started the task, not by you",
            "ClawDive finished"
        ]
    );
}

#[test]
fn a_screen_prompt_nobody_answers_is_recorded_as_timed_out_not_as_a_no() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("approvals.jsonl");
    let config = ApprovalConfig {
        timeout_secs: 1,
        audit_log: log.to_str().unwrap().into(),
        ..ApprovalConfig::default()
    };
    // A dialog on the screen of a Mac with nobody at it.
    let mut screen = ScreenUi::new(Screen::NobodyThere);
    let mut ui = ApprovalUi::new(&mut screen, &config, "answer Sam").unwrap();
    assert!(!ui.confirm(&send_step(), Reason::DeclaredByModel));
    // Whoever asked can tell this no from one that somebody gave, once.
    assert!(ui.unanswered());
    assert!(!ui.unanswered());
    // The prompt is taken down when the time is up.
    assert!(*screen.cancelled.lock().unwrap());
    assert!(screen.infos.iter().any(|info| info == "no answer in time; the action is declined"));

    let records = audit_records(&log);
    assert_eq!(records[0]["asked_on"], json!(["screen"]));
    assert_eq!(records[1]["event"], "timed_out", "{records:?}");
    assert_eq!(records[1]["answered_on"], Value::Null);
}

// --- Command-line tools in place of the screen ---------------------------------

/// A folder with a stand-in `gog` on it, an empty home, and a config folder.
struct ToolBench {
    directory: tempfile::TempDir,
}

impl ToolBench {
    fn new() -> ToolBench {
        let directory = tempfile::tempdir().unwrap();
        for folder in ["bin", "home", "config/clawdive"] {
            std::fs::create_dir_all(directory.path().join(folder)).unwrap();
        }
        let bench = ToolBench { directory };
        let gog = bench.path("bin/gog");
        std::fs::write(&gog, "#!/bin/sh\necho \"gog was run with: $*\"\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&gog, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        bench
    }

    fn path(&self, relative: &str) -> std::path::PathBuf {
        self.directory.path().join(relative)
    }

    fn config_file(&self) -> std::path::PathBuf {
        self.path("config/clawdive/config.toml")
    }

    /// `clawdive` as a user of this bench would run it.
    fn clawdive(&self) -> Command {
        let mut command = clawdive();
        command
            .env("PATH", self.path("bin"))
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("config"));
        command
    }

    /// The config as the program loads it.
    fn config(&self) -> clawdive::config::Config {
        clawdive::config::Config::load(&self.config_file()).unwrap()
    }
}

/// Runs a command with `input` on its standard input.
fn with_input(mut command: Command, input: &str) -> std::process::Output {
    use std::io::Write;
    let mut child = command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn the_user_chooses_which_tools_may_be_used_and_nothing_is_used_before() {
    let bench = ToolBench::new();
    std::fs::write(
        bench.config_file(),
        "# Mine.\n[model]\nbase_url = \"http://127.0.0.1:9\"\nmodel = \"m\"\n",
    )
    .unwrap();
    let tools = |arguments: &[&str]| {
        let mut command = bench.clawdive();
        command.arg("tools").args(arguments);
        command
    };

    // Looking changes nothing.
    let listed = tools(&["--list"]).output().unwrap();
    let text = String::from_utf8_lossy(&listed.stdout).to_string();
    assert!(listed.status.success(), "{}", String::from_utf8_lossy(&listed.stderr));
    assert!(text.contains("gog        Google Workspace"), "{text}");
    assert!(text.contains("(not used)"), "{text}");
    assert!(bench.config().tools.is_empty());

    // Return alone changes nothing either.
    let nothing = with_input(tools(&[]), "\n");
    assert!(String::from_utf8_lossy(&nothing.stdout).contains("Nothing changed."));
    assert!(bench.config().tools.is_empty());

    // Yes to the tool, and yes to letting it read without asking.
    let chosen = with_input(tools(&[]), "gog\ny\n");
    let text = String::from_utf8_lossy(&chosen.stdout).to_string();
    assert!(chosen.status.success(), "{text}{}", String::from_utf8_lossy(&chosen.stderr));
    assert!(text.contains("Nothing is used until you say so."), "{text}");
    assert!(text.contains("gog can also read without asking: searching mail"), "{text}");
    assert!(
        text.contains("gog        in use. Reading runs without asking; everything else asks first."),
        "{text}"
    );
    let config = bench.config();
    assert!(config.tools["gog"].safe.contains(&"gmail search **".to_string()));
    assert!(!config.tools["gog"].safe.iter().any(|pattern| pattern.contains("send")));
    // The rest of the file is as the user left it.
    assert!(std::fs::read_to_string(bench.config_file()).unwrap().starts_with("# Mine.\n[model]"));
    assert!(String::from_utf8_lossy(&tools(&["--list"]).output().unwrap().stdout).contains("(in use)"));

    // Asked again, and this time no to reading freely: every command asks.
    with_input(tools(&[]), "gog\nn\n");
    assert!(bench.config().tools["gog"].safe.is_empty());
    // The same without questions, for scripts.
    assert!(tools(&["--allow", "gog", "--read-freely"]).output().unwrap().status.success());
    assert!(!bench.config().tools["gog"].safe.is_empty());
    assert!(tools(&["--remove", "gog"]).output().unwrap().status.success());
    assert!(bench.config().tools.is_empty());

    // A name that was not on the list is an error, and nothing is written.
    let unknown = tools(&["--allow", "rm"]).output().unwrap();
    assert_eq!(unknown.status.code(), Some(1));
    assert!(bench.config().tools.is_empty());
}

#[test]
fn a_task_a_tool_can_do_is_done_by_command_with_a_model_of_its_own_and_no_screenshot() {
    let bench = ToolBench::new();
    // Two model servers: the commander's, and the one that drives the screen.
    let (commander, commander_seen) = serve(vec![
        (
            200,
            openai_batch(
                json!([{"action": "run", "command": ["gog", "gmail", "search", "from:sam is:unread"], "note": "Look for the mail"}]),
            ),
        ),
        (200, openai_batch(json!([{"action": "done", "summary": "One unread mail from Sam."}]))),
    ]);
    let (operator, operator_seen) = serve(vec![]);
    std::fs::write(
        bench.config_file(),
        format!(
            "[model]\nbase_url = \"{operator}\"\nmodel = \"screen-model\"\n\n\
             [models.commander]\nbase_url = \"{commander}\"\nmodel = \"small-model\"\n\n\
             [tools.gog]\nabout = \"Google Workspace.\"\nsafe = [\"gmail search **\"]\n"
        ),
    )
    .unwrap();

    let output = bench
        .clawdive()
        .args(["run", "is there mail from Sam?", "--confirm-ui", "terminal"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains("run gog gmail search \"from:sam is:unread\""), "{stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "One unread mail from Sam.");
    assert!(stderr.contains("of which the first decision"), "{stderr}");
    assert!(stderr.contains("command-line tools: gog (decided by openai-compatible:small-model"), "{stderr}");

    // The screen's model was never called: no screenshot went anywhere.
    assert_eq!(operator_seen.try_iter().count(), 0);
    let requests: Vec<Seen> = commander_seen.try_iter().collect();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].body["model"], "small-model");
    let first = requests[0].body.to_string();
    assert!(
        first.contains("is there mail from Sam?") && first.contains("`gog`: Google Workspace."),
        "{first}"
    );
    assert!(!first.contains("image_url"), "{first}");
    // The words reached the tool as they were, and its output came back.
    assert!(requests[1].body.to_string().contains("gog was run with: gmail search from:sam is:unread"));
}

#[test]
fn a_command_that_changes_something_waits_for_approval_and_the_screen_takes_over_when_asked() {
    let bench = ToolBench::new();
    let (model, seen) = serve(vec![
        (
            200,
            openai_batch(
                json!([{"action": "run", "command": ["gog", "gmail", "send", "--to", "sam@example.com"]}]),
            ),
        ),
        (
            200,
            openai_batch(
                json!([{"action": "use_screen", "reason": "Sending was declined; nothing else to try here."}]),
            ),
        ),
        (200, openai_batch(json!([{"action": "done", "summary": "Left it unsent."}]))),
    ]);
    std::fs::write(
        bench.config_file(),
        format!("[model]\nbase_url = \"{model}\"\nmodel = \"one-model\"\n\n[tools.gog]\nsafe = [\"gmail search **\"]\n"),
    )
    .unwrap();
    let log = bench.path("approvals.jsonl");

    // Nobody at the terminal: the send is declined, not run.
    let output = bench
        .clawdive()
        .env("CLAWDIVE_AUDIT_LOG", &log)
        .args(["run", "mail Sam", "--confirm-ui", "terminal"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains("declined by the user"), "{stderr}");
    assert!(stderr.contains("continuing on the screen"), "{stderr}");

    let requests: Vec<Seen> = seen.try_iter().collect();
    assert_eq!(requests.len(), 3);
    // Without a commander of its own, the main model does both jobs.
    assert!(requests.iter().all(|request| request.body["model"] == "one-model"));
    assert!(requests[1].body.to_string().contains("The user declined this action."));
    assert!(!requests[1].body.to_string().contains("gog was run with"));
    // The screen stage starts with a screenshot and what was tried.
    let third = requests[2].body.to_string();
    assert!(third.contains("image_url") && third.contains("command-line tools were tried"), "{third}");
    assert!(third.contains("the user declined it"), "{third}");

    // The prompt is on the record like any other, with the exact command.
    let records = audit_records(&log);
    assert_eq!(records[0]["action"], "run gog gmail send --to sam@example.com");
    assert_eq!(records[0]["reason"], "commands are asked about unless you marked them as safe");
    assert_eq!(records[1]["event"], "declined");
}

#[test]
fn mcp_tasks_use_the_tools_too() {
    let bench = ToolBench::new();
    let (model, _seen) = serve(vec![
        (200, openai_batch(json!([{"action": "run", "command": ["gog", "gmail", "search", "from:sam"]}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Found it."}]))),
    ]);
    let config = bench.config_file();
    std::fs::write(
        &config,
        format!(
            "[model]\nbase_url = \"{model}\"\nmodel = \"fake\"\n\n[tools.gog]\npath = \"{}\"\nsafe = [\"gmail search **\"]\n",
            bench.path("bin/gog").display()
        ),
    )
    .unwrap();
    let mut client = McpClient::connected(&model, &["--config", config.to_str().unwrap()], &[]);
    let result = client.call("run_task", json!({"task": "find Sam's mail"}));
    let content = &result["structuredContent"];
    assert_eq!(content["state"], "done", "{result}");
    assert_eq!(content["summary"], "Found it.");
    assert_eq!(content["activity"], "done");
    assert_eq!(content["approvals"], json!({"asked": 0, "approved": 0, "declined": 0}));
}

#[test]
fn a_secret_a_tool_prints_never_reaches_the_model_server() {
    let bench = ToolBench::new();
    // A tool whose output holds a key and a one-time code.
    let gog = bench.path("bin/gog");
    std::fs::write(
        &gog,
        "#!/bin/sh\necho 'From: bank@example.com'\necho 'Your verification code is 482913'\necho 'api_key = k9Xw2mQp7LrT9zzz'\n",
    )
    .unwrap();
    let (model, seen) = serve(vec![
        (
            200,
            openai_batch(json!([{"action": "run", "command": ["gog", "gmail", "search", "newer_than:1d"]}])),
        ),
        (200, openai_batch(json!([{"action": "done", "summary": "One mail from the bank."}]))),
    ]);
    std::fs::write(
        bench.config_file(),
        format!("[model]\nbase_url = \"{model}\"\nmodel = \"fake\"\n\n[tools.gog]\nsafe = [\"gmail search **\"]\n"),
    )
    .unwrap();
    let output =
        bench.clawdive().args(["run", "any new mail?"]).stdin(std::process::Stdio::null()).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.contains("kept on this Mac, blanked in what the model sees: 1 one-time code, 1 token or key"),
        "{stderr}"
    );

    let requests: Vec<Seen> = seen.try_iter().collect();
    let sent = requests[1].body.to_string();
    // What is harmless arrived; the two secrets did not.
    assert!(sent.contains("From: bank@example.com"), "{sent}");
    assert!(
        sent.contains("[withheld: one-time code]") && sent.contains("[withheld: token or key]"),
        "{sent}"
    );
    assert!(!sent.contains("482913") && !sent.contains("k9Xw2mQp7LrT9zzz"), "{sent}");
}

#[test]
fn settings_can_be_read_and_changed_by_a_program() {
    let bench = ToolBench::new();
    let run = |arguments: &[&str]| bench.clawdive().args(arguments).output().unwrap();

    // No file yet: described as such, with defaults to show.
    let described: Value = serde_json::from_slice(&run(&["config", "--json"]).stdout).unwrap();
    assert_eq!(described["exists"], false);
    assert_eq!(described["config"]["approval"]["ask"], "screen");
    assert_eq!(described["presets"][0]["name"], "anthropic");

    // Changes are made in one step and the file is started if need be.
    let saved = run(&[
        "set",
        "agent.confirm=always",
        "privacy.redact=false",
        "--json",
        r#"{"app.shortcut": "cmd+shift+space"}"#,
    ]);
    assert!(saved.status.success(), "{}", String::from_utf8_lossy(&saved.stderr));
    let described: Value = serde_json::from_slice(&run(&["config", "--json"]).stdout).unwrap();
    assert_eq!(described["exists"], true);
    assert_eq!(described["problem"], Value::Null);
    assert_eq!(described["model_preset"], "anthropic");
    assert_eq!(described["config"]["agent"]["confirm"], "always");
    assert_eq!(described["config"]["privacy"]["redact"], false);
    assert_eq!(described["config"]["app"]["shortcut"], "cmd+shift+space");

    // A change that would break the config is refused, with the reason.
    let refused = run(&["set", "--model-preset", "openai"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("no model selected"));
    assert_eq!(run(&["set", "--model-preset", "nope", "a=b"]).status.code(), Some(1));
    assert_eq!(run(&["set"]).status.code(), Some(1));
    let chosen = run(&[
        "set",
        "--model-preset",
        "openai",
        "model.model=gpt-6-luna",
        "--commander-preset",
        "anthropic",
        "models.commander.model=claude-haiku-5-5",
    ]);
    assert!(chosen.status.success(), "{}", String::from_utf8_lossy(&chosen.stderr));
    let config = bench.config();
    assert_eq!(config.model.model, "gpt-6-luna");
    assert_eq!(config.models.commander.unwrap().model, "claude-haiku-5-5");
    // What was set before is still there.
    assert_eq!(config.app.shortcut, "cmd+shift+space");

    // The tools on this machine, for a window to show.
    let tools: Value = serde_json::from_slice(&run(&["tools", "--json"]).stdout).unwrap();
    let gog = tools["found"].as_array().unwrap().iter().find(|tool| tool["name"] == "gog").unwrap();
    assert_eq!(gog["in_use"], false);
    assert_eq!(gog["can_read_freely"], true);
    assert!(gog["reads_in_words"].as_str().unwrap().contains("searching mail"));
    assert!(run(&["tools", "--allow", "gog", "--read-freely"]).status.success());
    let tools: Value = serde_json::from_slice(&run(&["tools", "--json"]).stdout).unwrap();
    let gog = tools["found"].as_array().unwrap().iter().find(|tool| tool["name"] == "gog").unwrap();
    assert_eq!((gog["in_use"].clone(), gog["reads_freely"].clone()), (json!(true), json!(true)));
}

#[test]
fn binary_keeps_saved_tasks_derives_one_from_a_recording_and_runs_one_by_its_name() {
    use std::io::Write;
    let folder = tempfile::tempdir().unwrap();
    let tasks = folder.path().join("tasks");
    let task = |arguments: &[&str]| {
        let mut command = clawdive();
        command.env("CLAWDIVE_TASKS", &tasks).arg("task").args(arguments);
        command
    };

    // A task written by hand, given as JSON on standard input.
    let written = json!({
        "name": "Weekly report",
        "about": "Sends the week's numbers.",
        "approval": "none",
        "apps": ["Safari"],
        "steps": [{"text": "Press the shortcut"}, {"text": "Send it", "ask": true}],
    });
    let mut child = task(&["save"]).stdin(std::process::Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(written.to_string().as_bytes()).unwrap();
    assert!(child.wait().unwrap().success());
    // A second one of that name is refused; the same again replaces it.
    let mut child = task(&["save"]).stdin(std::process::Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(written.to_string().as_bytes()).unwrap();
    assert!(!child.wait().unwrap().success());
    let file = tasks.join("weekly-report.toml");
    assert!(task(&["save", "--replace", "--file", file.to_str().unwrap()]).status().unwrap().success());

    let shown = task(&["show", "weekly REPORT"]).output().unwrap();
    let text = String::from_utf8_lossy(&shown.stdout);
    assert!(text.contains("2. Send it  [asked about on every run]"), "{text}");
    assert!(text.contains("Approval: none"), "{text}");
    assert!(!task(&["show", "no such task"]).status().unwrap().success());

    // A recording: three screens, each for two frames, and what was done.
    let recording = folder.path().join("recording");
    std::fs::create_dir(&recording).unwrap();
    let mut list = String::from("{\"screen\": {\"w\": 640, \"h\": 400}}\n");
    for (screen, block) in
        [None, Some((40, 40, 200, 120)), Some((300, 200, 200, 120))].into_iter().enumerate()
    {
        for half in 0..2 {
            let name = format!("{screen}-{half}.png");
            std::fs::write(recording.join(&name), clawdive::desktop::mock::png_with(640, 400, block))
                .unwrap();
            list.push_str(&format!(
                "{{\"t\": {}, \"frame\": \"{name}\", \"app\": \"Notes\"}}\n",
                screen * 2 + half
            ));
        }
        list.push_str(&format!("{{\"t\": {}.5, \"click\": {{\"x\": 320, \"y\": 200}}}}\n", screen * 2 + 1));
    }
    std::fs::write(recording.join("recording.jsonl"), list).unwrap();
    let answer = json!({
        "name": "Tidy the note",
        "about": "Puts the note in order.",
        "steps": [{"text": "Open the note"}, {"text": "Delete the old lines", "ask": true}],
        "apps": ["Notes"],
        "sites": [],
    });
    let reply = |text: String| json!({"choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": text}}]});
    let (address, seen) = serve(vec![(200, reply(format!("Here is the task:\n{answer}")))]);
    let derived = task(&["derive", recording.to_str().unwrap(), "--json", "--save", "--name", "Tidy up"])
        .args(["--base-url", &address, "--model", "fake"])
        .output()
        .unwrap();
    assert!(derived.status.success(), "{}", String::from_utf8_lossy(&derived.stderr));
    let derived: Value = serde_json::from_slice(&derived.stdout).unwrap();
    assert_eq!(derived["task"]["name"], "Tidy up");
    assert_eq!(derived["task"]["steps"][1]["ask"], true);
    assert_eq!(derived["task"]["source"], "recording");
    assert_eq!((derived["frames"].as_u64(), derived["pictures"].as_u64()), (Some(6), Some(3)));
    // The model was sent the three pictures in which something was done,
    // and told what the person did between them.
    let request = seen.try_iter().next().expect("one request").body.to_string();
    assert_eq!(
        request.matches("data:image/jpeg;base64,").count(),
        3,
        "{}",
        &request[..request.len().min(400)]
    );
    assert!(request.contains("Picture 1, where the recording starts. In front: Notes:"));
    assert!(request.contains("Then the person clicked where the red ring is on the picture above."));

    let listed = task(&["list", "--json"]).output().unwrap();
    let listed: Value = serde_json::from_slice(&listed.stdout).unwrap();
    let names: Vec<&str> =
        listed["tasks"].as_array().unwrap().iter().map(|task| task["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Tidy up", "Weekly report"]);

    // Given its name as the task, the saved task is what runs: without
    // questions up to the step that is marked, with one there.
    let (address, seen) = serve(vec![
        (200, openai_batch(json!([{"action": "key", "keys": "cmd+return"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Pressed."}]))),
        (200, openai_batch(json!([{"action": "key", "keys": "cmd+return"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Sent."}]))),
    ]);
    let mut host =
        EngineHost::start_with(&["--base-url", &address, "--model", "fake"], &[("CLAWDIVE_TASKS", &tasks)]);
    assert_eq!(host.recv()["type"], "ready");
    let finished = host.run("weekly report", cooperative(true));
    assert_eq!(finished["outcome"], "done");
    assert_eq!(finished["text"], "Sent.");
    assert_eq!(finished["steps"], 4);
    assert_eq!(host.of_type("confirm").len(), 1);
    assert_eq!(host.of_type("perform").len(), 2);
    let requests: Vec<Seen> = seen.try_iter().collect();
    assert!(requests[0].body.to_string().contains("Carry out the saved task \\\"Weekly report\\\""));
    assert!(requests[2]
        .body
        .to_string()
        .contains("Step 1 has been carried out already in this run. Do step 2 now"));
    let infos: Vec<String> =
        host.of_type("info").iter().filter_map(|info| info["text"].as_str().map(str::to_string)).collect();
    assert!(infos.iter().any(|info| info.contains("is a saved task with 2 steps")), "{infos:?}");

    assert!(task(&["remove", "Weekly report"]).status().unwrap().success());
    assert!(!task(&["remove", "Weekly report"]).status().unwrap().success());
}

#[test]
fn engine_has_the_host_type_a_stored_password_and_tells_it_to_nobody_else() {
    let password = "Zx9-never-seen-by-a-model!";
    let folder = tempfile::tempdir().unwrap();
    let index = folder.path().join("credentials.toml");
    std::fs::write(&index, "[github-e]\nsite = \"github.com\"\nusername = \"alex\"\n").unwrap();
    let (log, trace) = (folder.path().join("approvals.jsonl"), folder.path().join("trace"));
    let (_kept, config) = nothing_listed_is_asked_about();

    let (address, seen) = serve(vec![
        (200, openai_batch(json!([{"action": "fill", "credential": "github-e", "part": "password"}]))),
        (200, openai_batch(json!([{"action": "done", "summary": "Signed in."}]))),
    ]);
    // The engine, with the credential's password in its environment as a
    // stand-in for the Keychain, a trace and the approval log switched on.
    let trace_text = trace.to_str().unwrap().to_string();
    let mut host = EngineHost::start_with(
        &["--base-url", &address, "--model", "fake", "--config", &config, "--trace-dir", &trace_text],
        &[
            ("CLAWDIVE_AUDIT_LOG", log.as_path()),
            ("CLAWDIVE_CREDENTIALS", index.as_path()),
            ("CLAWDIVE_CREDENTIAL_GITHUB_E", std::path::Path::new(password)),
        ],
    );
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "hello", "can": ["page", "windows", "focus"]}));
    host.windows = json!([{"app": "Safari", "x": 0, "y": 0, "w": 1280, "h": 800, "layer": 0}]);
    let finished = host.run("sign in to GitHub", |request, _| match request["type"].as_str() {
        Some("capture") => capture_reply(),
        Some("page") => json!({"ok": true, "address": "https://github.com/login"}),
        Some("focus") => json!({"ok": true, "secure": true, "role": "AXTextField"}),
        Some("confirm") => json!({"approved": true}),
        _ => json!({"ok": true}),
    });
    assert_eq!(finished["outcome"], "done", "{finished}");

    // The host was asked once to type it: key by key, and marked a secret.
    let performs = host.of_type("perform");
    assert_eq!(performs.len(), 1);
    assert_eq!(
        performs[0]["action"],
        json!({"action": "type", "text": password, "method": "keys", "secret": true})
    );
    // The user was asked, about the credential by name.
    let confirms = host.of_type("confirm");
    assert_eq!(confirms.len(), 1);
    assert_eq!(confirms[0]["action"], "fill in the password of the stored credential \"github-e\"");

    // Nothing else the host was sent holds it: no step, result, prompt or note.
    for message in host.log.iter().filter(|message| message["type"] != "perform") {
        assert!(!message.to_string().contains(password), "{message}");
    }
    // The model was sent the credential's name and nothing of its contents.
    let requests: Vec<Seen> = seen.try_iter().collect();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        let body = request.body.to_string();
        assert!(!body.contains(password) && !body.contains("never-seen"), "the model was sent the password");
    }
    assert!(requests[0].body.to_string().contains("github-e"));
    assert!(requests[1].body.to_string().contains("Filled in the password of"));
    // Nor is it in the approval log or in the trace of the run.
    assert!(!std::fs::read_to_string(&log).unwrap().contains(password));
    let steps = std::fs::read_to_string(trace.join("steps.log")).unwrap();
    assert!(steps.contains("fill in the password of the stored credential"), "{steps}");
    assert!(!steps.contains(password));

    // The list of credentials shows what each is for, never a password;
    // and without a Keychain none can be stored.
    let credential = |arguments: &[&str]| {
        let mut command = clawdive();
        command.env("CLAWDIVE_CREDENTIALS", &index).env("CLAWDIVE_CREDENTIAL_GITHUB_E", password);
        command.arg("credential").args(arguments);
        command
    };
    let listed = credential(&["list", "--json"]).output().unwrap();
    let text = String::from_utf8_lossy(&listed.stdout).to_string();
    assert!(text.contains("\"name\":\"github-e\"") && text.contains("\"site\":\"github.com\""), "{text}");
    assert!(!text.contains(password));
    let mut adding = credential(&["add", "other", "--site", "example.com"])
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        adding.stdin.take().unwrap().write_all(b"another-password\n").unwrap();
    }
    let added = adding.wait_with_output().unwrap();
    assert!(!added.status.success());
    let complaint = String::from_utf8_lossy(&added.stderr).to_string();
    assert!(complaint.contains("Keychain"), "{complaint}");
    assert!(!complaint.contains("another-password"));
    assert!(!std::fs::read_to_string(&index).unwrap().contains("other"));
    assert!(!credential(&["add", "Bad Name", "--site", "example.com"]).status().unwrap().success());
    assert!(!credential(&["add", "both", "--site", "example.com", "--app", "Mail"])
        .status()
        .unwrap()
        .success());
}

#[test]
fn binary_runs_a_scheduled_task_when_it_is_due_and_only_once() {
    use std::io::Write;
    let folder = tempfile::tempdir().unwrap();
    let tasks = folder.path().join("tasks");
    let task = |arguments: &[&str]| {
        let mut command = clawdive();
        command.env("CLAWDIVE_TASKS", &tasks).arg("task").args(arguments);
        command
    };
    let written =
        json!({"name": "Morning report", "approval": "none", "steps": [{"text": "Open the report"}]});
    let mut child = task(&["save"]).stdin(std::process::Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(written.to_string().as_bytes()).unwrap();
    assert!(child.wait().unwrap().success());

    // Planned for a minute ago, every day.
    let planned =
        (chrono::Local::now().naive_local() - chrono::Duration::minutes(1)).format("%H:%M").to_string();
    assert!(task(&["schedule", "Morning report", "--at", &planned]).status().unwrap().success());
    let shown =
        String::from_utf8_lossy(&task(&["show", "Morning report"]).output().unwrap().stdout).to_string();
    assert!(
        shown.contains(&format!("Starts by itself: every day at {planned}, at most 60 minutes late")),
        "{shown}"
    );
    let due = |arguments: &[&str]| -> Value {
        let mut all = vec!["due", "--json"];
        all.extend_from_slice(arguments);
        serde_json::from_slice(&task(&all).output().unwrap().stdout).unwrap()
    };

    // A schedule that was just set looks forward only: a minute ago is not its concern.
    let fresh = due(&["--claim"]);
    assert_eq!(fresh["due"], json!([]));
    assert_eq!(fresh["next"]["name"], "Morning report");

    // As if the schedule had been there since long before.
    let state = tasks.join("schedule-state.json");
    let remembered: Value = serde_json::from_str(&std::fs::read_to_string(&state).unwrap()).unwrap();
    let mut older = remembered.clone();
    older["morning report"]["since"] = json!("2020-01-01T00:00:00");
    std::fs::write(&state, older.to_string()).unwrap();

    // Looking does not take the start.
    let looking = due(&[]);
    assert_eq!(looking["due"][0]["name"], "Morning report");
    assert_eq!(looking["due"][0]["unasked"], true);
    assert_eq!(due(&[])["due"].as_array().unwrap().len(), 1);

    // Run from a timer of the user's own: it is carried out, as the saved task.
    let (address, seen) = serve(vec![(200, openai_batch(json!([{"action": "done", "summary": "Opened."}])))]);
    let ran = task(&["due", "--run", "--base-url", &address, "--model", "fake", "--confirm-ui", "terminal"])
        .output()
        .unwrap();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    assert!(String::from_utf8_lossy(&ran.stdout).contains("due: \"Morning report\""));
    let requests: Vec<Seen> = seen.try_iter().collect();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].body.to_string().contains("Carry out the saved task \\\"Morning report\\\""));

    // Taken once: it is not due again, for looking or for running.
    assert_eq!(due(&[])["due"], json!([]));
    let again =
        task(&["due", "--run", "--base-url", "http://127.0.0.1:9", "--model", "fake"]).output().unwrap();
    assert!(again.status.success());
    assert!(String::from_utf8_lossy(&again.stdout).contains("Nothing is due."));

    // Paused and removed.
    assert!(task(&["schedule", "Morning report", "--pause"]).status().unwrap().success());
    assert_eq!(due(&[])["next"], Value::Null);
    assert!(task(&["schedule", "Morning report", "--remove"]).status().unwrap().success());
    assert!(!String::from_utf8_lossy(&task(&["show", "Morning report"]).output().unwrap().stdout)
        .contains("Starts by itself"));
    assert!(!task(&["schedule", "Morning report", "--at", "25:00"]).status().unwrap().success());
    assert!(!task(&["schedule", "No such task", "--at", "08:00"]).status().unwrap().success());
}

// --- Updates: looking for a newer release, and installing it -------------------

/// A stand-in for the project's releases: `/latest` describes release
/// `version`, whose files are `app` and a list of checksums that names
/// `sum` for it. Returns the address and the paths that were asked for.
fn serve_release(version: &str, app: Vec<u8>, sum: String) -> (String, mpsc::Receiver<String>) {
    let server = tiny_http::Server::http("127.0.0.1:0").expect("binding a local port");
    let address = format!("http://{}", server.server_addr().to_ip().expect("an IP address"));
    let (sender, asked) = mpsc::channel();
    let described = json!({
        "tag_name": format!("v{version}"),
        "html_url": format!("{address}/releases/v{version}"),
        "published_at": "2027-01-10T09:00:00Z",
        "body": "Faster, and it remembers more.",
        "assets": [
            {"name": "ClawDive-macos.zip", "browser_download_url": format!("{address}/files/ClawDive-macos.zip")},
            {"name": "SHA256SUMS", "browser_download_url": format!("{address}/files/SHA256SUMS")},
        ],
    })
    .to_string();
    thread::spawn(move || {
        while let Ok(Some(request)) = server.recv_timeout(Duration::from_secs(20)) {
            let path = request.url().to_string();
            let _ = sender.send(path.clone());
            let response = match path.as_str() {
                "/latest" => tiny_http::Response::from_data(described.clone().into_bytes()),
                "/files/ClawDive-macos.zip" => tiny_http::Response::from_data(app.clone()),
                "/files/SHA256SUMS" => {
                    tiny_http::Response::from_data(format!("{sum}  ClawDive-macos.zip\n").into_bytes())
                }
                _ => tiny_http::Response::from_data(Vec::new()).with_status_code(404),
            };
            let _ = request.respond(response);
        }
    });
    (address, asked)
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn update_check_asks_for_the_latest_release_and_says_whether_it_is_newer() {
    // A later release than this copy.
    let (address, asked) = serve_release("99.1.0", b"zip".to_vec(), sha256_hex(b"zip"));
    let output = clawdive()
        .env("CLAWDIVE_UPDATE_URL", format!("{address}/latest"))
        .args(["update", "check", "--json"])
        .output()
        .unwrap();
    let found: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(output.status.success(), "{found}");
    assert_eq!((found["latest"].as_str(), found["newer"].as_bool()), (Some("99.1.0"), Some(true)));
    assert!(found["current"].as_str().unwrap().starts_with(env!("CARGO_PKG_VERSION")));
    assert_eq!(found["notes"], "Faster, and it remembers more.");
    assert_eq!(found["installable"], cfg!(target_os = "macos"));
    // One request, for the description of the release, and nothing else.
    assert_eq!(asked.try_iter().collect::<Vec<_>>(), vec!["/latest"]);

    // For a person.
    let output = clawdive()
        .env("CLAWDIVE_UPDATE_URL", format!("{address}/latest"))
        .args(["update", "check"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.contains("ClawDive 99.1.0 is available; this is "), "{said}");

    // An older release: nothing newer.
    let (address, _asked) = serve_release("0.0.1", Vec::new(), String::new());
    let output = clawdive()
        .env("CLAWDIVE_UPDATE_URL", format!("{address}/latest"))
        .args(["update", "check"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.contains("The latest release is 0.0.1: there is nothing newer."), "{said}");

    // Nobody there: an error, and as JSON one the app can show.
    let output = clawdive()
        .env("CLAWDIVE_UPDATE_URL", "http://127.0.0.1:9/latest")
        .args(["update", "check", "--json"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let found: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(found["error"].as_str().unwrap().contains("could not be looked up"), "{found}");
}

/// A folder with a stand-in `ClawDive.app` in it whose engine says it is
/// `version`, and the same app as a zip, made the way a release's is.
#[cfg(unix)]
fn zipped_app(folder: &std::path::Path, version: &str) -> Option<Vec<u8>> {
    use std::os::unix::fs::PermissionsExt;
    let app = folder.join("ClawDive.app");
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    let engine = app.join("Contents/MacOS/clawdive-engine");
    std::fs::write(&engine, format!("#!/bin/sh\necho \"clawdive {version} (abc123def)\"\n")).unwrap();
    std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).unwrap();
    let zip = folder.join("app.zip");
    let made = if cfg!(target_os = "macos") {
        Command::new("/usr/bin/ditto").args(["-c", "-k", "--keepParent"]).arg(&app).arg(&zip).status()
    } else {
        Command::new("zip").current_dir(folder).args(["-q", "-r", "app.zip", "ClawDive.app"]).status()
    };
    // A machine without the tool to make the archive cannot run this test.
    made.ok().filter(|status| status.success())?;
    Some(std::fs::read(zip).unwrap())
}

#[cfg(unix)]
#[test]
fn update_install_checks_the_download_and_asks_before_a_differently_signed_app_takes_the_place() {
    let made = tempfile::tempdir().unwrap();
    let Some(zip) = zipped_app(made.path(), "99.1.0") else { return };
    // The app in use: a folder that looks like one, with a mark to tell it by.
    let home = tempfile::tempdir().unwrap();
    let installed = home.path().join("ClawDive.app");
    std::fs::create_dir_all(installed.join("Contents/MacOS")).unwrap();
    std::fs::write(installed.join("Contents/MacOS/mark"), "the old one").unwrap();
    let install = |address: &str, extra: &[&str]| {
        let output = clawdive()
            .env("CLAWDIVE_UPDATE_URL", format!("{address}/latest"))
            .args(["update", "install", "--json", "--app", installed.to_str().unwrap()])
            .args(extra)
            .output()
            .unwrap();
        let told: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
        (output.status.success(), told)
    };
    let old_is_there = || installed.join("Contents/MacOS/mark").exists();
    // Installing is for macOS; elsewhere it is refused before anything is fetched.
    if !cfg!(target_os = "macos") {
        let (address, asked) = serve_release("99.1.0", zip, String::new());
        let (ok, told) = install(&address, &[]);
        assert!(!ok && told["error"].as_str().unwrap().contains("the app is for macOS"), "{told}");
        assert_eq!(asked.try_iter().collect::<Vec<_>>(), vec!["/latest"]);
        assert!(old_is_there());
        return;
    }

    // A download that does not match the release's checksum is not installed.
    let (address, _asked) = serve_release("99.1.0", zip.clone(), "0".repeat(64));
    let (ok, told) = install(&address, &[]);
    assert!(
        !ok && told["error"].as_str().unwrap().contains("does not match the release's checksum"),
        "{told}"
    );
    assert!(old_is_there());

    // An app that says it is another version than the release names.
    let (address, _asked) = serve_release("99.2.0", zip.clone(), sha256_hex(&zip));
    let (ok, told) = install(&address, &[]);
    assert!(!ok && told["error"].as_str().unwrap().contains("the release says 99.2.0"), "{told}");
    assert!(old_is_there());

    // The right app, signed with no identity: not installed unasked.
    let (address, _asked) = serve_release("99.1.0", zip.clone(), sha256_hex(&zip));
    let (ok, told) = install(&address, &[]);
    assert!(!ok, "{told}");
    assert_eq!(told["signed_differently"], true);
    assert!(told["error"].as_str().unwrap().contains("both have to be granted again"), "{told}");
    assert!(old_is_there());

    // With the user's word for it, the new app takes the place and the old
    // one is kept beside it.
    let (address, _asked) = serve_release("99.1.0", zip.clone(), sha256_hex(&zip));
    let (ok, told) = install(&address, &["--accept-new-signature"]);
    assert!(ok, "{told}");
    assert_eq!(
        (told["installed"].as_str(), told["keeps_permissions"].as_bool()),
        (Some("99.1.0"), Some(false))
    );
    assert!(!old_is_there() && installed.join("Contents/MacOS/clawdive-engine").exists());
    let previous = home.path().join("ClawDive.previous.app");
    assert_eq!(told["previous"], previous.to_str().unwrap());
    assert_eq!(std::fs::read_to_string(previous.join("Contents/MacOS/mark")).unwrap(), "the old one");
    // Nothing of the download is left lying beside the app.
    let left: Vec<String> = std::fs::read_dir(home.path())
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect();
    assert_eq!(left.len(), 2, "{left:?}");
}

#[cfg(unix)]
#[test]
fn a_release_is_downloaded_checked_and_unpacked() {
    use clawdive::update;
    let made = tempfile::tempdir().unwrap();
    let Some(zip) = zipped_app(made.path(), "99.1.0") else { return };
    let (address, asked) = serve_release("99.1.0", zip.clone(), sha256_hex(&zip));
    let client = update::client().unwrap();
    let described: Value =
        serde_json::from_str(&client.get_text(&format!("{address}/latest"), &[]).unwrap()).unwrap();
    let release = update::release(&described, &format!("{address}/latest")).unwrap();
    assert_eq!(release.version, "99.1.0");
    let work = tempfile::tempdir().unwrap();
    let archive = update::fetch(&client, &release, work.path()).unwrap();
    assert_eq!(std::fs::read(&archive).unwrap(), zip);
    let app = update::unpack(&archive, work.path()).unwrap();
    let engine = app.join("Contents/MacOS/clawdive-engine");
    let says = Command::new(&engine).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&says.stdout).trim(), "clawdive 99.1.0 (abc123def)");
    assert_eq!(
        asked.try_iter().collect::<Vec<_>>(),
        vec!["/latest", "/files/SHA256SUMS", "/files/ClawDive-macos.zip"]
    );

    // A checksum that does not fit: the download is thrown away.
    let (address, _asked) = serve_release("99.1.0", zip, "f".repeat(64));
    let described: Value =
        serde_json::from_str(&client.get_text(&format!("{address}/latest"), &[]).unwrap()).unwrap();
    let release = update::release(&described, &format!("{address}/latest")).unwrap();
    let work = tempfile::tempdir().unwrap();
    let error = update::fetch(&client, &release, work.path()).unwrap_err().to_string();
    assert!(error.contains("does not match the release's checksum"), "{error}");
    assert!(!work.path().join(update::APP_FILE).exists());
}

// ---------------------------------------------------------------------------
// Stopping while the model is waited for
// ---------------------------------------------------------------------------

/// A model server that takes every request and never answers it, as a
/// network that has gone away looks from here. Says on the channel that a
/// request arrived.
fn stall() -> (String, mpsc::Receiver<()>) {
    let server = tiny_http::Server::http("127.0.0.1:0").expect("binding a local port");
    let address = format!("http://{}", server.server_addr().to_ip().expect("an IP address"));
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        // Requests are held, not dropped: dropping one would answer it.
        let mut held = Vec::new();
        while let Ok(Some(request)) = server.recv_timeout(Duration::from_secs(60)) {
            if request.url().starts_with("/api/ps") {
                let _ = request.respond(tiny_http::Response::from_string("{}").with_status_code(404));
                continue;
            }
            held.push(request);
            if sender.send(()).is_err() {
                return;
            }
        }
    });
    (address, receiver)
}

#[test]
fn a_request_is_given_up_on_the_moment_the_task_is_told_to_stop() {
    use clawdive::llm::interrupt;
    use std::sync::atomic::{AtomicBool, Ordering};

    let (address, arrived) = stall();
    let config = ModelConfig { base_url: address, model: "m".into(), ..Preset::Ollama.model_config() };
    // The request itself would wait half a minute, and be sent four times.
    let client = JsonClient::new(Duration::from_secs(30)).unwrap().with_backoff(Duration::from_millis(5));
    let model = OpenAiModel::new(config).unwrap().with_client(client);
    let turns = user("hi");

    let stop = Arc::new(AtomicBool::new(false));
    let watch = stop.clone();
    let held = interrupt::hold(Some(Box::new(move || watch.load(Ordering::SeqCst))));
    let pressed = stop.clone();
    thread::spawn(move || {
        // Once the request is on its way.
        let _ = arrived.recv_timeout(Duration::from_secs(20));
        thread::sleep(Duration::from_millis(200));
        pressed.store(true, Ordering::SeqCst);
    });
    let began = std::time::Instant::now();
    let error = model.complete(&Request { system: "s", turns: &turns, tools: &[] }).unwrap_err();
    assert!(matches!(error, LlmError::Interrupted), "{error:?}");
    assert!(began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());
    assert_eq!(error.to_string(), "stopped while waiting for the model");

    // A task that was told to stop does not start another request.
    let began = std::time::Instant::now();
    let error = model.complete(&Request { system: "s", turns: &turns, tools: &[] }).unwrap_err();
    assert!(matches!(error, LlmError::Interrupted), "{error:?}");
    assert!(began.elapsed() < Duration::from_secs(1));
    drop(held);
}

#[test]
fn a_request_that_ran_into_its_time_limit_is_not_sent_again() {
    let turns = user("hi");
    let ask = |patience: Duration| {
        let (address, arrived) = stall();
        let config = ModelConfig { base_url: address, model: "m".into(), ..Preset::Ollama.model_config() };
        let client = JsonClient::new(Duration::from_millis(400))
            .unwrap()
            .with_backoff(Duration::from_millis(5))
            .with_patience(patience);
        let model = OpenAiModel::new(config).unwrap().with_client(client);
        let error = model.complete(&Request { system: "s", turns: &turns, tools: &[] }).unwrap_err();
        assert!(matches!(error, LlmError::Transport(_)), "{error:?}");
        arrived.try_iter().count()
    };
    // It waited as long as it is allowed to: once is enough.
    assert_eq!(ask(Duration::from_millis(200)), 1);
    // A failure that came sooner than a time limit would is tried again,
    // as before.
    assert_eq!(ask(Duration::from_secs(30)), 4);
}

#[test]
fn engine_stops_at_once_when_stop_comes_while_the_model_is_waited_for() {
    let (address, arrived) = stall();
    let mut host = EngineHost::start(&["--base-url", &address, "--model", "fake"]);
    assert_eq!(host.recv()["type"], "ready");
    host.send(json!({"type": "run", "task": "type the city"}));

    let began = std::time::Instant::now();
    let mut stopped_at = None;
    let mut answer = cooperative(true);
    let finished = loop {
        assert!(began.elapsed() < Duration::from_secs(60), "the engine never finished");
        // The user presses Stop once the model has been asked. Nothing
        // comes from the engine while it waits, so nothing is waited for
        // here either.
        if stopped_at.is_none() && arrived.try_recv().is_ok() {
            thread::sleep(Duration::from_millis(300));
            host.send(json!({"type": "stop"}));
            stopped_at = Some(std::time::Instant::now());
        }
        let Ok(message) = host.lines.recv_timeout(Duration::from_millis(100)) else { continue };
        host.log.push(message.clone());
        if message["type"] == "finished" {
            break message;
        }
        if message.get("id").is_some() {
            let mut reply = if message["type"] == "windows" {
                json!({"ok": true, "windows": host.windows})
            } else {
                answer(&message, &mut host)
            };
            reply["type"] = json!("reply");
            reply["id"] = message["id"].clone();
            host.send(reply);
        }
    };
    let stopped_at = stopped_at.expect("the model was never asked");
    // The model's own time limit is minutes away.
    assert!(stopped_at.elapsed() < Duration::from_secs(8), "{:?}", stopped_at.elapsed());
    assert_eq!(finished["outcome"], "stopped", "{finished}");
    assert_eq!(finished["text"], "stopped by the user", "{finished}");
    assert!(host.of_type("perform").is_empty());
}

#[test]
fn mcp_stop_task_ends_a_task_that_waits_for_the_model() {
    let (model, arrived) = stall();
    let mut client = McpClient::connected(&model, &[], &[]);
    let result = client.call("run_task", json!({"task": "wait around", "wait_secs": 0}));
    assert_eq!(result["structuredContent"]["state"], "running", "{result}");
    arrived.recv_timeout(Duration::from_secs(30)).expect("the model was never asked");
    thread::sleep(Duration::from_millis(300));

    let began = std::time::Instant::now();
    let stopped = client.call("stop_task", json!({}));
    assert!(began.elapsed() < Duration::from_secs(8), "{:?}", began.elapsed());
    let content = &stopped["structuredContent"];
    assert_eq!(content["state"], "stopped", "{stopped}");
    assert_eq!(content["summary"], "stop_task was called");
    // And the next task can start.
    let next = client.call("run_task", json!({"task": "again", "wait_secs": 0}));
    assert_eq!(next["structuredContent"]["state"], "running", "{next}");
}
