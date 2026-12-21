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
///
/// It follows the usual proxy environment variables (`HTTPS_PROXY`,
/// `HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY`), so it works behind a corporate
/// proxy, while requests to a model server on this machine stay direct.
pub struct JsonClient {
    direct: ureq::Agent,
    https_proxy: Option<ureq::Agent>,
    http_proxy: Option<ureq::Agent>,
    no_proxy: String,
    /// First retry delay. Doubles on each further attempt.
    backoff: Duration,
}

/// The first of the named environment variables that is set and not empty.
fn env_first(names: &[&str]) -> Option<String> {
    names
        .iter()
        .find_map(|name| std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
}

/// Whether `host` should be reached directly even though a proxy is set.
///
/// Loopback addresses always are. Otherwise `no_proxy` is a comma-separated
/// list in which `*` matches everything, a name matches itself and its
/// subdomains, and `a.b.c.d/n` matches IPv4 addresses in that range.
pub fn bypasses_proxy(host: &str, no_proxy: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    let address = host.parse::<std::net::IpAddr>().ok();
    if host == "localhost" || address.is_some_and(|ip| ip.is_loopback()) {
        return true;
    }
    no_proxy.split(',').map(|entry| entry.trim().to_ascii_lowercase()).filter(|entry| !entry.is_empty()).any(
        |entry| {
            if entry == "*" {
                return true;
            }
            if let Some((network, bits)) = entry.split_once('/') {
                let (Ok(network), Ok(bits), Some(std::net::IpAddr::V4(ip))) =
                    (network.parse::<std::net::Ipv4Addr>(), bits.parse::<u32>(), address)
                else {
                    return false;
                };
                if bits > 32 {
                    return false;
                }
                let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
                return u32::from(ip) & mask == u32::from(network) & mask;
            }
            let name = entry.trim_start_matches("*.").trim_start_matches('.');
            host == name || host.ends_with(&format!(".{name}"))
        },
    )
}

impl JsonClient {
    /// A client whose requests give up after `timeout`.
    pub fn new(timeout: Duration) -> Result<JsonClient, LlmError> {
        let connector = Arc::new(
            native_tls::TlsConnector::new()
                .map_err(|e| LlmError::Transport(format!("TLS setup failed: {e}")))?,
        );
        let agent = |proxy: Option<ureq::Proxy>| {
            let builder = ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(20))
                .timeout(timeout)
                .tls_connector(connector.clone())
                .user_agent(concat!("clawdive/", env!("CARGO_PKG_VERSION")));
            match proxy {
                Some(proxy) => builder.proxy(proxy).build(),
                None => builder.build(),
            }
        };
        // A proxy that cannot be parsed is ignored rather than fatal: the
        // request then goes direct and fails with a clear network error.
        let proxied = |names: &[&str]| {
            env_first(names).and_then(|url| ureq::Proxy::new(url).ok()).map(|proxy| agent(Some(proxy)))
        };
        Ok(JsonClient {
            direct: agent(None),
            https_proxy: proxied(&["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]),
            http_proxy: proxied(&["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]),
            no_proxy: env_first(&["NO_PROXY", "no_proxy"]).unwrap_or_default(),
            backoff: Duration::from_secs(1),
        })
    }

    /// The agent to use for `url`: through a proxy if one is configured for
    /// its scheme and its host is not exempt.
    fn agent_for(&self, url: &str) -> &ureq::Agent {
        let proxied = if url.starts_with("https://") { &self.https_proxy } else { &self.http_proxy };
        match (proxied, host(url)) {
            (Some(agent), Some(host)) if !bypasses_proxy(host, &self.no_proxy) => agent,
            _ => &self.direct,
        }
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
            let mut request = self.agent_for(url).post(url).set("content-type", "application/json");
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
    /// Posts `body` as it is, under `content_type`, and returns the parsed
    /// JSON reply. Not retried: the body can be large, and what it is used
    /// for, a recording of the user's voice, has a person waiting.
    pub fn post_bytes(
        &self,
        url: &str,
        headers: &[(String, String)],
        content_type: &str,
        body: &[u8],
    ) -> Result<Value, LlmError> {
        let mut request = self.agent_for(url).post(url).set("content-type", content_type);
        for (name, value) in headers {
            request = request.set(name, value);
        }
        match request.send_bytes(body) {
            Ok(response) => response
                .into_json::<Value>()
                .map_err(|e| LlmError::Protocol(format!("reply was not JSON: {e}"))),
            Err(ureq::Error::Status(status, response)) => {
                let mut text = response.into_string().unwrap_or_default();
                if text.len() > MAX_ERROR_BODY {
                    let mut cut = MAX_ERROR_BODY;
                    while !text.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    text.truncate(cut);
                    text.push('…');
                }
                Err(LlmError::Http { status, body: text })
            }
            Err(ureq::Error::Transport(transport)) => Err(LlmError::Transport(transport.to_string())),
        }
    }

    /// Fetches a URL as text, with a short timeout and no retries.
    pub fn get_text(&self, url: &str, headers: &[(String, String)]) -> Result<String, LlmError> {
        let mut request = self.agent_for(url).get(url).timeout(Duration::from_secs(15));
        for (name, value) in headers {
            request = request.set(name, value);
        }
        match request.call() {
            Ok(response) => {
                response.into_string().map_err(|e| LlmError::Protocol(format!("unreadable reply: {e}")))
            }
            Err(ureq::Error::Status(status, response)) => {
                let body: String = response.into_string().unwrap_or_default().chars().take(300).collect();
                Err(LlmError::Http { status, body })
            }
            Err(ureq::Error::Transport(transport)) => Err(LlmError::Transport(transport.to_string())),
        }
    }

    /// Opens a URL whose reply arrives over time, and returns a reader for
    /// it. The connection is given up after `lifetime`.
    pub fn open_stream(
        &self,
        url: &str,
        headers: &[(String, String)],
        lifetime: Duration,
    ) -> Result<Box<dyn std::io::Read + Send + Sync + 'static>, LlmError> {
        let mut request = self.agent_for(url).get(url).timeout(lifetime);
        for (name, value) in headers {
            request = request.set(name, value);
        }
        match request.call() {
            Ok(response) => Ok(response.into_reader()),
            Err(ureq::Error::Status(status, response)) => {
                let body: String = response.into_string().unwrap_or_default().chars().take(300).collect();
                Err(LlmError::Http { status, body })
            }
            Err(ureq::Error::Transport(transport)) => Err(LlmError::Transport(transport.to_string())),
        }
    }

    /// Fetches JSON with a short timeout and no retries. For optional
    /// probes whose failure should be ignored.
    pub fn get_quick(&self, url: &str) -> Option<Value> {
        self.agent_for(url).get(url).timeout(Duration::from_secs(3)).call().ok()?.into_json::<Value>().ok()
    }
}

/// The scheme, host and port of a URL: `http://localhost:11434` for
/// `http://localhost:11434/v1`.
pub fn origin(url: &str) -> Option<&str> {
    let after_scheme = url.find("://")? + 3;
    let end = url[after_scheme..].find('/').map_or(url.len(), |index| after_scheme + index);
    (end > after_scheme).then(|| &url[..end])
}

/// Whether the server at `url` is this machine itself: `localhost` or a
/// loopback address. What is sent there does not leave the machine, as far
/// as the address can tell; a program listening there may pass it on.
pub fn on_this_machine(url: &str) -> bool {
    host(url).is_some_and(|host| bypasses_proxy(host, ""))
}

/// The host of a URL, without scheme, port or path.
pub fn host(url: &str) -> Option<&str> {
    let origin = origin(url)?;
    let host = &origin[origin.find("://")? + 3..];
    if host.starts_with('[') {
        // An IPv6 literal: the address is everything up to the bracket.
        return host.find(']').map(|end| &host[..=end]);
    }
    Some(host.rsplit_once(':').map_or(host, |(name, _port)| name))
}

/// Joins an API root and a path without doubling or dropping slashes.
pub fn join_url(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), path.trim_start_matches('/'))
}

/// The API key named `var`: from the environment variable of that name,
/// or else from where keys are kept on this machine (see
/// [`crate::secrets`]).
pub fn key_from_env(var: &str) -> Option<String> {
    crate::secrets::key(var)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_exemptions() {
        // Loopback is always direct, whatever NO_PROXY says.
        for host in ["localhost", "127.0.0.1", "127.8.9.1", "[::1]", "::1", "LOCALHOST"] {
            assert!(bypasses_proxy(host, ""), "{host}");
        }
        assert!(!bypasses_proxy("openrouter.ai", ""));
        let list = "example.com, .internal.test ,*.corp.example,10.0.0.0/8,192.168.1.7";
        assert!(bypasses_proxy("example.com", list));
        assert!(bypasses_proxy("api.example.com", list));
        assert!(!bypasses_proxy("notexample.com", list));
        assert!(bypasses_proxy("build.internal.test", list));
        assert!(bypasses_proxy("x.corp.example", list));
        assert!(bypasses_proxy("10.20.30.40", list));
        assert!(!bypasses_proxy("11.0.0.1", list));
        assert!(bypasses_proxy("192.168.1.7", list));
        assert!(!bypasses_proxy("192.168.1.8", list));
        assert!(bypasses_proxy("anything.at.all", "*"));
        assert!(!bypasses_proxy("openrouter.ai", "10.0.0.0/99,not-a-net/8,,"));
    }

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
        assert_eq!(host("http://[::1]:11434/v1"), Some("[::1]"));
        assert_eq!(host("http://[::1]/v1"), Some("[::1]"));
    }

    #[test]
    fn urls_join_cleanly() {
        assert_eq!(join_url("http://h/v1", "chat/completions"), "http://h/v1/chat/completions");
        assert_eq!(join_url("http://h/v1/", "/chat/completions"), "http://h/v1/chat/completions");
    }
}
