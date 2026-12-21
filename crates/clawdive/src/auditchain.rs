//! What makes the approval log tamper-evident.
//!
//! The log is a file of the user's own, and anything running as the user
//! can write to it. That cannot be prevented from here. What can be done
//! is to make a change show:
//!
//! * **A chain.** Every entry carries a number and a hash of itself and of
//!   the entry before it. Change an entry, take one out or put one in, and
//!   every hash after it is wrong.
//! * **An anchor.** A chain can still be cut off at its end, or rewritten
//!   whole with new hashes, and be consistent. So the number and hash of
//!   the last entry are also kept somewhere else: in the macOS Keychain,
//!   and, where approvals go to a phone, in the notification itself. A
//!   log that ends before the anchor has lost entries; one whose last hash
//!   differs from it was rewritten.
//!
//! Neither is proof against someone who knows all this and has the user's
//! account: they can rewrite the file and the Keychain item together. The
//! notifications on the phone they cannot reach. See
//! `docs/approval-log-integrity.md` for what each layer shows and what
//! would take more.
//!
//! A line of the log is a JSON object whose last field is `chain`:
//!
//! ```text
//! {"at":"…","event":"approved","id":"…","seq":57,"chain":"9f2c…"}
//! ```
//!
//! `chain` is the SHA-256, in hex, of the previous entry's `chain`, a line
//! break, and this line without its `chain` field. The first entry follows
//! on a row of zeros, or, in a log that was begun before there was a
//! chain, on the hash of everything that was in the file until then.

use sha2::{Digest, Sha256};

/// What the first entry of a new log follows on.
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
/// How a sealed line ends, before the hash.
const FIELD: &str = ",\"chain\":\"";
/// The length of a hash in hex.
const HEX: usize = 64;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The hash of some bytes, in hex.
pub fn hash(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// The hash that links `body`, an entry without its `chain` field, to the
/// entry before it.
pub fn link(previous: &str, body: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(previous.as_bytes());
    hasher.update(b"\n");
    hasher.update(body.as_bytes());
    hex(&hasher.finalize())
}

/// Puts `chain` into `body`, a JSON object, as its last field.
pub fn seal(body: &str, chain: &str) -> Option<String> {
    let open = body.strip_suffix('}')?;
    // An empty object has no field for the comma to follow.
    let field = if open.trim_end().ends_with('{') { &FIELD[1..] } else { FIELD };
    Some(format!("{open}{field}{chain}\"}}"))
}

/// Takes a sealed line apart into the entry without its `chain` field,
/// exactly as it was hashed, and the hash. `None` for a line that has no
/// chain at its end.
pub fn unseal(line: &str) -> Option<(String, &str)> {
    let inner = line.strip_suffix("\"}")?;
    let chain = inner.get(inner.len().checked_sub(HEX)?..)?;
    if !chain.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) {
        return None;
    }
    let before = &inner[..inner.len() - HEX];
    let body = before.strip_suffix(FIELD).or_else(|| before.strip_suffix(&FIELD[1..]))?;
    Some((format!("{body}}}"), chain))
}

/// The number an entry carries, read from its text.
fn seq_of(body: &str) -> Option<u64> {
    serde_json::from_str::<serde_json::Value>(body).ok()?.get("seq")?.as_u64()
}

/// Adds `record`, a JSON object, to the chained file at `path` and returns
/// the chain's new head. The entry gets the next number as `seq`.
///
/// The file is created if it is not there, readable and writable by its
/// owner only. One writer at a time: the file is locked while the entry
/// before is read and the new one written, since two entries written at
/// once would both follow on the same one.
pub fn append_to(path: &std::path::Path, record: &serde_json::Value) -> anyhow::Result<Head> {
    use anyhow::Context;
    use std::io::{Read, Write};
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).read(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).with_context(|| format!("opening {}", path.display()))?;
    file.lock().with_context(|| format!("locking {}", path.display()))?;
    let mut so_far = String::new();
    file.read_to_string(&mut so_far).with_context(|| format!("reading {}", path.display()))?;
    if !so_far.is_empty() && !so_far.ends_with('\n') {
        // A line cut short by a crash. It stays, on a line of its own.
        file.write_all(b"\n").with_context(|| format!("writing {}", path.display()))?;
        so_far.push('\n');
    }
    let (previous, seq) = next_after(&so_far);
    let mut record = record.clone();
    if let Some(fields) = record.as_object_mut() {
        fields.insert("seq".into(), serde_json::json!(seq));
    }
    let body = record.to_string();
    let chain = link(&previous, &body);
    let line = seal(&body, &chain).context("an entry of a chained log has to be a JSON object")?;
    writeln!(file, "{line}").with_context(|| format!("writing {}", path.display()))?;
    file.sync_data().with_context(|| format!("saving {}", path.display()))?;
    Ok(Head { seq, chain })
}

/// The last entry of a chain: its number and its hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// How many entries the chain has had, this one included.
    pub seq: u64,
    /// This entry's hash.
    pub chain: String,
}

impl Head {
    /// The head as it is kept in an anchor: `57:9f2c…`.
    pub fn text(&self) -> String {
        format!("{}:{}", self.seq, self.chain)
    }

    /// Reads a head written by [`Head::text`]. A hash may be given short,
    /// as the phone shows it: at least eight characters.
    pub fn parse(text: &str) -> Option<Head> {
        let (seq, chain) = text.trim().split_once(':')?;
        let chain = chain.trim().to_ascii_lowercase();
        let hexadecimal = chain.bytes().all(|byte| byte.is_ascii_hexdigit());
        ((8..=HEX).contains(&chain.len()) && hexadecimal).then_some(())?;
        Some(Head { seq: seq.trim().parse().ok()?, chain })
    }

    /// The few characters of the hash that a person can compare.
    pub fn short(&self) -> &str {
        &self.chain[..self.chain.len().min(12)]
    }
}

/// What an entry about to be written follows on: the hash before it, and
/// the number it gets. `text` is the log so far.
pub fn next_after(text: &str) -> (String, u64) {
    let last = text.lines().rev().find(|line| !line.trim().is_empty());
    match last.and_then(unseal) {
        Some((body, chain)) => (chain.to_string(), seq_of(&body).map_or(1, |seq| seq + 1)),
        // An empty log, or one from before there was a chain: the new
        // chain follows on all of it.
        None if text.trim().is_empty() => (GENESIS.to_string(), 1),
        None => (hash(text.as_bytes()), 1),
    }
}

/// What a look through the whole log found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    /// Entries in the chain.
    pub entries: u64,
    /// Lines from before there was a chain. They are covered as a whole:
    /// a change to any of them breaks the first chained entry.
    pub earlier_lines: u64,
    /// The last entry, if the chain has one.
    pub head: Option<Head>,
    /// What is wrong, in words, with the line it was found at.
    pub problems: Vec<String>,
}

impl Report {
    /// Whether the chain holds from its first entry to its last.
    pub fn intact(&self) -> bool {
        self.problems.is_empty()
    }
}

/// Walks the log and checks every link.
pub fn verify(text: &str) -> Report {
    let mut report = Report::default();
    let mut previous: Option<String> = None;
    let mut seq = 0u64;
    let mut offset = 0usize;
    for (index, raw) in text.split_inclusive('\n').enumerate() {
        let start = offset;
        offset += raw.len();
        let line = raw.trim_end_matches(['\n', '\r']);
        if line.trim().is_empty() {
            continue;
        }
        let number = index + 1;
        let Some((body, chain)) = unseal(line) else {
            if previous.is_none() {
                report.earlier_lines += 1;
            } else {
                report.problems.push(format!(
                    "line {number} has no chain: it was not written by ClawDive, or its chain was taken off"
                ));
            }
            continue;
        };
        // The first chained entry follows on everything before it.
        let expected_previous = previous.clone().unwrap_or_else(|| {
            if report.earlier_lines == 0 {
                GENESIS.to_string()
            } else {
                hash(&text.as_bytes()[..start])
            }
        });
        if link(&expected_previous, &body) != chain {
            report.problems.push(if previous.is_none() && report.earlier_lines > 0 {
                format!(
                    "line {number}, the first of the chain, does not follow on the {} line(s) before it: one \
                     of them was changed, or this entry was",
                    report.earlier_lines
                )
            } else {
                format!(
                    "line {number} does not follow on the entry before it: it was changed, or an entry before \
                     it was changed, removed or put in"
                )
            });
        }
        let found = seq_of(&body);
        if found != Some(seq + 1) {
            report.problems.push(match found {
                Some(found) => format!("line {number} is entry {found} where entry {} belongs", seq + 1),
                None => format!("line {number} has no entry number"),
            });
        }
        seq = found.unwrap_or(seq + 1);
        report.entries += 1;
        previous = Some(chain.to_string());
        report.head = Some(Head { seq, chain: chain.to_string() });
    }
    report
}

/// How a log's last entry stands against an anchor kept elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Against {
    /// The log ends exactly where the anchor says.
    Matches,
    /// The log has gone on since the anchor was written. That is what a
    /// phone notification from earlier shows; `true` if the entry the
    /// anchor names is in the log with that hash.
    Later(bool),
    /// The log ends before the anchor: entries are missing from its end.
    Missing(u64),
    /// Same length, another hash: the log was rewritten.
    Rewritten,
}

/// Compares a log with an anchor. A short hash in the anchor matches the
/// start of the full one.
pub fn against(text: &str, anchor: &Head) -> Against {
    let report = verify(text);
    let last = report.head.as_ref().map_or(0, |head| head.seq);
    if last < anchor.seq {
        return Against::Missing(anchor.seq - last);
    }
    // The entry the anchor names, wherever it is in the log.
    let named = text.lines().filter_map(unseal).find(|(body, _)| seq_of(body) == Some(anchor.seq));
    let same = named.is_some_and(|(_, chain)| chain.starts_with(&anchor.chain));
    match (last == anchor.seq, same) {
        (true, true) => Against::Matches,
        (true, false) => Against::Rewritten,
        (false, same) => Against::Later(same),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes entries the way the log does.
    fn log(bodies: &[&str]) -> String {
        let mut text = String::new();
        for body in bodies {
            let (previous, seq) = next_after(&text);
            let body = body.replace("SEQ", &seq.to_string());
            text.push_str(&seal(&body, &link(&previous, &body)).unwrap());
            text.push('\n');
        }
        text
    }

    fn three() -> String {
        log(&[
            r#"{"event":"requested","id":"a","seq":SEQ}"#,
            r#"{"event":"approved","id":"a","seq":SEQ}"#,
            r#"{"event":"requested","id":"b","seq":SEQ}"#,
        ])
    }

    #[test]
    fn a_line_is_sealed_and_taken_apart_again() {
        let body = r#"{"event":"approved","seq":1}"#;
        let chain = link(GENESIS, body);
        let line = seal(body, &chain).unwrap();
        assert!(line.ends_with(&format!(",\"chain\":\"{chain}\"}}")));
        // It is still one JSON object, with the chain as a field.
        let parsed: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(parsed["chain"], chain.as_str());
        assert_eq!(unseal(&line), Some((body.to_string(), chain.as_str())));
        assert_eq!(unseal(body), None);
        assert_eq!(unseal(r#"{"chain":"not a hash"}"#), None);
        assert_eq!(seal("{}", &chain).unwrap(), format!("{{\"chain\":\"{chain}\"}}"));
        assert_eq!(seal("not an object", &chain), None);
    }

    #[test]
    fn an_untouched_log_holds_from_its_first_entry_to_its_last() {
        let text = three();
        let report = verify(&text);
        assert!(report.intact(), "{report:?}");
        assert_eq!((report.entries, report.earlier_lines), (3, 0));
        assert_eq!(report.head.as_ref().unwrap().seq, 3);
        assert_eq!(verify(""), Report::default());
    }

    #[test]
    fn a_changed_removed_or_added_entry_shows() {
        let text = three();
        let lines: Vec<&str> = text.lines().collect();

        // An outcome turned from declined into approved, as it were.
        let changed = text.replacen("\"approved\"", "\"declined\"", 1);
        let report = verify(&changed);
        assert_eq!(report.problems.len(), 1, "{report:?}");
        assert!(report.problems[0].starts_with("line 2 does not follow"), "{report:?}");

        // An entry taken out of the middle: the next one follows on the
        // wrong hash and has the wrong number.
        let removed = format!("{}\n{}\n", lines[0], lines[2]);
        let report = verify(&removed);
        assert!(report.problems.iter().any(|p| p.starts_with("line 2 does not follow")), "{report:?}");
        assert!(report.problems.iter().any(|p| p.contains("is entry 3 where entry 2 belongs")), "{report:?}");

        // A line put in by hand.
        let added =
            format!("{}\n{{\"event\":\"approved\",\"id\":\"x\"}}\n{}\n{}\n", lines[0], lines[1], lines[2]);
        let report = verify(&added);
        assert!(report.problems.iter().any(|p| p.starts_with("line 2 has no chain")), "{report:?}");

        // Two entries in the other order.
        let swapped = format!("{}\n{}\n{}\n", lines[1], lines[0], lines[2]);
        assert!(!verify(&swapped).intact());
    }

    #[test]
    fn a_log_from_before_the_chain_is_covered_as_a_whole() {
        let earlier = "{\"event\":\"requested\",\"id\":\"old\"}\n{\"event\":\"approved\",\"id\":\"old\"}\n";
        let mut text = earlier.to_string();
        for body in
            [r#"{"event":"requested","id":"a","seq":SEQ}"#, r#"{"event":"declined","id":"a","seq":SEQ}"#]
        {
            let (previous, seq) = next_after(&text);
            let body = body.replace("SEQ", &seq.to_string());
            text.push_str(&seal(&body, &link(&previous, &body)).unwrap());
            text.push('\n');
        }
        let report = verify(&text);
        assert!(report.intact(), "{report:?}");
        assert_eq!((report.entries, report.earlier_lines), (2, 2));

        // A change to one of the old lines breaks the first chained entry.
        let changed = text.replacen("\"approved\",\"id\":\"old\"", "\"declined\",\"id\":\"old\"", 1);
        let report = verify(&changed);
        assert!(report.problems[0].contains("the first of the chain"), "{report:?}");
    }

    #[test]
    fn an_anchor_shows_a_log_cut_short_or_written_anew() {
        let text = three();
        let head = verify(&text).head.unwrap();
        assert_eq!(against(&text, &head), Against::Matches);
        assert_eq!(Head::parse(&head.text()), Some(head.clone()));

        // The last entry cut off: the chain that is left is sound, and
        // only the anchor knows there was more.
        let cut: String = text.lines().take(2).map(|line| format!("{line}\n")).collect();
        assert!(verify(&cut).intact());
        assert_eq!(against(&cut, &head), Against::Missing(1));

        // Written anew with the same number of entries.
        let anew = log(&[
            r#"{"event":"requested","id":"a","seq":SEQ}"#,
            r#"{"event":"declined","id":"a","seq":SEQ}"#,
            r#"{"event":"requested","id":"b","seq":SEQ}"#,
        ]);
        assert!(verify(&anew).intact());
        assert_eq!(against(&anew, &head), Against::Rewritten);

        // An anchor from earlier, such as a notification on the phone,
        // with the hash as short as it is shown there.
        let earlier = Head { seq: 2, chain: verify(&cut).head.unwrap().short().to_string() };
        assert_eq!(against(&text, &earlier), Against::Later(true));
        assert_eq!(against(&anew, &earlier), Against::Later(false));
        assert_eq!(Head::parse("2:abcdef12"), Some(Head { seq: 2, chain: "abcdef12".into() }));
        assert_eq!(Head::parse("2:abc"), None);
        assert_eq!(Head::parse("two:abcdef12"), None);
    }
}
