//! Token usage and what it costs.
//!
//! Every model call reports how many tokens it read and wrote. This module
//! turns those counts into dollars, from one of three sources, in order:
//!
//! 1. the cost the server itself reports (OpenRouter does this),
//! 2. prices the user set under `[model.pricing]`,
//! 3. built-in list prices for Claude models on the Anthropic API.
//!
//! Built-in prices are a snapshot ([`LIST_PRICES_AS_OF`]) and go stale. The
//! bill from the provider is the authority; this is an estimate for
//! comparing tasks and models.

use serde::{Deserialize, Serialize};

/// The date the built-in list prices were taken.
pub const LIST_PRICES_AS_OF: &str = "2026-11-03";

/// Cache writes on the Anthropic API cost this multiple of the input price
/// (5-minute cache lifetime, the one clawdive uses).
const ANTHROPIC_CACHE_WRITE_FACTOR: f64 = 1.25;

/// Token prices in US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pricing {
    /// Input tokens that were not served from a cache.
    pub input: f64,
    /// Output tokens, including any reasoning tokens.
    pub output: f64,
    /// Input tokens read from the prompt cache. Defaults to `input`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
    /// Input tokens written to the prompt cache. Defaults to `input`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<f64>,
}

impl Pricing {
    /// Prices for a server that charges nothing, such as a local model.
    pub const FREE: Pricing = Pricing { input: 0.0, output: 0.0, cache_read: None, cache_write: None };

    /// Whether every price is a finite, non-negative number.
    pub fn is_valid(&self) -> bool {
        [Some(self.input), Some(self.output), self.cache_read, self.cache_write]
            .into_iter()
            .flatten()
            .all(|price| price.is_finite() && price >= 0.0)
    }

    /// The cost of one call, in dollars.
    pub fn cost(&self, tokens: &Tokens) -> f64 {
        let per_token = |price: f64, count: u64| price * count as f64 / 1_000_000.0;
        per_token(self.input, tokens.input)
            + per_token(self.cache_read.unwrap_or(self.input), tokens.cache_read)
            + per_token(self.cache_write.unwrap_or(self.input), tokens.cache_write)
            + per_token(self.output, tokens.output)
    }
}

/// Builds Anthropic prices from input, output and cache-read prices.
const fn anthropic(input: f64, output: f64, cache_read: f64) -> Pricing {
    Pricing {
        input,
        output,
        cache_read: Some(cache_read),
        cache_write: Some(input * ANTHROPIC_CACHE_WRITE_FACTOR),
    }
}

/// Prompts above this size are billed at a higher rate on Claude Haiku 5.5.
const HAIKU_5_5_LONG_PROMPT: u64 = 100_000;

/// List prices for Claude models on the Anthropic API, as of
/// [`LIST_PRICES_AS_OF`]. `prompt_tokens` is the whole prompt of the call,
/// cached or not; one model prices long prompts differently.
///
/// Cache reads cost a tenth of the input price except where a model's own
/// rate is published. Returns `None` for a model that is not in the table.
pub fn anthropic_list_price(model: &str, prompt_tokens: u64) -> Option<Pricing> {
    Some(match model {
        "claude-fable-5-2" | "claude-mythos-5-2" => anthropic(8.0, 40.0, 0.20),
        "claude-fable-5-1" | "claude-mythos-5-1" => anthropic(10.0, 50.0, 0.25),
        "claude-fable-5" => anthropic(10.0, 50.0, 1.00),
        "claude-opus-5-5" => anthropic(4.0, 20.0, 0.20),
        "claude-opus-5" | "claude-opus-4-8" | "claude-opus-4-7" | "claude-opus-4-6" => {
            anthropic(5.0, 25.0, 0.50)
        }
        "claude-sonnet-5-5" => anthropic(2.0, 10.0, 0.10),
        "claude-sonnet-5" => anthropic(2.0, 10.0, 0.20),
        "claude-sonnet-4-6" => anthropic(3.0, 15.0, 0.30),
        // The published rule is "$0.10 / $0.50 up to 100K prompt tokens,
        // $0.50 / $2.50 beyond". The higher rate is applied here to the whole
        // call once its prompt passes the threshold.
        "claude-haiku-5-5" if prompt_tokens > HAIKU_5_5_LONG_PROMPT => anthropic(0.50, 2.50, 0.05),
        "claude-haiku-5-5" => anthropic(0.10, 0.50, 0.01),
        "claude-haiku-4-5" => anthropic(1.0, 5.0, 0.10),
        _ => return None,
    })
}

/// Token counts for one call or a whole run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tokens {
    /// Input tokens billed at the full input price.
    pub input: u64,
    /// Input tokens read from the prompt cache.
    pub cache_read: u64,
    /// Input tokens written to the prompt cache.
    pub cache_write: u64,
    /// Output tokens.
    pub output: u64,
}

impl Tokens {
    /// All input tokens: the size of the prompt.
    pub fn prompt(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }

    fn add(&mut self, other: &Tokens) {
        self.input += other.input;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.output += other.output;
    }
}

/// What a call cost, and how that is known.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cost {
    /// The server reported the cost.
    Reported(f64),
    /// Estimated from the user's `[model.pricing]`.
    Configured(f64),
    /// Estimated from the built-in list prices.
    ListPrice(f64),
    /// No price is known for this model.
    Unknown,
}

impl Cost {
    /// The amount in dollars, if known.
    pub fn dollars(&self) -> Option<f64> {
        match self {
            Cost::Reported(amount) | Cost::Configured(amount) | Cost::ListPrice(amount) => Some(*amount),
            Cost::Unknown => None,
        }
    }
}

/// Usage of one model call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CallUsage {
    /// Tokens read and written.
    pub tokens: Tokens,
    /// What they cost.
    pub cost: Cost,
}

/// Usage summed over a run.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Totals {
    /// Model calls made.
    pub calls: u32,
    /// Tokens across all calls that reported them.
    pub tokens: Tokens,
    /// Dollars across all calls with a known cost.
    pub dollars: f64,
    /// Calls whose cost the server reported.
    pub reported: u32,
    /// Calls priced from `[model.pricing]`.
    pub configured: u32,
    /// Calls priced from the built-in list.
    pub list_priced: u32,
    /// Calls that reported tokens but have no known price.
    pub unpriced: u32,
    /// Calls for which the server reported no token counts.
    pub unmetered: u32,
}

impl Totals {
    /// Adds one call. `None` means the server reported no usage for it.
    pub fn record(&mut self, usage: Option<&CallUsage>) {
        self.calls += 1;
        let Some(usage) = usage else {
            self.unmetered += 1;
            return;
        };
        self.tokens.add(&usage.tokens);
        match usage.cost {
            Cost::Reported(_) => self.reported += 1,
            Cost::Configured(_) => self.configured += 1,
            Cost::ListPrice(_) => self.list_priced += 1,
            Cost::Unknown => self.unpriced += 1,
        }
        self.dollars += usage.cost.dollars().unwrap_or(0.0);
    }

    /// The lines shown at the end of a run.
    pub fn summary(&self) -> Vec<String> {
        if self.calls == 0 {
            return Vec::new();
        }
        let calls =
            if self.calls == 1 { "1 model call".to_string() } else { format!("{} model calls", self.calls) };
        if self.unmetered == self.calls {
            return vec![format!("usage: {calls}; the server reported no token counts")];
        }
        let mut lines =
            vec![format!("usage: {calls}, {}, {} out", prompt_text(&self.tokens), count(self.tokens.output))];

        let priced = self.reported + self.configured + self.list_priced;
        let mut cost = if priced == 0 {
            "cost: unknown; set prices under [model.pricing] in the config to estimate it".to_string()
        } else {
            let source = match (self.reported > 0, self.configured > 0, self.list_priced > 0) {
                (true, false, false) => "as reported by the server".to_string(),
                (false, true, false) => "estimated from [model.pricing]".to_string(),
                (false, false, true) => {
                    format!("estimated at Anthropic list prices as of {LIST_PRICES_AS_OF}")
                }
                _ => "from mixed sources".to_string(),
            };
            let qualifier = if self.unpriced + self.unmetered > 0 { "at least " } else { "" };
            format!("cost: {qualifier}{}, {source}", dollars(self.dollars))
        };
        if priced > 0 && self.unpriced > 0 {
            cost.push_str(&format!("; {} call(s) had no known price", self.unpriced));
        }
        if self.unmetered > 0 {
            cost.push_str(&format!("; {} call(s) reported no token counts", self.unmetered));
        }
        lines.push(cost);
        lines
    }
}

/// The line shown for one call, such as
/// `5,210 in (4,100 cached) · 85 out · $0.0031`.
pub fn call_summary(usage: &CallUsage) -> String {
    let cost = match usage.cost.dollars() {
        Some(amount) => dollars(amount),
        None => "no price known".to_string(),
    };
    format!("{} · {} out · {cost}", prompt_text(&usage.tokens), count(usage.tokens.output))
}

fn prompt_text(tokens: &Tokens) -> String {
    let mut detail = Vec::new();
    if tokens.cache_read > 0 {
        detail.push(format!("{} cached", count(tokens.cache_read)));
    }
    if tokens.cache_write > 0 {
        detail.push(format!("{} written to cache", count(tokens.cache_write)));
    }
    if detail.is_empty() {
        format!("{} in", count(tokens.prompt()))
    } else {
        format!("{} in ({})", count(tokens.prompt()), detail.join(", "))
    }
}

/// Formats a count with thousands separators: `12,345`.
fn count(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Formats dollars: four decimals below a dollar, two from a dollar up.
fn dollars(amount: f64) -> String {
    if amount == 0.0 {
        "$0".to_string()
    } else if amount < 1.0 {
        format!("${amount:.4}")
    } else {
        format!("${amount:.2}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn opus_5_5_call_cost() {
        let pricing = anthropic_list_price("claude-opus-5-5", 0).unwrap();
        assert_eq!(
            pricing,
            Pricing { input: 4.0, output: 20.0, cache_read: Some(0.20), cache_write: Some(5.0) }
        );
        // 1,000 fresh + 10,000 cached + 2,000 written in, 500 out.
        let tokens = Tokens { input: 1_000, cache_read: 10_000, cache_write: 2_000, output: 500 };
        let expected = 0.004 + 0.002 + 0.010 + 0.010;
        assert!(close(pricing.cost(&tokens), expected), "{}", pricing.cost(&tokens));
        assert_eq!(tokens.prompt(), 13_000);
    }

    #[test]
    fn haiku_5_5_prices_long_prompts_higher() {
        let short = anthropic_list_price("claude-haiku-5-5", 100_000).unwrap();
        let long = anthropic_list_price("claude-haiku-5-5", 100_001).unwrap();
        assert_eq!((short.input, short.output), (0.10, 0.50));
        assert_eq!((long.input, long.output), (0.50, 2.50));
    }

    #[test]
    fn every_listed_model_has_consistent_prices() {
        let models = [
            "claude-fable-5-2",
            "claude-mythos-5-2",
            "claude-fable-5-1",
            "claude-mythos-5-1",
            "claude-fable-5",
            "claude-opus-5-5",
            "claude-opus-5",
            "claude-opus-4-8",
            "claude-opus-4-7",
            "claude-opus-4-6",
            "claude-sonnet-5-5",
            "claude-sonnet-5",
            "claude-sonnet-4-6",
            "claude-haiku-5-5",
            "claude-haiku-4-5",
        ];
        for model in models {
            let pricing = anthropic_list_price(model, 0).unwrap_or_else(|| panic!("{model} missing"));
            assert!(pricing.is_valid(), "{model}");
            assert!(pricing.output > pricing.input, "{model}");
            assert!(pricing.cache_read.unwrap() < pricing.input, "{model}");
            assert!(close(pricing.cache_write.unwrap(), pricing.input * 1.25), "{model}");
        }
        assert_eq!(anthropic_list_price("gpt-something", 0), None);
        assert_eq!(anthropic_list_price("claude-opus-5-5-20260101", 0), None);
    }

    #[test]
    fn missing_cache_prices_fall_back_to_the_input_price() {
        let pricing = Pricing { input: 2.0, output: 8.0, cache_read: None, cache_write: None };
        let tokens = Tokens { input: 0, cache_read: 1_000_000, cache_write: 1_000_000, output: 0 };
        assert!(close(pricing.cost(&tokens), 4.0));
        assert!(close(Pricing::FREE.cost(&tokens), 0.0));
    }

    #[test]
    fn validity() {
        assert!(Pricing::FREE.is_valid());
        assert!(!Pricing { input: -1.0, ..Pricing::FREE }.is_valid());
        assert!(!Pricing { output: f64::NAN, ..Pricing::FREE }.is_valid());
        assert!(!Pricing { cache_read: Some(f64::INFINITY), ..Pricing::FREE }.is_valid());
    }

    #[test]
    fn formatting() {
        assert_eq!(count(0), "0");
        assert_eq!(count(999), "999");
        assert_eq!(count(1_000), "1,000");
        assert_eq!(count(12_345_678), "12,345,678");
        assert_eq!(dollars(0.0), "$0");
        assert_eq!(dollars(0.00314), "$0.0031");
        assert_eq!(dollars(1.239), "$1.24");

        let usage = CallUsage {
            tokens: Tokens { input: 1_110, cache_read: 4_100, cache_write: 0, output: 85 },
            cost: Cost::ListPrice(0.0031),
        };
        assert_eq!(call_summary(&usage), "5,210 in (4,100 cached) · 85 out · $0.0031");
        let unknown =
            CallUsage { tokens: Tokens { input: 10, output: 2, ..Tokens::default() }, cost: Cost::Unknown };
        assert_eq!(call_summary(&unknown), "10 in · 2 out · no price known");
    }

    #[test]
    fn totals_sum_and_explain_their_source() {
        let call = |cost| CallUsage {
            tokens: Tokens { input: 100, cache_read: 900, cache_write: 0, output: 10 },
            cost,
        };
        let mut totals = Totals::default();
        assert!(totals.summary().is_empty());

        totals.record(Some(&call(Cost::ListPrice(0.01))));
        totals.record(Some(&call(Cost::ListPrice(0.02))));
        assert_eq!(totals.calls, 2);
        assert_eq!(totals.tokens, Tokens { input: 200, cache_read: 1_800, cache_write: 0, output: 20 });
        let lines = totals.summary();
        assert_eq!(lines[0], "usage: 2 model calls, 2,000 in (1,800 cached), 20 out");
        assert_eq!(
            lines[1],
            format!("cost: $0.0300, estimated at Anthropic list prices as of {LIST_PRICES_AS_OF}")
        );

        totals.record(Some(&call(Cost::Unknown)));
        totals.record(None);
        let lines = totals.summary();
        assert!(lines[1].starts_with("cost: at least $0.0300"), "{}", lines[1]);
        assert!(lines[1].contains("1 call(s) had no known price"));
        assert!(lines[1].contains("1 call(s) reported no token counts"));
    }

    #[test]
    fn totals_for_other_sources() {
        let call = |cost| CallUsage { tokens: Tokens { input: 5, output: 5, ..Tokens::default() }, cost };

        let mut reported = Totals::default();
        reported.record(Some(&call(Cost::Reported(1.5))));
        assert_eq!(reported.summary()[1], "cost: $1.50, as reported by the server");

        let mut configured = Totals::default();
        configured.record(Some(&call(Cost::Configured(0.0))));
        assert_eq!(configured.summary()[1], "cost: $0, estimated from [model.pricing]");

        let mut unknown = Totals::default();
        unknown.record(Some(&call(Cost::Unknown)));
        assert!(unknown.summary()[1].starts_with("cost: unknown"));

        let mut unmetered = Totals::default();
        unmetered.record(None);
        assert_eq!(unmetered.summary(), vec!["usage: 1 model call; the server reported no token counts"]);
    }
}
