//! A small JSON-over-HTTP client with retries, shared by the adapters.

use super::LlmError;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

/// Attempts per request, including the first.
const MAX_ATTEMPTS: u32 = 4;
/// Longest pause between attempts.
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// Most of an error body kept for the error message.
const MAX_ERROR_BODY: usize = 2000;

/// A blocking HTTP client that posts JSON and retries transient failures.
pub struct JsonClient {
    agent: ureq::Agent,
    /// First retry delay. Doubles on each further attempt.
    backoff: Duration,
}

impl JsonClient {
    /// A client whose requests give up after `timeout`.
    pub fn new(timeout: Duration) -> Result<JsonClient, LlmError> {
        let connector = native_tls::TlsConnector::new()
            .map_err(|e| LlmError::Transport(format!("TLS setup failed: {e}")))?;
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(20))
            .timeout(timeout)
            .tls_connector(Arc::new(connector))
            .user_agent(concat!("clawdive/", env!("CARGO_PKG_VERSION")))
            .build();
        Ok(JsonClient { agent, backoff: Duration::from_secs(1) })
    }

    /// Shortens the retry delay. For tests.
    pub fn with_backoff(mut self, backoff: Duration) -> JsonClient {
        self.backoff = backoff;
        self
    }

    /// Posts `body` as JSON and returns the parsed JSON reply.
    ///
    /// Retries on 408, 409, 429, 5xx and transport errors, honouring a
    /// `retry-after` header given in seconds.
    pub fn post(&self, url: &str, headers: &[(String, String)], body: &Value) -> Result<Value, LlmError> {
        let mut delay = self.backoff;
        let mut attempt = 1;
        loop {
            let mut request = self.agent.post(url).set("content-type", "application/json");
            for (name, value) in headers {
                request = request.set(name, value);
            }
            let (error, retry_after) = match request.send_json(body) {
                Ok(response) => {
                    return response
                        .into_json::<Value>()
                        .map_err(|e| LlmError::Protocol(format!("reply was not JSON: {e}")));
                }
                Err(ureq::Error::Status(status, response)) => {
                    let retry_after = response
                        .header("retry-after")
                        .and_then(|value| value.trim().parse::<u64>().ok())
                        .map(Duration::from_secs);
                    let mut text = response.into_string().unwrap_or_default();
                    if text.len() > MAX_ERROR_BODY {
                        let mut cut = MAX_ERROR_BODY;
                        while !text.is_char_boundary(cut) {
                            cut -= 1;
                        }
                        text.truncate(cut);
                        text.push('…');
                    }
                    let retryable = matches!(status, 408 | 409 | 429) || status >= 500;
                    let error = LlmError::Http { status, body: text };
                    if !retryable {
                        return Err(error);
                    }
                    (error, retry_after)
                }
                Err(ureq::Error::Transport(transport)) => (LlmError::Transport(transport.to_string()), None),
            };
            if attempt >= MAX_ATTEMPTS {
                return Err(error);
            }
            std::thread::sleep(retry_after.unwrap_or(delay).min(MAX_BACKOFF));
            delay = delay.saturating_mul(2);
            attempt += 1;
        }
    }
}

impl JsonClient {
    /// Fetches JSON with a short timeout and no retries. For optional
    /// probes whose failure should be ignored.
    pub fn get_quick(&self, url: &str) -> Option<Value> {
        self.agent.get(url).timeout(Duration::from_secs(3)).call().ok()?.into_json::<Value>().ok()
    }
}

/// The scheme, host and port of a URL: `http://localhost:11434` for
/// `http://localhost:11434/v1`.
pub fn origin(url: &str) -> Option<&str> {
    let after_scheme = url.find("://")? + 3;
    let end = url[after_scheme..].find('/').map_or(url.len(), |index| after_scheme + index);
    (end > after_scheme).then(|| &url[..end])
}

/// The host of a URL, without scheme, port or path.
pub fn host(url: &str) -> Option<&str> {
    let origin = origin(url)?;
    let host = &origin[origin.find("://")? + 3..];
    Some(host.rsplit_once(':').map_or(host, |(name, _port)| name))
}

/// Joins an API root and a path without doubling or dropping slashes.
pub fn join_url(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), path.trim_start_matches('/'))
}

/// Reads an API key from the environment variable named `var`.
pub fn key_from_env(var: &str) -> Option<String> {
    if var.is_empty() {
        return None;
    }
    std::env::var(var).ok().map(|value| value.trim().to_string()).filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_and_hosts() {
        assert_eq!(origin("http://localhost:11434/v1"), Some("http://localhost:11434"));
        assert_eq!(origin("https://openrouter.ai/api/v1/"), Some("https://openrouter.ai"));
        assert_eq!(origin("http://127.0.0.1:1234"), Some("http://127.0.0.1:1234"));
        assert_eq!(origin("localhost:11434"), None);
        assert_eq!(host("http://localhost:11434/v1"), Some("localhost"));
        assert_eq!(host("https://openrouter.ai/api/v1"), Some("openrouter.ai"));
        assert_eq!(host("https://openrouter.ai.evil.example/api"), Some("openrouter.ai.evil.example"));
        assert_eq!(host("nonsense"), None);
    }

    #[test]
    fn urls_join_cleanly() {
        assert_eq!(join_url("http://h/v1", "chat/completions"), "http://h/v1/chat/completions");
        assert_eq!(join_url("http://h/v1/", "/chat/completions"), "http://h/v1/chat/completions");
    }
}
