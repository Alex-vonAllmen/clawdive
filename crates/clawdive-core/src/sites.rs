//! Which web sites the agent may use: matching an address against the
//! user's lists.
//!
//! The user keeps two lists, of sites the agent may use unasked and of
//! sites it must never use. An entry names a host, which stands for its
//! subdomains too, and may go on with the start of a path:
//!
//! ```text
//! wikipedia.org            en.wikipedia.org, de.wikipedia.org, ...
//! github.com/rust-lang     that part of github.com only
//! *                        every site
//! ```
//!
//! Where both lists match, the more specific entry decides: the one with
//! the longer host, then the one with the longer path. Between two that are
//! equally specific the block list wins. So `google.com` can be blocked
//! while `docs.google.com` is allowed, and the other way round.
//!
//! What this does not see: the matching is on the written address. A site
//! reached through another one (a web archive, a translation service, a
//! link shortener that the agent's own request does not follow) is judged
//! by the address in front, not by where the content came from.

/// Where an address stands with the user's lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// On the allow list: used without a question.
    Allowed,
    /// On the block list: never used, and the user is not asked.
    Blocked,
    /// On neither list.
    Unlisted,
}

/// What happens with a web site or an app that is on none of the user's
/// lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unlisted {
    /// The user is asked, once per task.
    #[default]
    Ask,
    /// It is used like a listed one.
    Allow,
    /// It is not used, and the user is not asked.
    Block,
}

/// Why a site is not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// It is on the user's list of blocked sites.
    Blocked,
    /// The user said no to it during this task.
    Declined,
    /// It is on no list, and only listed sites may be used.
    NotListed,
}

/// What the lists and this task's answers come to for one use of a site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// It may go ahead without a question.
    Free,
    /// The user is to be asked.
    Ask,
    /// It must not happen.
    Refuse(Refused),
}

/// Everything that decides whether a site may be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Use {
    /// Where the address stands with the user's two lists.
    pub standing: Standing,
    /// The user said no to this site during this task.
    pub declined: bool,
    /// The user said yes to this site during this task.
    pub granted: bool,
    /// What happens with a site that is on neither list.
    pub unlisted: Unlisted,
    /// The page is loaded in a browser that the user's own list of apps
    /// has for everything: going to pages is part of that.
    pub own_browser: bool,
}

/// Decides one use of a site.
///
/// A site on the block list is refused, whatever else holds. One on the
/// allow list is used. For one on neither list, this task's answers come
/// first, a no before a yes; then the setting for unlisted sites decides,
/// and a browser the user listed for everything turns its question, and
/// only its question, into a yes.
pub fn verdict(of: Use) -> Verdict {
    match of.standing {
        Standing::Allowed => Verdict::Free,
        Standing::Blocked => Verdict::Refuse(Refused::Blocked),
        Standing::Unlisted if of.declined => Verdict::Refuse(Refused::Declined),
        Standing::Unlisted if of.granted => Verdict::Free,
        Standing::Unlisted => match of.unlisted {
            Unlisted::Allow => Verdict::Free,
            Unlisted::Ask if of.own_browser => Verdict::Free,
            Unlisted::Ask => Verdict::Ask,
            Unlisted::Block => Verdict::Refuse(Refused::NotListed),
        },
    }
}

/// Whether the entry `entry` covers `host`: it is the host itself or the
/// host is one of its subdomains. The empty entry, which `*` is read as,
/// covers every host.
///
/// A subdomain ends in the entry with a dot in front of it. That dot is
/// what keeps `example.com` from covering `notexample.com`, and
/// `github.com` from covering `github.com.sign-in.example`.
pub fn host_covers(entry: &[u8], host: &[u8]) -> bool {
    entry.is_empty()
        || host == entry
        || host.strip_suffix(entry).is_some_and(|front| front.last() == Some(&b'.'))
}

/// Whether the entry's path covers `path`: it is the path itself or the
/// path goes on below it, after a `/`. The empty entry covers every path.
///
/// The `/` is what keeps `/rust-lang` from covering `/rust-language`.
pub fn path_covers(entry: &[u8], path: &[u8]) -> bool {
    entry.is_empty()
        || path == entry
        || path.strip_prefix(entry).is_some_and(|below| below.first() == Some(&b'/'))
}

/// How many parts a host has, counting from its dots. None for the empty
/// host of the entry `*`.
pub fn labels(host: &[u8]) -> usize {
    if host.is_empty() {
        0
    } else {
        1 + host.iter().filter(|byte| **byte == b'.').count()
    }
}

/// How specific an entry is: the parts of its host, then the length of
/// its path.
pub type Weight = (usize, usize);

/// The most specific of the entries of one list that cover a place.
pub fn strongest(covering: impl Iterator<Item = Weight>) -> Option<Weight> {
    covering.max()
}

/// Where a place stands, from the most specific entry of each list that
/// covers it. The more specific one decides, and the block list wins a
/// tie.
pub fn standing_of(allow: Option<Weight>, block: Option<Weight>) -> Standing {
    match (allow, block) {
        (None, None) => Standing::Unlisted,
        (Some(_), None) => Standing::Allowed,
        (None, Some(_)) => Standing::Blocked,
        (Some(allow), Some(block)) if allow > block => Standing::Allowed,
        (Some(_), Some(_)) => Standing::Blocked,
    }
}

/// Whether `host` is `site` or one of its subdomains, for a site named by
/// its host alone.
pub fn within(host: &str, site: &str) -> bool {
    !site.is_empty() && host_covers(site.as_bytes(), host.as_bytes())
}

/// The host and path of a web address, in the form the lists are matched
/// against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The host: lower case, without a port, brackets or a final dot.
    pub host: String,
    /// The path: starts with `/`, without query or fragment, with `.` and
    /// `..` resolved.
    pub path: String,
}

impl Place {
    /// The name the user is shown, and that is remembered when they answer:
    /// the host without a leading `www.`.
    pub fn site(&self) -> String {
        site_of(&self.host)
    }
}

/// The host without a leading `www.`, which names the same site to a person.
pub fn site_of(host: &str) -> String {
    match host.strip_prefix("www.") {
        Some(rest) if rest.contains('.') => rest.to_string(),
        _ => host.to_string(),
    }
}

/// One entry of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    /// The host, which stands for its subdomains too. Empty for `*`.
    host: String,
    /// The start of the path, without a final `/`. Empty for any path.
    path: String,
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Undoes `%XX` where it stands for a letter, a digit or one of `-._~`:
/// the characters a server reads the same either way. A path is compared in
/// this form, so that `%2e%2e` is `..` and `/%70rivate` is `/private`.
fn decode_plain(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' && at + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex(bytes[at + 1]), hex(bytes[at + 2])) {
                let byte = high * 16 + low;
                if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                    out.push(byte);
                    at += 3;
                    continue;
                }
            }
        }
        out.push(bytes[at]);
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A path as it is compared: without query and fragment, `\` read as `/`
/// as browsers do, plain `%XX` undone, `.` and `..` resolved, repeated `/`
/// joined, lower case, starting with `/` and not ending in one.
fn normal_path(rest: &str) -> String {
    let path = rest.split(['?', '#']).next().unwrap_or_default().replace('\\', "/");
    let path = decode_plain(&path).to_lowercase();
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

/// A host as it is compared, or `None` if it is not one.
fn normal_host(authority: &str) -> Option<String> {
    // What stands before an @ is a user name, whatever it looks like.
    let authority = authority.rsplit('@').next().unwrap_or_default();
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or_default()
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => host,
            _ => authority,
        }
    };
    let host = decode_plain(host).trim_end_matches('.').to_lowercase();
    let fine = |character: char| character.is_alphanumeric() || matches!(character, '.' | '-' | '_' | ':');
    (!host.is_empty() && host.chars().all(fine)).then_some(host)
}

/// Splits what follows `scheme://` into the host part and the rest.
fn split_authority(after: &str) -> (&str, &str) {
    match after.find(['/', '?', '#', '\\']) {
        Some(at) => (&after[..at], &after[at..]),
        None => (after, ""),
    }
}

/// Reads an `http://` or `https://` address. `None` for anything else.
pub fn place(address: &str) -> Option<Place> {
    let address = address.trim();
    let lower = address.to_ascii_lowercase();
    let after = if lower.starts_with("https://") {
        &address[8..]
    } else if lower.starts_with("http://") {
        &address[7..]
    } else {
        return None;
    };
    let (authority, rest) = split_authority(after);
    Some(Place { host: normal_host(authority)?, path: normal_path(rest) })
}

/// Whether `host` is written the way a browser's address bar takes for a
/// site and not for search words: `localhost`, four numbers, or a name
/// whose last part is two or more letters.
fn looks_like_a_host(host: &str) -> bool {
    if host == "localhost" {
        return true;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 || labels.iter().any(|label| label.is_empty()) {
        return false;
    }
    if labels.len() == 4 && labels.iter().all(|label| label.parse::<u8>().is_ok()) {
        return true;
    }
    let last = labels[labels.len() - 1];
    last.len() >= 2 && last.chars().all(|character| character.is_alphabetic())
}

/// The address that typing `text` would load.
///
/// Text with `http://` or `https://` in front is an address wherever it is
/// typed. Without that, `example.com/page` is an address only in a
/// browser's address bar, so it counts only when `in_browser` says the
/// text goes to a browser; elsewhere it may as well be a file name. One
/// line break at the end, the Return that loads the page, is ignored.
/// Text with a space in it is not an address: a browser searches for it.
pub fn typed_place(text: &str, in_browser: bool) -> Option<Place> {
    let text = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .or_else(|| text.strip_suffix('\r'))
        .unwrap_or(text)
        .trim_matches(' ');
    if text.is_empty() || text.chars().any(|character| character.is_whitespace() || character.is_control()) {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return place(text);
    }
    if !in_browser || lower.contains("://") || text.contains('@') {
        return None;
    }
    let found = place(&format!("http://{text}"))?;
    looks_like_a_host(&found.host).then_some(found)
}

impl Pattern {
    /// Reads an entry as the user writes it: `example.com`,
    /// `example.com/part`, `*.example.com`, `https://example.com/` or `*`.
    pub fn parse(text: &str) -> Result<Pattern, String> {
        let text = text.trim();
        if text == "*" {
            return Ok(Pattern { host: String::new(), path: String::new() });
        }
        if text.is_empty() {
            return Err("an entry is empty".to_string());
        }
        if text.chars().any(|character| character.is_whitespace() || character.is_control()) {
            return Err(format!("{text:?} has a space in it; write one site per entry"));
        }
        let lower = text.to_ascii_lowercase();
        let after = if lower.starts_with("https://") {
            &text[8..]
        } else if lower.starts_with("http://") {
            &text[7..]
        } else if lower.contains("://") {
            return Err(format!("{text:?} is not a web site: only http and https sites are listed"));
        } else {
            text
        };
        let (authority, rest) = split_authority(after);
        if authority.contains('@') {
            return Err(format!("{text:?} has a user name in it; write the site alone"));
        }
        let authority = authority.strip_prefix("*.").unwrap_or(authority);
        if authority.contains('*') || rest.contains('*') {
            return Err(format!(
                "{text:?}: a * stands for every site only when it is alone; a site already stands for \
                 its subdomains, and a path for everything below it"
            ));
        }
        let host = normal_host(authority).ok_or_else(|| format!("{text:?} does not name a site"))?;
        let path = normal_path(rest);
        Ok(Pattern { host, path: if path == "/" { String::new() } else { path } })
    }

    /// Whether the entry covers `place`.
    pub fn matches(&self, place: &Place) -> bool {
        host_covers(self.host.as_bytes(), place.host.as_bytes())
            && path_covers(self.path.as_bytes(), place.path.as_bytes())
    }

    /// How specific the entry is: the parts of its host, then the length
    /// of its path.
    fn weight(&self) -> Weight {
        (labels(self.host.as_bytes()), self.path.len())
    }

    /// The entry written out.
    pub fn text(&self) -> String {
        if self.host.is_empty() {
            "*".to_string()
        } else {
            format!("{}{}", self.host, self.path)
        }
    }
}

/// The user's two lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    allow: Vec<Pattern>,
    block: Vec<Pattern>,
}

impl Rules {
    /// Reads both lists. The error names the entry that is not usable.
    pub fn new(allow: &[String], block: &[String]) -> Result<Rules, String> {
        let read =
            |list: &[String]| list.iter().map(|entry| Pattern::parse(entry)).collect::<Result<Vec<_>, _>>();
        Ok(Rules { allow: read(allow)?, block: read(block)? })
    }

    /// Whether neither list has an entry.
    pub fn is_empty(&self) -> bool {
        self.allow.is_empty() && self.block.is_empty()
    }

    /// These rules with `more` added to the allow list. The block list
    /// keeps its say: an entry there that is as specific still wins.
    pub fn allowing(&self, more: &[String]) -> Result<Rules, String> {
        let mut rules = self.clone();
        for entry in more {
            rules.allow.push(Pattern::parse(entry)?);
        }
        Ok(rules)
    }

    /// Where `place` stands. The most specific entry that covers it
    /// decides, and the block list wins a tie.
    pub fn standing(&self, place: &Place) -> Standing {
        let best = |list: &[Pattern]| {
            strongest(list.iter().filter(|pattern| pattern.matches(place)).map(Pattern::weight))
        };
        standing_of(best(&self.allow), best(&self.block))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(address: &str) -> Place {
        place(address).unwrap_or_else(|| panic!("{address} should be an address"))
    }

    fn rules(allow: &[&str], block: &[&str]) -> Rules {
        let list = |entries: &[&str]| entries.iter().map(|entry| entry.to_string()).collect::<Vec<_>>();
        Rules::new(&list(allow), &list(block)).expect("usable lists")
    }

    #[test]
    fn an_address_is_read_into_host_and_path() {
        let place = at("HTTPS://WWW.Example.COM:8443/a/b/?q=1#top");
        assert_eq!(place.host, "www.example.com");
        assert_eq!(place.path, "/a/b");
        assert_eq!(place.site(), "example.com");
        assert_eq!(at("http://example.com").path, "/");
        assert_eq!(at("http://example.com.").host, "example.com");
        assert_eq!(at("http://[::1]:8080/x").host, "::1");
        assert_eq!(place_none("ftp://example.com"), None);
        assert_eq!(place_none("example.com"), None);
        assert_eq!(place_none("https:///nothing"), None);
    }

    fn place_none(address: &str) -> Option<Place> {
        place(address)
    }

    #[test]
    fn the_host_is_the_one_a_browser_would_go_to() {
        // What stands before the @ is a user name.
        assert_eq!(at("https://good.example@evil.example/").host, "evil.example");
        assert_eq!(at("https://good.example:pw@evil.example:443/").host, "evil.example");
        // A browser reads a backslash as a slash.
        assert_eq!(at("https://evil.example\\@good.example/").host, "evil.example");
        // And undoes %XX in a host.
        assert_eq!(at("https://ex%61mple.com/").host, "example.com");
        assert_eq!(site_of("www.example.com"), "example.com");
        assert_eq!(site_of("www.com"), "www.com");
    }

    #[test]
    fn a_path_cannot_be_disguised() {
        assert_eq!(at("https://x.example/a/../private/./file").path, "/private/file");
        assert_eq!(at("https://x.example/a/%2e%2e/private").path, "/private");
        assert_eq!(at("https://x.example//Private//").path, "/private");
        assert_eq!(at("https://x.example/%70rivate").path, "/private");
        assert_eq!(at("https://x.example/..\\..\\private").path, "/private");
        // A %2F stays what it is: to a server it is not a slash.
        assert_eq!(at("https://x.example/a%2Fb").path, "/a%2fb");
        assert_eq!(at("https://x.example/100%").path, "/100%");
        assert_eq!(at("https://x.example/%zz%4").path, "/%zz%4");
    }

    #[test]
    fn an_entry_covers_the_site_and_its_subdomains() {
        let lists = rules(&["wikipedia.org"], &[]);
        assert_eq!(lists.standing(&at("https://wikipedia.org/")), Standing::Allowed);
        assert_eq!(lists.standing(&at("https://en.wikipedia.org/wiki/Rust")), Standing::Allowed);
        assert_eq!(lists.standing(&at("https://notwikipedia.org/")), Standing::Unlisted);
        assert_eq!(lists.standing(&at("https://wikipedia.org.evil.example/")), Standing::Unlisted);
        assert_eq!(lists.standing(&at("https://evil.example/wikipedia.org")), Standing::Unlisted);
    }

    #[test]
    fn an_entry_can_name_a_part_of_a_site() {
        let lists = rules(&["github.com/rust-lang"], &[]);
        assert_eq!(lists.standing(&at("https://github.com/rust-lang")), Standing::Allowed);
        assert_eq!(lists.standing(&at("https://github.com/Rust-Lang/rust?tab=readme")), Standing::Allowed);
        assert_eq!(lists.standing(&at("https://github.com/rust-language")), Standing::Unlisted);
        assert_eq!(lists.standing(&at("https://github.com/other/../rust-lang/x")), Standing::Allowed);
        assert_eq!(lists.standing(&at("https://github.com/rust-lang/../other")), Standing::Unlisted);
    }

    #[test]
    fn the_more_specific_entry_decides_and_a_tie_blocks() {
        let lists = rules(&["docs.google.com", "example.com"], &["google.com", "example.com/private"]);
        assert_eq!(lists.standing(&at("https://docs.google.com/d/1")), Standing::Allowed);
        assert_eq!(lists.standing(&at("https://mail.google.com/")), Standing::Blocked);
        assert_eq!(lists.standing(&at("https://example.com/public")), Standing::Allowed);
        assert_eq!(lists.standing(&at("https://example.com/private/x")), Standing::Blocked);
        let tie = rules(&["example.com"], &["example.com"]);
        assert_eq!(tie.standing(&at("https://example.com/")), Standing::Blocked);
        let all_but = rules(&["*"], &["facebook.com"]);
        assert_eq!(all_but.standing(&at("https://anything.example/")), Standing::Allowed);
        assert_eq!(all_but.standing(&at("https://m.facebook.com/")), Standing::Blocked);
        let only = rules(&["intranet.example"], &["*"]);
        assert_eq!(only.standing(&at("https://intranet.example/")), Standing::Allowed);
        assert_eq!(only.standing(&at("https://other.example/")), Standing::Blocked);
    }

    #[test]
    fn entries_are_read_as_people_write_them() {
        for (written, text) in [
            ("Example.com", "example.com"),
            ("https://example.com/", "example.com"),
            ("*.example.com", "example.com"),
            ("example.com/Docs/", "example.com/docs"),
            ("localhost:8080", "localhost"),
            ("*", "*"),
        ] {
            assert_eq!(Pattern::parse(written).map(|pattern| pattern.text()), Ok(text.to_string()));
        }
        for unusable in ["", "two sites", "ftp://example.com", "user@example.com", "exa*mple.com", "a.com/*"]
        {
            assert!(Pattern::parse(unusable).is_err(), "{unusable:?} should be refused");
        }
        assert!(Rules::new(&["fine.example".to_string(), "not fine".to_string()], &[]).is_err());
        assert!(rules(&[], &[]).is_empty());

        // Entries added later are allowed, and what was blocked stays blocked.
        let more = rules(&[], &["shop.example"])
            .allowing(&["news.example".to_string(), "shop.example".to_string()])
            .expect("usable entries");
        assert_eq!(more.standing(&at("https://news.example/")), Standing::Allowed);
        assert_eq!(more.standing(&at("https://shop.example/")), Standing::Blocked);
        assert!(rules(&[], &[]).allowing(&["not one".to_string()]).is_err());
    }

    #[test]
    fn typed_text_is_an_address_where_a_browser_would_load_it() {
        let host = |text: &str, in_browser: bool| typed_place(text, in_browser).map(|place| place.host);
        assert_eq!(host("https://example.com/page\n", false), Some("example.com".to_string()));
        assert_eq!(host("https://example.com", false), Some("example.com".to_string()));
        assert_eq!(host("example.com/page\n", true), Some("example.com".to_string()));
        assert_eq!(host("news.ycombinator.com", true), Some("news.ycombinator.com".to_string()));
        assert_eq!(host("localhost:3000", true), Some("localhost".to_string()));
        assert_eq!(host("192.168.1.1", true), Some("192.168.1.1".to_string()));
        // Outside a browser the same words may be a file name.
        assert_eq!(host("report.pdf\n", false), None);
        assert_eq!(host("example.com", false), None);
        // Search words, prose, a mail address, a number.
        assert_eq!(host("odd lots transcript\n", true), None);
        assert_eq!(host("https://example.com and more", true), None);
        assert_eq!(host("someone@example.com", true), None);
        assert_eq!(host("3.14", true), None);
        assert_eq!(host("transcript", true), None);
        assert_eq!(host("file:///etc/passwd", true), None);
        assert_eq!(host("", true), None);
    }

    #[test]
    fn the_verdict_on_a_site_follows_the_list_then_the_answers_then_the_setting() {
        let of = |standing, declined, granted, unlisted, own_browser| {
            verdict(Use { standing, declined, granted, unlisted, own_browser })
        };
        // The block list holds against everything.
        assert_eq!(
            of(Standing::Blocked, false, true, Unlisted::Allow, true),
            Verdict::Refuse(Refused::Blocked)
        );
        assert_eq!(of(Standing::Allowed, true, false, Unlisted::Block, false), Verdict::Free);
        // On neither list: a no before a yes, then the setting.
        assert_eq!(
            of(Standing::Unlisted, true, true, Unlisted::Allow, true),
            Verdict::Refuse(Refused::Declined)
        );
        assert_eq!(of(Standing::Unlisted, false, true, Unlisted::Block, false), Verdict::Free);
        assert_eq!(of(Standing::Unlisted, false, false, Unlisted::Ask, false), Verdict::Ask);
        assert_eq!(of(Standing::Unlisted, false, false, Unlisted::Ask, true), Verdict::Free);
        assert_eq!(
            of(Standing::Unlisted, false, false, Unlisted::Block, true),
            Verdict::Refuse(Refused::NotListed)
        );
    }

    #[test]
    fn an_entry_covers_at_a_dot_and_at_a_slash_only() {
        assert!(host_covers(b"example.com", b"example.com"));
        assert!(host_covers(b"example.com", b"www.example.com"));
        assert!(!host_covers(b"example.com", b"notexample.com"));
        assert!(!host_covers(b"example.com", b"example.com.evil.test"));
        assert!(host_covers(b"", b"anything.test"));
        assert!(path_covers(b"/rust-lang", b"/rust-lang/cargo"));
        assert!(!path_covers(b"/rust-lang", b"/rust-language"));
        assert_eq!((labels(b""), labels(b"localhost"), labels(b"docs.google.com")), (0, 1, 3));
        assert!(within("api.github.com", "github.com") && !within("github.com", ""));
    }
}
