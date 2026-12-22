//! Keeping secrets on the Mac.
//!
//! What a command-line tool prints goes to the model, and with a hosted
//! model that means off this machine. Before it does, this module blanks
//! what looks like a secret: keys and tokens in the forms the big services
//! use, private keys, passwords and secrets written as `name: value`,
//! credentials inside URLs, one-time codes, and payment card numbers.
//!
//! Each is replaced with a note saying what was there, so that the model
//! knows something was withheld and does not mistake the gap for an error.
//!
//! This works on shapes, and so has two limits. It does not understand what
//! it reads: a password in a sentence ("the door code is tulip-horse"), a
//! private conversation, or anything personal that has no telltale form
//! passes through. And a shape can match something harmless, which is then
//! blanked for nothing. The user can add shapes of their own, and can turn
//! the whole thing off.

use crate::config::PrivacyConfig;
use anyhow::{Context, Result};
use regex::{Captures, Regex};
use std::collections::BTreeMap;

/// One thing to look for.
struct Rule {
    /// What it is, in the note left in its place and in the report.
    label: &'static str,
    pattern: Regex,
    /// The capture group that holds the secret. 0 for the whole match.
    group: usize,
    /// A further check on the captured text.
    check: fn(&str) -> bool,
}

fn always(_: &str) -> bool {
    true
}

/// Whether the digits in `text` pass the Luhn check that payment card
/// numbers satisfy.
fn luhn(text: &str) -> bool {
    let digits: Vec<u32> = text.chars().filter_map(|c| c.to_digit(10)).collect();
    if !(13..=19).contains(&digits.len()) {
        return false;
    }
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(index, digit)| match (index % 2, digit * 2) {
            (0, _) => *digit,
            (_, doubled) if doubled > 9 => doubled - 9,
            (_, doubled) => doubled,
        })
        .sum();
    sum.is_multiple_of(10)
}

/// A value after a name such as `token` or `api_key`: long enough to be a
/// credential, and not a count or a date, which such names also carry
/// (`max_tokens: 16000`, `token_expires: 2026-12-19`).
fn credential_like(value: &str) -> bool {
    value.chars().count() >= 8
        && value.chars().any(|c| c.is_ascii_alphabetic())
        && !value.chars().all(|c| c.is_ascii_digit() || "-:.TZ+".contains(c))
}

fn rules() -> Vec<Rule> {
    let rule = |label, pattern: &str, group, check| Rule {
        label,
        pattern: Regex::new(pattern).expect("a fixed, valid pattern"),
        group,
        check,
    };
    vec![
        // Whole blocks first, so that the rules below do not nibble at them.
        rule(
            "private key",
            r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----",
            0,
            always,
        ),
        // A block cut off before its end, by the output limit for instance.
        rule("private key", r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*", 0, always),
        // Tokens in the forms their issuers use.
        rule("GitHub token", r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{30,})\b", 0, always),
        rule("API key", r"\bsk-[A-Za-z0-9_-]{20,}", 0, always),
        rule("API key", r"\b(?:sk|rk|pk)_live_[A-Za-z0-9]{16,}\b", 0, always),
        rule("API key", r"\bAIza[0-9A-Za-z_-]{35}\b", 0, always),
        rule("AWS access key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", 0, always),
        rule("Slack token", r"\bxox[abeprs]-[A-Za-z0-9-]{10,}", 0, always),
        rule("access token", r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}", 0, always),
        rule("credential", r"(?i)\b(?:bearer|basic)\s+([A-Za-z0-9._~+/=-]{16,})", 1, always),
        rule("password in a URL", r"://[^/\s:@]+:([^@\s/]{3,})@", 1, always),
        // name: value, name = value, "name": "value", and "the password is value".
        rule(
            "password or secret",
            r#"(?i)\b[a-z0-9_.-]*(?:password|passwd|passphrase|passcode|secret)[a-z0-9_.-]*["']?(?:\s*[:=]\s*|\s+is\s+)["']?([^\s"',;]{4,})"#,
            1,
            always,
        ),
        rule(
            "token or key",
            r#"(?i)\b[a-z0-9_.-]*(?:token|api[_-]?key|apikey|access[_-]?key|private[_-]?key|credential)[a-z0-9_.-]*["']?(?:\s*[:=]\s*|\s+is\s+)["']?([^\s"',;]{8,})"#,
            1,
            credential_like,
        ),
        // One-time codes, as mail and messages word them.
        rule(
            "one-time code",
            r"(?i)\b(?:verification|security|login|log-in|sign-?in|one[- ]time|2fa|two-factor|authentication|confirmation|access)\s+(?:code|pin|passcode|password)\b[^\n\d]{0,30}\b(\d{4,8})\b",
            1,
            always,
        ),
        rule("one-time code", r"(?i)\b(?:otp|passcode)\b[^\n\d]{0,20}\b(\d{4,8})\b", 1, always),
        rule("one-time code", r"(?i)\b(\d{4,8})\s+is\s+your\b[^\n]{0,30}\bcode\b", 1, always),
        // The same in German, French and Italian. On the first run on a
        // Mac set to German, codes in message previews were not caught.
        rule(
            "one-time code",
            r"(?i)\b(?:best[aä]tigungs|sicherheits|verifizierungs|verifikations|anmelde|login|einmal|zugangs|aktivierungs|freischalt|authentifizierungs|sms)-?(?:code|pin|kennwort|passwort)\b[^\n\d]{0,30}\b(\d{4,8})\b",
            1,
            always,
        ),
        rule("one-time code", r"(?i)\b(?:m?tan|einmalkennwort)\b[^\n\d]{0,20}\b(\d{4,8})\b", 1, always),
        rule(
            "one-time code",
            r"(?i)\b(?:ihr|dein|votre|ton|il\s+tuo|il\s+suo)\s+(?:code|codice)\b[^\n\d]{0,30}\b(\d{4,8})\b",
            1,
            always,
        ),
        rule(
            "one-time code",
            r"(?i)\b(\d{4,8})\s+(?:ist|lautet|est|è)\s+(?:ihr|dein|votre|ton|il\s+tuo|il\s+suo)\b[^\n]{0,30}\b(?:code|codice)\b",
            1,
            always,
        ),
        rule(
            "one-time code",
            r"(?i)\bcode\s+d[e']\s*(?:v[ée]rification|s[ée]curit[ée]|confirmation|connexion|validation|authentification)\b[^\n\d]{0,30}\b(\d{4,8})\b",
            1,
            always,
        ),
        rule(
            "one-time code",
            r"(?i)\bcodice\s+(?:di\s+)?(?:verifica|sicurezza|conferma|accesso|autenticazione)\b[^\n\d]{0,30}\b(\d{4,8})\b",
            1,
            always,
        ),
        rule("card number", r"\b\d(?:[ -]?\d){12,18}\b", 0, luhn),
    ]
}

/// Text with its secrets blanked, and what was blanked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Redacted {
    /// The text that may leave the Mac.
    pub text: String,
    /// How many of each kind were blanked.
    pub found: BTreeMap<String, usize>,
}

impl Redacted {
    /// What was kept back, for the user: "2 GitHub tokens, 1 card number".
    /// `None` if nothing was.
    pub fn summary(&self) -> Option<String> {
        if self.found.is_empty() {
            return None;
        }
        let parts: Vec<String> = self
            .found
            .iter()
            .map(
                |(label, count)| {
                    if *count == 1 {
                        format!("1 {label}")
                    } else {
                        format!("{count} × {label}")
                    }
                },
            )
            .collect();
        Some(parts.join(", "))
    }
}

/// Blanks secrets in text before it is sent to a model.
pub struct Redactor {
    enabled: bool,
    rules: Vec<Rule>,
    extra: Vec<Regex>,
    /// Passwords the agent filled in during this task. They are blanked
    /// wherever they turn up, also when the other rules are switched off.
    filled: Vec<String>,
}

/// The shortest password that is looked for in text. A shorter one would
/// blank ordinary words.
const SHORTEST_FILLED: usize = 4;
/// What stands in for a password that was filled in.
const FILLED_LABEL: &str = "stored credential";

impl Redactor {
    /// A redactor with the built-in rules and the user's own patterns.
    pub fn new(config: &PrivacyConfig) -> Result<Redactor> {
        let extra = config
            .patterns
            .iter()
            .map(|pattern| {
                Regex::new(pattern)
                    .with_context(|| format!("privacy.patterns: {pattern:?} is not a valid pattern"))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Redactor { enabled: config.redact, rules: rules(), extra, filled: Vec::new() })
    }

    /// Has `password`, one the agent filled in, blanked from now on
    /// wherever it turns up word for word.
    pub fn also_blank(&mut self, password: &crate::credentials::Secret) {
        let password = password.expose();
        if password.chars().count() >= SHORTEST_FILLED && !self.filled.iter().any(|known| known == password) {
            self.filled.push(password.to_string());
        }
    }

    /// Whether a password the agent filled in is to be looked for.
    pub fn has_filled(&self) -> bool {
        !self.filled.is_empty()
    }

    /// Whether `text`, read off the screen, holds a password the agent
    /// filled in. Reading text from a picture puts blanks where there are
    /// none and drops them where there are, so blanks are not compared.
    pub fn shows_filled(&self, text: &str) -> bool {
        let squeezed: String = text.chars().filter(|character| !character.is_whitespace()).collect();
        self.filled.iter().any(|password| {
            let wanted: String = password.chars().filter(|character| !character.is_whitespace()).collect();
            !wanted.is_empty() && squeezed.contains(&wanted)
        })
    }

    /// Like [`Redactor::redact`], for a public web page that was fetched:
    /// web addresses in it are kept whole.
    ///
    /// A link on a public page is there to be followed, and many carry a
    /// long token in the address: a share link, a link that opens an
    /// article for free. Blanked, the link still looks like one and leads
    /// to the wrong place. The page was fetched without any sign-in, so
    /// its links are no secret of the user's. Everything in the page that
    /// is not part of an address is blanked as usual.
    pub fn redact_keeping_links(&self, text: &str) -> Redacted {
        static LINK: std::sync::LazyLock<Regex> =
            std::sync::LazyLock::new(|| Regex::new(r#"https?://[^\s<>"'`\)\]]+"#).expect("a valid pattern"));
        // Each address is taken out for the blanking and put back after.
        // The stand-ins are in a range no text uses and no rule matches.
        // A password the agent filled in is blanked wherever it stands,
        // an address included, before anything is set aside.
        let mut text = text.to_string();
        let mut filled = 0;
        for password in &self.filled {
            let hits = text.matches(password.as_str()).count();
            if hits > 0 {
                text = text.replace(password.as_str(), &format!("[withheld: {FILLED_LABEL}]"));
                filled += hits;
            }
        }
        let mut links: Vec<String> = Vec::new();
        let without = LINK.replace_all(&text, |found: &Captures<'_>| {
            links.push(found[0].to_string());
            format!("\u{e000}{}\u{e001}", links.len() - 1)
        });
        let mut cleaned = self.redact(&without);
        for (index, link) in links.iter().enumerate() {
            cleaned.text = cleaned.text.replace(&format!("\u{e000}{index}\u{e001}"), link);
        }
        if filled > 0 {
            *cleaned.found.entry(FILLED_LABEL.to_string()).or_default() += filled;
        }
        cleaned
    }

    /// Returns `text` with what looks like a secret replaced by a note.
    pub fn redact(&self, text: &str) -> Redacted {
        let mut found: BTreeMap<String, usize> = BTreeMap::new();
        let mut text = text.to_string();
        // What the agent itself filled in comes first and is not optional.
        for password in &self.filled {
            let hits = text.matches(password.as_str()).count();
            if hits > 0 {
                text = text.replace(password.as_str(), &format!("[withheld: {FILLED_LABEL}]"));
                *found.entry(FILLED_LABEL.to_string()).or_default() += hits;
            }
        }
        if !self.enabled {
            return Redacted { text, found };
        }
        for rule in &self.rules {
            let mut hits = 0;
            let replaced = rule.pattern.replace_all(&text, |captures: &Captures<'_>| {
                let whole = captures.get(0).map_or("", |m| m.as_str());
                let Some(secret) = captures.get(rule.group) else { return whole.to_string() };
                // Already blanked by an earlier rule, or not what the rule is after.
                if secret.as_str().starts_with("[withheld") || !(rule.check)(secret.as_str()) {
                    return whole.to_string();
                }
                hits += 1;
                let start = secret.start() - captures.get(0).map_or(0, |m| m.start());
                let end = start + secret.as_str().len();
                format!("{}[withheld: {}]{}", &whole[..start], rule.label, &whole[end..])
            });
            if hits > 0 {
                text = replaced.into_owned();
                *found.entry(rule.label.to_string()).or_default() += hits;
            }
        }
        for pattern in &self.extra {
            let hits = pattern.find_iter(&text).count();
            if hits > 0 {
                text = pattern.replace_all(&text, "[withheld: your pattern]").into_owned();
                *found.entry("match of your own pattern".to_string()).or_default() += hits;
            }
        }
        Redacted { text, found }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redactor() -> Redactor {
        Redactor::new(&PrivacyConfig::default()).unwrap()
    }

    fn redact(text: &str) -> String {
        redactor().redact(text).text
    }

    #[test]
    fn a_password_the_agent_filled_in_is_blanked_wherever_it_turns_up() {
        use crate::credentials::Secret;
        // Also with every other rule switched off.
        let mut off = Redactor::new(&PrivacyConfig { redact: false, ..PrivacyConfig::default() }).unwrap();
        assert!(!off.has_filled());
        let plain = "the value is correct horse battery, twice: correct horse battery";
        assert_eq!(off.redact(plain).text, plain);
        off.also_blank(&Secret::new("correct horse battery"));
        off.also_blank(&Secret::new("correct horse battery"));
        assert!(off.has_filled());
        let blanked = off.redact(plain);
        assert_eq!(
            blanked.text,
            "the value is [withheld: stored credential], twice: [withheld: stored credential]"
        );
        assert_eq!(blanked.found.get("stored credential"), Some(&2));
        // With the rules on, both kinds are blanked.
        let mut on = redactor();
        on.also_blank(&Secret::new("Tr0ub4dor&3"));
        let both = on.redact(&format!("pw Tr0ub4dor&3 and token ghp_{}", "a1B2".repeat(9)));
        assert!(!both.text.contains("Tr0ub4dor") && !both.text.contains("ghp_"), "{}", both.text);

        // Read off a screen, blanks come and go; the password is still found.
        assert!(off.shows_filled("Password: correct horse battery"));
        assert!(off.shows_filled("correcthorse battery"));
        assert!(off.shows_filled("c o r r e c t horsebattery!"));
        assert!(!off.shows_filled("correct horse"));
        assert!(!off.shows_filled(""));
        // One too short to tell from ordinary text is not looked for.
        let mut short = redactor();
        short.also_blank(&Secret::new("abc"));
        assert!(!short.has_filled());
        assert_eq!(short.redact("abc abc").text, "abc abc");
    }

    #[test]
    fn tokens_and_keys_in_their_issuers_forms_are_blanked() {
        let cases = [
            (format!("ghp_{}", "a1B2".repeat(9)), "GitHub token"),
            (format!("github_pat_{}", "x9_Y".repeat(10)), "GitHub token"),
            (format!("sk-ant-api03-{}", "Zz09".repeat(8)), "API key"),
            (format!("sk-proj-{}", "abCD".repeat(8)), "API key"),
            (format!("AIza{}", "Sy0-_aB".repeat(5)), "API key"),
            ("AKIAIOSFODNN7EXAMPLE".to_string(), "AWS access key"),
            (format!("xoxb-{}-{}", "1234567890", "abcdefghij"), "Slack token"),
            (
                format!(
                    "eyJ{}.eyJ{}.{}",
                    "hbGciOiJIUzI1NiJ9", "zdWIiOiIxMjM0NTY3ODkwIn0", "SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV"
                ),
                "access token",
            ),
        ];
        for (secret, label) in cases {
            let line = format!("before {secret} after");
            let cleaned = redactor().redact(&line);
            assert_eq!(cleaned.text, format!("before [withheld: {label}] after"), "{line}");
            assert_eq!(cleaned.found.get(label), Some(&1), "{line}");
        }
    }

    #[test]
    fn passwords_and_secrets_written_as_a_name_and_a_value_are_blanked() {
        assert_eq!(redact("password: hunter22"), "password: [withheld: password or secret]");
        assert_eq!(redact("DB_PASSWORD=s3cr3t!x"), "DB_PASSWORD=[withheld: password or secret]");
        assert_eq!(
            redact(r#"{"client_secret": "abcd1234", "id": 7}"#),
            r#"{"client_secret": "[withheld: password or secret]", "id": 7}"#
        );
        assert_eq!(
            redact("The wifi password is tulip-horse-42."),
            "The wifi password is [withheld: password or secret]"
        );
        assert_eq!(redact("api_key = k9Xw2mQp7LrT"), "api_key = [withheld: token or key]");
        assert_eq!(
            redact("Authorization: Bearer abcdefghijklmnop1234"),
            "Authorization: Bearer [withheld: credential]"
        );
        assert_eq!(
            redact("clone https://alex:p4ssw0rd@example.com/repo.git"),
            "clone https://alex:[withheld: password in a URL]@example.com/repo.git"
        );
        let key =
            "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk\nAAAA\n-----END OPENSSH PRIVATE KEY-----";
        assert_eq!(redact(&format!("key:\n{key}\nend")), "key:\n[withheld: private key]\nend");
        // Cut off before its end, the rest goes too.
        assert_eq!(redact("-----BEGIN RSA PRIVATE KEY-----\nMIIEow\nIBAAK"), "[withheld: private key]");
    }

    #[test]
    fn one_time_codes_and_card_numbers_are_blanked() {
        assert_eq!(
            redact("Your verification code is 482913."),
            "Your verification code is [withheld: one-time code]."
        );
        assert_eq!(
            redact("482913 is your Acme login code"),
            "[withheld: one-time code] is your Acme login code"
        );
        assert_eq!(redact("OTP: 9921"), "OTP: [withheld: one-time code]");
        // As messages in German, French and Italian word them.
        for (text, kept) in [
            ("Ihr Bestätigungscode lautet 482913.", "Ihr Bestätigungscode lautet [withheld: one-time code]."),
            ("Sicherheitscode: 4829", "Sicherheitscode: [withheld: one-time code]"),
            (
                "Ihr Code: 482913. Gültig für 10 Minuten.",
                "Ihr Code: [withheld: one-time code]. Gültig für 10 Minuten.",
            ),
            ("482913 ist Ihr Saxo-Code", "[withheld: one-time code] ist Ihr Saxo-Code"),
            ("Ihre mTAN lautet 482913", "Ihre mTAN lautet [withheld: one-time code]"),
            (
                "Votre code de vérification est 482913",
                "Votre code de vérification est [withheld: one-time code]",
            ),
            ("Il tuo codice di verifica è 482913", "Il tuo codice di verifica è [withheld: one-time code]"),
        ] {
            assert_eq!(redact(text), kept);
        }
        // A number that is no code stays: an order, a year, a count.
        for plain in ["Ihre Bestellung 482913 ist unterwegs", "Bis 2026 gültig", "Code Review um 1430 Uhr"] {
            assert_eq!(redact(plain), plain);
        }
        assert_eq!(redact("Paid with 4111 1111 1111 1111 today"), "Paid with [withheld: card number] today");
        assert_eq!(redact("card 5500-0000-0000-0004"), "card [withheld: card number]");
        // Sixteen digits that are not a card number stay.
        assert_eq!(redact("order 4111 1111 1111 1112"), "order 4111 1111 1111 1112");
    }

    #[test]
    fn ordinary_output_is_left_alone() {
        for plain in [
            "18c2f1a   sam@example.com   Lunch on Thursday?      2026-12-19 09:14",
            "commit 9fceb02d0ae598e95dc970b74767f19372d61af8",
            "#3248  Legal/LLM: TypeSafe regional processing  closed 2026-12-19T15:48:00Z",
            "usage: 2 model calls, 7,982 in (1,946 cached), 1,279 out",
            "max_tokens: 16000",
            "token_expires: 2026-12-19T15:48:00Z",
            "tokens = 1946",
            "exit code 2, status code 404, zip code 8001",
            "The secretary will call at 10:30.",
            "https://github.com/Alex-vonAllmen/weknora-local/issues/2#issuecomment-7874888891",
            "phone +41 44 123 45 67",
        ] {
            let cleaned = redactor().redact(plain);
            assert_eq!(cleaned.text, plain);
            assert!(cleaned.found.is_empty(), "{plain}: {:?}", cleaned.found);
        }
    }

    #[test]
    fn the_user_is_told_what_was_kept_back_and_can_add_shapes_or_turn_it_off() {
        let text = format!("ghp_{0} and ghp_{0}x\npassword: hunter22", "a1B2".repeat(9));
        let cleaned = redactor().redact(&text);
        assert_eq!(cleaned.summary().as_deref(), Some("2 × GitHub token, 1 password or secret"));
        assert_eq!(redactor().redact("nothing here").summary(), None);
    }

    #[test]
    fn links_in_a_fetched_page_are_kept_whole_and_the_rest_is_blanked() {
        let token = format!("ghp_{}", "a1B2".repeat(9));
        let free = format!("https://www.ft.com/content/ae669e4b?accessToken={token}&sharetype=gift");
        let page =
            format!("Free to read: {free}\nA key someone pasted: {token}\n(see https://example.com/a.)");
        // As command output, the link loses what makes it work.
        assert!(!redactor().redact(&page).text.contains(&free));
        let kept = redactor().redact_keeping_links(&page);
        assert!(kept.text.contains(&free), "{}", kept.text);
        assert!(kept.text.contains("https://example.com/a.)"), "{}", kept.text);
        // The same token outside an address is blanked all the same.
        assert_eq!(kept.text.matches(&token).count(), 1, "{}", kept.text);
        assert_eq!(kept.found.values().sum::<usize>(), 1);
        // A password the agent filled in is never passed on, link or not.
        let mut filled = redactor();
        filled.also_blank(&crate::credentials::Secret::new("Tr0ub4dor&3xyz"));
        let shown = filled.redact_keeping_links("https://example.com/?p=Tr0ub4dor&3xyz");
        assert!(!shown.text.contains("Tr0ub4dor&3xyz"), "{}", shown.text);

        let own =
            PrivacyConfig { patterns: vec![r"CH\d{2}(?: ?\d{4}){4} ?\d".into()], ..PrivacyConfig::default() };
        let cleaned = Redactor::new(&own).unwrap().redact("IBAN CH93 0076 2011 6238 5295 7");
        assert_eq!(cleaned.text, "IBAN [withheld: your pattern]");
        assert_eq!(cleaned.summary().as_deref(), Some("1 match of your own pattern"));
        assert!(
            Redactor::new(&PrivacyConfig { patterns: vec!["(".into()], ..PrivacyConfig::default() }).is_err()
        );

        let off = PrivacyConfig { redact: false, ..PrivacyConfig::default() };
        assert_eq!(Redactor::new(&off).unwrap().redact("password: hunter22").text, "password: hunter22");
    }

    #[test]
    fn card_numbers_are_told_apart_by_their_check_digit() {
        assert!(luhn("4111111111111111"));
        assert!(luhn("4111 1111 1111 1111"));
        assert!(!luhn("4111111111111112"));
        assert!(!luhn("1234"));
    }
}
