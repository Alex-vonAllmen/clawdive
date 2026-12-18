//! Pulling a JSON object out of free-form model text.
//!
//! Models without native tool calling are asked to reply with one JSON
//! object. In practice they wrap it in prose or a code fence. This module
//! finds the object without trusting the surrounding text.

use serde_json::Value;

/// Most `{` positions tried before giving up, which bounds the work on
/// adversarial input such as a long run of opening braces.
const MAX_CANDIDATES: usize = 64;

/// Returns the first JSON object in `text` that has an `"action"` or
/// `"actions"` field, or failing that the first JSON object of any kind.
pub fn json_object(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if let Ok(value @ Value::Object(_)) = serde_json::from_str::<Value>(trimmed) {
        return Some(value);
    }

    let mut fallback: Option<Value> = None;
    let mut tried = 0;
    let mut search_from = 0;
    while let Some(offset) = trimmed[search_from..].find('{') {
        let start = search_from + offset;
        tried += 1;
        if tried > MAX_CANDIDATES {
            break;
        }
        match balanced_end(&trimmed[start..]) {
            Some(length) => {
                let candidate = &trimmed[start..start + length];
                if let Ok(value @ Value::Object(_)) = serde_json::from_str::<Value>(candidate) {
                    if value.get("action").is_some() || value.get("actions").is_some() {
                        return Some(value);
                    }
                    if fallback.is_none() {
                        fallback = Some(value);
                    }
                    // Skip past this object; anything inside it was nested.
                    search_from = start + length;
                    continue;
                }
                search_from = start + 1;
            }
            None => search_from = start + 1,
        }
    }
    fallback
}

/// Given text starting with `{`, returns the byte length of the balanced
/// object, honouring strings and escapes. `None` if it never closes.
fn balanced_end(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (index, byte) in text.bytes().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    // `}` is ASCII, so index + 1 is a character boundary.
                    return Some(index + 1);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    #[test]
    fn bare_object() {
        assert_eq!(json_object(r#"{"action":"done"}"#), Some(json!({"action": "done"})));
    }

    #[test]
    fn fenced_object_with_prose() {
        let text = "I'll click the button.\n```json\n{\"action\": \"click\", \"x\": 3, \"y\": 4}\n```\nDone.";
        assert_eq!(json_object(text), Some(json!({"action": "click", "x": 3, "y": 4})));
    }

    #[test]
    fn braces_inside_strings() {
        let text = r#"Sure: {"action":"type","text":"fn main() { println!(\"}\"); }"} ok"#;
        assert_eq!(
            json_object(text),
            Some(json!({"action": "type", "text": "fn main() { println!(\"}\"); }"}))
        );
    }

    #[test]
    fn prefers_the_object_with_an_action() {
        let text = r#"{"thought": "hmm"} then {"action": "wait"}"#;
        assert_eq!(json_object(text), Some(json!({"action": "wait"})));
        let text = r#"{"thought": "hmm"} and nothing else"#;
        assert_eq!(json_object(text), Some(json!({"thought": "hmm"})));
    }

    #[test]
    fn finds_a_batch_in_prose() {
        let text = r#"Plan: {"thought": "x"} then {"actions": [{"action": "wait"}, {"action": "done"}]} ok"#;
        assert_eq!(json_object(text), Some(json!({"actions": [{"action": "wait"}, {"action": "done"}]})));
    }

    #[test]
    fn nested_objects_are_kept_whole() {
        let text = r#"x {"action":"done","meta":{"a":1}} y"#;
        assert_eq!(json_object(text), Some(json!({"action": "done", "meta": {"a": 1}})));
    }

    #[test]
    fn no_object() {
        assert_eq!(json_object("just words"), None);
        assert_eq!(json_object("{ unclosed"), None);
        assert_eq!(json_object("[1, 2, 3]"), None);
        assert_eq!(json_object(""), None);
    }

    #[test]
    fn many_open_braces_terminate() {
        let text = "{".repeat(100_000);
        assert_eq!(json_object(&text), None);
    }

    #[test]
    fn multibyte_text_around_the_object() {
        let text = "Voilà → {\"action\":\"type\",\"text\":\"héllo ✓\"} ✓";
        assert_eq!(json_object(text), Some(json!({"action": "type", "text": "héllo ✓"})));
    }

    proptest! {
        #[test]
        fn never_panics(text in "\\PC{0,200}") {
            let _ = json_object(&text);
        }

        #[test]
        fn never_panics_on_brace_soup(text in "[{}\"\\\\a:1, \\n]{0,200}") {
            let _ = json_object(&text);
        }

        #[test]
        fn finds_an_embedded_action(prefix in "[a-zA-Z .,\\n]{0,40}", suffix in "[a-zA-Z .,\\n]{0,40}", x in 0i64..5000) {
            let object = json!({"action": "click", "x": x, "y": 1});
            let text = format!("{prefix}{object}{suffix}");
            prop_assert_eq!(json_object(&text), Some(object));
        }
    }
}
