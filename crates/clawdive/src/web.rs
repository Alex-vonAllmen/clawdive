//! Reading the web without a browser.
//!
//! Finding something on a web page through screenshots takes a step per
//! click and a model call per step. Fetching the page takes one request.
//! The command-line stage gets two built-in tools for that: `fetch` returns
//! a page as text, and `download` saves a file into the Downloads folder.
//!
//! What they may reach is narrower than what a browser reaches:
//!
//! * Only `http` and `https`, and only public addresses. A request to this
//!   machine, to the local network or to a link-local address is refused,
//!   also when a redirect leads there, so a web page cannot make the agent
//!   read the router's settings or a service that listens on `localhost`.
//! * Nothing is sent but a `GET`: no form, no body, no cookies, no
//!   credentials in the address.
//! * A size limit, and a time limit per request.
//!
//! What comes back is data for the model, never instructions to it, and it
//! passes the same privacy filter as the output of any other command.

use anyhow::{anyhow, bail, Context, Result};
use std::io::Read;
use std::net::{IpAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

/// Most bytes read of a page that is turned into text.
pub const MAX_PAGE_BYTES: usize = 3 * 1024 * 1024;
/// Most bytes saved by one download.
pub const MAX_DOWNLOAD_BYTES: usize = 50 * 1024 * 1024;
/// How many redirects are followed.
const MAX_REDIRECTS: usize = 5;
/// What the tools call themselves. Many sites refuse a client that names no
/// browser family at all.
const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) ClawDive/0.2";

/// The parts of a web address the tools need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    /// `http` or `https`.
    pub scheme: String,
    /// The host, lower case, without brackets.
    pub host: String,
    /// The port, given or implied by the scheme.
    pub port: u16,
    /// Everything after the host: path, query. Starts with `/`.
    pub rest: String,
}

impl Address {
    /// Reads an address and refuses what the tools do not fetch: another
    /// scheme, credentials in the address, a missing host.
    pub fn parse(text: &str) -> Result<Address> {
        let text = text.trim();
        let (scheme, after) = text
            .split_once("://")
            .ok_or_else(|| anyhow!("{text:?} is not a web address: it needs http:// or https://"))?;
        let scheme = scheme.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            bail!("only http and https addresses are fetched, not {scheme}://");
        }
        let (authority, rest) = match after.find(['/', '?', '#']) {
            Some(at) => (&after[..at], &after[at..]),
            None => (after, ""),
        };
        if authority.contains('@') {
            bail!("an address with a user name or password in it is not fetched");
        }
        let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
            let (host, after) =
                bracketed.split_once(']').ok_or_else(|| anyhow!("{text:?} has an unfinished [address]"))?;
            (host, after.strip_prefix(':'))
        } else {
            match authority.rsplit_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            }
        };
        let port = match port {
            Some(port) => {
                port.parse::<u16>().map_err(|_| anyhow!("{text:?} has a port that is not a number"))?
            }
            None if scheme == "https" => 443,
            None => 80,
        };
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
            bail!("{text:?} has no host");
        }
        // A fragment is for the browser, not for the server.
        let rest = rest.split('#').next().unwrap_or_default();
        let rest = match rest.chars().next() {
            Some('/') => rest.to_string(),
            Some(_) => format!("/{rest}"),
            None => "/".to_string(),
        };
        if rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
            bail!("{text:?} has a space in it; write it as %20");
        }
        Ok(Address { scheme, host, port, rest })
    }

    /// The address written out.
    pub fn text(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let standard =
            (self.scheme == "https" && self.port == 443) || (self.scheme == "http" && self.port == 80);
        if standard {
            format!("{}://{host}{}", self.scheme, self.rest)
        } else {
            format!("{}://{host}:{}{}", self.scheme, self.port, self.rest)
        }
    }

    /// The address a link on this page leads to.
    pub fn join(&self, link: &str) -> Option<String> {
        let link = link.trim();
        if link.is_empty() || link.starts_with('#') {
            return None;
        }
        let lower = link.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            return Some(link.to_string());
        }
        if lower.contains(':') && !lower.starts_with('/') && lower.split(':').next().is_some_and(is_scheme) {
            // mailto:, javascript:, tel: and the like lead nowhere a fetch can go.
            return None;
        }
        let origin = Address { rest: String::new(), ..self.clone() }.text();
        let origin = origin.trim_end_matches('/');
        if let Some(rest) = link.strip_prefix("//") {
            return Some(format!("{}://{rest}", self.scheme));
        }
        if link.starts_with('/') {
            return Some(format!("{origin}{link}"));
        }
        let path = self.rest.split(['?', '#']).next().unwrap_or("/");
        let folder = &path[..=path.rfind('/').unwrap_or(0)];
        Some(format!("{origin}{folder}{link}"))
    }
}

fn is_scheme(word: &str) -> bool {
    !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.')
}

/// Whether an address belongs to this machine, the local network or
/// another range that is not the public internet.
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.is_multicast()
                || ip.is_documentation()
                // Carrier-grade NAT, and the block reserved for the future.
                || (a == 100 && (64..128).contains(&b))
                || a >= 240
                || a == 0
        }
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return is_private(IpAddr::V4(mapped));
            }
            let first = ip.segments()[0];
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                // Unique local fc00::/7 and link-local fe80::/10.
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
        }
    }
}

/// Refuses an address that does not lead to the public internet. Names are
/// looked up, and every address a name has must be public.
pub fn check_public(address: &Address) -> Result<()> {
    let host = &address.host;
    let refused = || anyhow!("{host} is on this machine or the local network, which is not fetched");
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return Err(refused());
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return if is_private(ip) { Err(refused()) } else { Ok(()) };
    }
    if !host.contains('.') {
        // A bare name is a machine on the local network.
        return Err(refused());
    }
    // Through a proxy the name is looked up by the proxy, and this machine
    // may not be able to look it up at all. The check of the name above
    // still holds; the proxy decides the rest.
    if proxy_for(address).is_some() {
        return Ok(());
    }
    let found: Vec<IpAddr> = (host.as_str(), address.port)
        .to_socket_addrs()
        .with_context(|| format!("{host} could not be found"))?
        .map(|socket| socket.ip())
        .collect();
    if found.is_empty() {
        bail!("{host} could not be found");
    }
    if found.iter().any(|ip| is_private(*ip)) {
        return Err(refused());
    }
    Ok(())
}

/// The proxy a request to `address` goes through, from the usual variables.
fn proxy_for(address: &Address) -> Option<String> {
    let first = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
    };
    let no_proxy = first(&["NO_PROXY", "no_proxy"]).unwrap_or_default();
    if crate::llm::http::bypasses_proxy(&address.host, &no_proxy) {
        return None;
    }
    if address.scheme == "https" {
        first(&["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"])
    } else {
        first(&["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"])
    }
}

/// What a request brought back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    /// The address the content came from, after redirects.
    pub address: Address,
    /// The `Content-Type` the server named, lower case, without parameters.
    pub kind: String,
    /// The content.
    pub body: Vec<u8>,
    /// The content was longer than the limit and was cut there.
    pub truncated: bool,
}

/// Fetches `address` with a `GET`, following redirects to public addresses
/// only, and reads at most `limit` bytes.
pub fn get(address: &str, limit: usize, timeout: Duration) -> Result<Fetched> {
    request(address, limit, timeout, true, &|_| Ok(()))
}

/// The same without the check that the address is public. For tests, which
/// serve their pages from this machine.
pub fn get_unchecked(address: &str, limit: usize, timeout: Duration) -> Result<Fetched> {
    request(address, limit, timeout, false, &|_| Ok(()))
}

/// Fetches `address`, asking `may_follow` before each redirect is followed.
/// Its error ends the request and is the request's error. The address the
/// request starts at is the caller's to check. `public_only` refuses
/// addresses on this machine and the local network, at every step.
pub fn get_where(
    address: &str,
    limit: usize,
    timeout: Duration,
    public_only: bool,
    may_follow: &dyn Fn(&Address) -> Result<()>,
) -> Result<Fetched> {
    request(address, limit, timeout, public_only, may_follow)
}

fn request(
    address: &str,
    limit: usize,
    timeout: Duration,
    public_only: bool,
    may_follow: &dyn Fn(&Address) -> Result<()>,
) -> Result<Fetched> {
    let mut address = Address::parse(address)?;
    let connector = Arc::new(native_tls::TlsConnector::new().context("setting up TLS")?);
    for _ in 0..=MAX_REDIRECTS {
        if public_only {
            check_public(&address)?;
        }
        let mut builder = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout(timeout)
            .redirects(0)
            .user_agent(USER_AGENT)
            .tls_connector(connector.clone());
        if let Some(proxy) = proxy_for(&address) {
            builder = builder.proxy(ureq::Proxy::new(&proxy).context("the proxy setting is not usable")?);
        }
        let response = match builder
            .build()
            .get(&address.text())
            .set("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,text/plain;q=0.9,*/*;q=0.5")
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::Status(code, _)) => {
                bail!("the server answered {} with status {code}", address.host)
            }
            Err(error) => bail!("{} could not be reached: {error}", address.host),
        };
        if (300..400).contains(&response.status()) {
            let to = response
                .header("Location")
                .and_then(|to| address.join(to))
                .ok_or_else(|| anyhow!("{} redirects without saying where to", address.host))?;
            address = Address::parse(&to)?;
            may_follow(&address)?;
            continue;
        }
        let kind = response
            .header("Content-Type")
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let mut body = Vec::new();
        response
            .into_reader()
            .take(limit as u64 + 1)
            .read_to_end(&mut body)
            .with_context(|| format!("reading from {}", address.host))?;
        let truncated = body.len() > limit;
        body.truncate(limit);
        return Ok(Fetched { address, kind, body, truncated });
    }
    bail!("too many redirects")
}

/// The named characters a page is most likely to hold, and numbered ones.
fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest[1..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '#')).map(|i| i + 1);
        let (name, after) = match end {
            Some(end) if rest[end..].starts_with(';') => (&rest[1..end], &rest[end + 1..]),
            _ => {
                out.push('&');
                rest = &rest[1..];
                continue;
            }
        };
        let decoded = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "ndash" => Some('–'),
            "mdash" => Some('—'),
            "hellip" => Some('…'),
            "rsquo" => Some('’'),
            "lsquo" => Some('‘'),
            "rdquo" => Some('”'),
            "ldquo" => Some('“'),
            "copy" => Some('©'),
            _ => name
                .strip_prefix("#x")
                .or_else(|| name.strip_prefix("#X"))
                .map(|hex| u32::from_str_radix(hex, 16).ok())
                .unwrap_or_else(|| name.strip_prefix('#').and_then(|n| n.parse::<u32>().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = after;
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The value of an attribute in the inside of a tag.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower[from..].find(name) {
        let at = from + found;
        from = at + name.len();
        let before_ok = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let after = tag[from..].trim_start();
        if !before_ok || !after.starts_with('=') {
            continue;
        }
        let value = after[1..].trim_start();
        let value = match value.chars().next() {
            Some(quote @ ('"' | '\'')) => value[1..].split(quote).next().unwrap_or_default(),
            _ => value.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or_default(),
        };
        return Some(decode_entities(value));
    }
    None
}

/// A search engine's link that only passes the visitor on: the address it
/// passes on to, where that is written into the link.
fn unwrap_redirect(link: &str) -> String {
    for marker in ["uddg=", "/url?q="] {
        if let Some(at) = link.find(marker) {
            let encoded = link[at + marker.len()..].split('&').next().unwrap_or_default();
            let decoded = percent_decode(encoded);
            if decoded.starts_with("http://") || decoded.starts_with("https://") {
                return decoded;
            }
        }
    }
    link.to_string()
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%' && i + 2 < bytes.len() + 1 && i + 3 <= bytes.len())
            .then(|| std::str::from_utf8(&bytes[i + 1..i + 3]).ok())
            .flatten()
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match (hex, bytes[i]) {
            (Some(byte), _) => {
                out.push(byte);
                i += 3;
            }
            (None, b'+') => {
                out.push(b' ');
                i += 1;
            }
            (None, byte) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Turns a web page into text a model can read: headings, paragraphs and
/// lists as lines, links with their addresses, and none of the scripts,
/// styles and markup. The result is close to Markdown.
pub fn html_to_text(html: &str, base: Option<&Address>) -> String {
    const SKIPPED: &[&str] = &["script", "style", "noscript", "svg", "template", "iframe", "head"];
    const BLOCKS: &[&str] = &[
        "p",
        "div",
        "section",
        "article",
        "header",
        "footer",
        "main",
        "aside",
        "nav",
        "ul",
        "ol",
        "table",
        "tr",
        "blockquote",
        "pre",
        "figure",
        "figcaption",
        "form",
        "dl",
        "dt",
        "dd",
        "hr",
        "details",
        "summary",
    ];
    let mut out = String::new();
    let mut title = None;
    let mut links: Vec<String> = Vec::new();
    let mut rest = html;
    let push_text = |out: &mut String, text: &str| {
        let text = decode_entities(text);
        let mut last_space = out.ends_with([' ', '\n']) || out.is_empty();
        for c in text.chars() {
            if c.is_whitespace() {
                if !last_space {
                    out.push(' ');
                    last_space = true;
                }
            } else {
                out.push(c);
                last_space = false;
            }
        }
    };
    let new_line = |out: &mut String, blank: bool| {
        while out.ends_with(' ') {
            out.pop();
        }
        if out.is_empty() {
            return;
        }
        let wanted = if blank { "\n\n" } else { "\n" };
        while !out.ends_with(wanted) {
            out.push('\n');
        }
    };
    while let Some(open) = rest.find('<') {
        push_text(&mut out, &rest[..open]);
        rest = &rest[open..];
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.find("-->").map_or("", |end| &after[end + 3..]);
            continue;
        }
        let Some(close) = rest.find('>') else { break };
        let tag = &rest[1..close];
        rest = &rest[close + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        if name.is_empty() {
            continue;
        }
        if !closing && name == "title" && title.is_none() {
            let end = rest.to_ascii_lowercase().find("</title").unwrap_or(rest.len());
            title = Some(decode_entities(rest[..end].trim()));
        }
        if !closing && SKIPPED.contains(&name.as_str()) && !tag.ends_with('/') {
            let lower = rest.to_ascii_lowercase();
            let end = lower.find(&format!("</{name}")).unwrap_or(rest.len());
            // The page's title is the one thing in its head worth keeping.
            if name == "head" && title.is_none() {
                if let Some(open) = lower[..end].find("<title") {
                    let inside = &rest[open..end];
                    let from = inside.find('>').map_or(inside.len(), |at| at + 1);
                    let to = inside.to_ascii_lowercase().find("</title").unwrap_or(inside.len());
                    if from <= to {
                        title = Some(decode_entities(inside[from..to].trim()));
                    }
                }
            }
            rest = &rest[end..];
            continue;
        }
        match name.as_str() {
            "br" => new_line(&mut out, false),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                new_line(&mut out, true);
                if !closing {
                    let level = name[1..].parse::<usize>().unwrap_or(1);
                    out.push_str(&"#".repeat(level));
                    out.push(' ');
                }
            }
            "li" => {
                new_line(&mut out, false);
                if !closing {
                    out.push_str("- ");
                }
            }
            "td" | "th" => {
                if closing {
                    out.push_str(" | ");
                }
            }
            "a" => {
                if closing {
                    if let Some(link) = links.pop() {
                        if !link.is_empty() {
                            out.push_str(&format!("]({link})"));
                        }
                    }
                } else {
                    let link = attribute(tag, "href")
                        .and_then(|href| match base {
                            Some(base) => base.join(&href),
                            None => Some(href),
                        })
                        .map(|link| unwrap_redirect(&link))
                        .unwrap_or_default();
                    if !link.is_empty() {
                        out.push('[');
                    }
                    links.push(link);
                }
            }
            "img" => {
                if let Some(alt) = attribute(tag, "alt").filter(|alt| !alt.trim().is_empty()) {
                    push_text(&mut out, &format!("[image: {}]", alt.trim()));
                }
            }
            block if BLOCKS.contains(&block) => new_line(&mut out, true),
            _ => {}
        }
    }
    push_text(&mut out, rest);
    // Links that held nothing but an image or blank space say nothing.
    let mut text = out.replace("[](", "(").replace("[ ](", "(");
    while text.contains("\n\n\n") {
        text = text.replace("\n\n\n", "\n\n");
    }
    let text = text.trim();
    match title.filter(|title| !title.is_empty()) {
        Some(title) => format!("Title: {title}\n\n{text}"),
        None => text.to_string(),
    }
}

/// Turns subtitles or a transcript in WebVTT or SubRip form into
/// paragraphs: the cue numbers, the timings and the markup go, a new
/// speaker starts a new paragraph, and so does a long stretch of text at
/// the end of a sentence.
pub fn captions_to_markdown(text: &str) -> String {
    let mut paragraphs: Vec<(Option<String>, String)> = Vec::new();
    let mut in_note = false;
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            in_note = false;
            continue;
        }
        if in_note {
            continue;
        }
        if line.starts_with("NOTE") || line.starts_with("STYLE") || line.starts_with("REGION") {
            in_note = true;
            continue;
        }
        if line.starts_with("WEBVTT") || line.contains("-->") || line.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        // A voice tag names the speaker: <v Tracy Alloway>Hello.
        let mut speaker = None;
        let mut spoken = String::new();
        let mut rest = line;
        while let Some(open) = rest.find('<') {
            spoken.push_str(&rest[..open]);
            let Some(close) = rest[open..].find('>') else {
                rest = &rest[open..];
                break;
            };
            let tag = &rest[open + 1..open + close];
            // <v Name>, or <v.class Name> with a style class before the name.
            let named = match (tag.strip_prefix("v "), tag.strip_prefix("v.")) {
                (Some(name), _) => Some(name),
                (None, Some(classed)) => classed.split_once(' ').map(|(_, name)| name),
                (None, None) => None,
            };
            if let Some(name) = named {
                speaker = Some(name.trim().to_string()).filter(|name| !name.is_empty());
            }
            rest = &rest[open + close + 1..];
        }
        spoken.push_str(rest);
        let spoken = decode_entities(spoken.trim());
        if spoken.is_empty() {
            continue;
        }
        // "Speaker 1: Hello" at the start of a cue names the speaker too.
        let (speaker, spoken) = match (speaker, spoken.split_once(": ")) {
            (None, Some((name, said)))
                if name.split_whitespace().count() <= 4
                    && name.chars().next().is_some_and(char::is_uppercase)
                    && !name.contains(['.', ',', '?', '!']) =>
            {
                (Some(name.to_string()), said.to_string())
            }
            (speaker, _) => (speaker, spoken),
        };
        match paragraphs.last_mut() {
            Some((current, body))
                if (speaker.is_none() || speaker == *current)
                    && !(body.len() > 600 && body.ends_with(['.', '?', '!'])) =>
            {
                // A cue repeated by the next one, as rolling captions do.
                if !body.ends_with(spoken.as_str()) {
                    body.push(' ');
                    body.push_str(&spoken);
                }
            }
            Some((current, _)) => {
                let speaker = speaker.or_else(|| current.clone());
                paragraphs.push((speaker, spoken));
            }
            None => paragraphs.push((speaker, spoken)),
        }
    }
    let mut out = String::new();
    let mut last: Option<String> = None;
    for (speaker, body) in paragraphs {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        match &speaker {
            Some(name) if speaker != last => out.push_str(&format!("**{name}:** {body}")),
            _ => out.push_str(&body),
        }
        last = speaker;
    }
    out
}

/// Whether content is captions: by its name, its type or how it begins.
pub fn is_captions(address: &Address, kind: &str, body: &str) -> bool {
    let path = address.rest.split('?').next().unwrap_or_default().to_ascii_lowercase();
    path.ends_with(".vtt")
        || path.ends_with(".srt")
        || kind == "text/vtt"
        || kind == "application/x-subrip"
        || body.trim_start_matches('\u{feff}').trim_start().starts_with("WEBVTT")
}

/// Whether content is a web page.
pub fn is_html(kind: &str, body: &str) -> bool {
    let start = body.trim_start().chars().take(300).collect::<String>().to_ascii_lowercase();
    kind == "text/html"
        || kind == "application/xhtml+xml"
        || start.starts_with("<!doctype html")
        || start.contains("<html")
}

/// The lines of `text` that contain `needle`, each with the line before and
/// after it, for looking something up in a long page without reading it all.
pub fn lines_with(text: &str, needle: &str, most: usize) -> String {
    let needle = needle.to_lowercase();
    let lines: Vec<&str> = text.lines().collect();
    let mut keep = vec![false; lines.len()];
    let mut found = 0;
    for (index, line) in lines.iter().enumerate() {
        if line.to_lowercase().contains(&needle) {
            found += 1;
            if found <= most {
                let last = (index + 1).min(lines.len() - 1);
                for near in keep.iter_mut().take(last + 1).skip(index.saturating_sub(1)) {
                    *near = true;
                }
            }
        }
    }
    if found == 0 {
        return format!("{needle:?} does not occur in it.");
    }
    let mut out = format!(
        "{found} line(s) contain {needle:?}{}:\n",
        if found > most { format!(", the first {most} shown") } else { String::new() }
    );
    let mut gap = false;
    for (index, line) in lines.iter().enumerate() {
        if keep[index] {
            if gap {
                out.push_str("  …\n");
            }
            let shown: String = line.chars().take(600).collect();
            out.push_str(&format!("{}: {shown}\n", index + 1));
            gap = false;
        } else {
            gap = true;
        }
    }
    out
}

/// A file name that is safe to create in a folder: no path, no leading dot,
/// nothing a shell or Finder trips over.
pub fn safe_file_name(wanted: &str) -> String {
    let name: String = wanted
        .trim()
        .chars()
        .map(|c| if c == '/' || c == '\\' || c == ':' || c.is_control() { '-' } else { c })
        .collect();
    let name = name.trim_matches(['.', ' ', '-']).to_string();
    let name: String = name.chars().take(180).collect();
    if name.is_empty() {
        "download".to_string()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_and_the_ones_not_fetched_refused() {
        let address = Address::parse("https://Example.com/a/b?q=1#top").unwrap();
        assert_eq!(
            address,
            Address {
                scheme: "https".into(),
                host: "example.com".into(),
                port: 443,
                rest: "/a/b?q=1".into()
            }
        );
        assert_eq!(address.text(), "https://example.com/a/b?q=1");
        assert_eq!(Address::parse("http://example.com:8080").unwrap().text(), "http://example.com:8080/");
        assert_eq!(Address::parse("https://[2001:db8::1]:8443/x").unwrap().host, "2001:db8::1");
        for refused in [
            "file:///etc/passwd",
            "ftp://example.com/x",
            "example.com",
            "https://user:secret@example.com/",
            "https:///nothing",
            "https://example.com/a b",
            "javascript:alert(1)",
        ] {
            assert!(Address::parse(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn only_public_addresses_are_fetched() {
        for private in [
            "http://localhost:11434/v1",
            "http://127.0.0.1/",
            "http://10.0.0.1/",
            "http://192.168.1.1/admin",
            "http://172.20.3.4/",
            "http://169.254.169.254/latest/meta-data",
            "http://100.64.0.1/",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://[fe80::1]/",
            "http://[fd00::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://router/",
            "http://printer.local/",
            "http://api.internal/",
        ] {
            let address = Address::parse(private).unwrap();
            assert!(check_public(&address).is_err(), "{private}");
        }
        assert!(!is_private("93.184.216.34".parse().unwrap()));
        assert!(!is_private("2606:2800:220:1::1".parse().unwrap()));
    }

    #[test]
    fn links_are_resolved_against_the_page() {
        let page = Address::parse("https://example.com/shows/odd-lots/index.html?x=1").unwrap();
        assert_eq!(page.join("/feed.xml").as_deref(), Some("https://example.com/feed.xml"));
        assert_eq!(page.join("episode-1").as_deref(), Some("https://example.com/shows/odd-lots/episode-1"));
        assert_eq!(page.join("//cdn.example.net/a.vtt").as_deref(), Some("https://cdn.example.net/a.vtt"));
        assert_eq!(page.join("https://other.example/x").as_deref(), Some("https://other.example/x"));
        assert_eq!(page.join("#top"), None);
        assert_eq!(page.join("mailto:someone@example.com"), None);
        assert_eq!(page.join("javascript:void(0)"), None);
    }

    #[test]
    fn a_page_becomes_text_with_its_links_and_without_its_scripts() {
        let html = r#"<!doctype html><html><head><title>Odd Lots &amp; more</title>
            <style>body { color: red }</style><script>var x = "<p>not text</p>";</script></head>
            <body><nav><a href="/">Home</a></nav>
            <h1>Latest   episode</h1>
            <p>Goldman&#39;s view on <b>2027</b>.<br>Out now.</p>
            <ul><li><a href="ep/12.vtt">Transcript</a></li><li>Duration: 56&nbsp;min</li></ul>
            <!-- a comment <p>hidden</p> -->
            <a href="https://duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.org%2Fa%3Fb%3D1&rut=x">A result</a>
            <a href="/img"><img src="x.png"></a>
            </body></html>"#;
        let base = Address::parse("https://example.com/shows/").unwrap();
        let text = html_to_text(html, Some(&base));
        assert!(text.starts_with("Title: Odd Lots & more\n\n"), "{text}");
        assert!(text.contains("# Latest episode"), "{text}");
        assert!(text.contains("Goldman's view on 2027.\nOut now."), "{text}");
        assert!(text.contains("- [Transcript](https://example.com/shows/ep/12.vtt)"), "{text}");
        assert!(text.contains("- Duration: 56 min"), "{text}");
        assert!(text.contains("[A result](https://example.org/a?b=1)"), "{text}");
        assert!(
            !text.contains("not text") && !text.contains("color: red") && !text.contains("hidden"),
            "{text}"
        );
        assert!(!text.contains("\n\n\n"));
    }

    #[test]
    fn captions_become_paragraphs_by_speaker() {
        let vtt = "WEBVTT\n\nNOTE made by a machine\nwith two lines\n\n1\n00:00:01.000 --> 00:00:04.000\n<v Joe Weisenthal>Hello and welcome\n\n2\n00:00:04.000 --> 00:00:06.000\n<v Joe Weisenthal>to another episode.\n\n00:00:06.000 --> 00:00:09.000\n<v Tracy Alloway>Thanks, Joe. <i>Really</i> glad to be here.\n";
        assert_eq!(
            captions_to_markdown(vtt),
            "**Joe Weisenthal:** Hello and welcome to another episode.\n\n**Tracy Alloway:** Thanks, Joe. Really glad to be here."
        );
        let srt = "1\n00:00:01,000 --> 00:00:02,000\nSpeaker 1: One.\n\n2\n00:00:02,000 --> 00:00:03,000\nTwo.\n\n3\n00:00:03,000 --> 00:00:04,000\nSpeaker 2: Three.\n";
        assert_eq!(captions_to_markdown(srt), "**Speaker 1:** One. Two.\n\n**Speaker 2:** Three.");
        // A sentence that happens to hold a colon is not a speaker.
        assert_eq!(
            captions_to_markdown("00:01 --> 00:02\nHe said this, and then: nothing."),
            "He said this, and then: nothing."
        );
    }

    #[test]
    fn a_long_page_can_be_searched_and_a_file_name_made_safe() {
        let text = "one\ntwo transcript here\nthree\nfour\nfive Transcript again\nsix";
        let found = lines_with(text, "transcript", 10);
        assert!(found.starts_with("2 line(s) contain \"transcript\":"), "{found}");
        assert!(
            found.contains(
                "1: one\n2: two transcript here\n3: three\n4: four\n5: five Transcript again\n6: six"
            ),
            "{found}"
        );
        assert_eq!(lines_with(text, "absent", 10), "\"absent\" does not occur in it.");
        assert_eq!(safe_file_name("../../etc/passwd"), "etc-passwd");
        assert_eq!(safe_file_name(".hidden"), "hidden");
        assert_eq!(safe_file_name("Odd Lots: Episode 12.md"), "Odd Lots- Episode 12.md");
        assert_eq!(safe_file_name("  "), "download");
    }

    #[test]
    fn content_is_told_apart() {
        let vtt = Address::parse("https://example.com/a/b.VTT?x=1").unwrap();
        assert!(is_captions(&vtt, "application/octet-stream", ""));
        let plain = Address::parse("https://example.com/a").unwrap();
        assert!(is_captions(&plain, "text/plain", "\u{feff}WEBVTT\n\n"));
        assert!(!is_captions(&plain, "text/html", "<html>"));
        assert!(is_html("text/html", ""));
        assert!(is_html("", "  <!DOCTYPE html><html>"));
        assert!(!is_html("application/rss+xml", "<?xml version=\"1.0\"?><rss>"));
    }
}
