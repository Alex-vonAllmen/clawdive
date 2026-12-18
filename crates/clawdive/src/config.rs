//! Configuration: defaults, presets, the config file and overrides.

use crate::llm::pricing::Pricing;
use anyhow::{bail, Context, Result};
use clawdive_core::geometry::CoordSpace;
use clawdive_core::policy::ConfirmMode;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Which wire protocol to speak to the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// Any server with an OpenAI-compatible `/chat/completions` endpoint:
    /// OpenAI, OpenRouter, Ollama, LM Studio, llama.cpp, vLLM and others.
    Openai,
    /// The Anthropic Messages API.
    Anthropic,
}

/// How the model is asked for its next action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum ToolMode {
    /// Native tool (function) calling.
    Native,
    /// A JSON object in plain text, for models without tool calling.
    Json,
}

/// The coordinate system the model answers in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Coordinates {
    /// Pixels of the screenshot the model was sent.
    #[value(name = "image_pixels")]
    ImagePixels,
    /// A 0-1000 grid on each axis.
    #[serde(rename = "normalized_1000")]
    #[value(name = "normalized_1000")]
    Normalized1000,
}

impl From<Coordinates> for CoordSpace {
    fn from(value: Coordinates) -> CoordSpace {
        match value {
            Coordinates::ImagePixels => CoordSpace::ImagePixels,
            Coordinates::Normalized1000 => CoordSpace::Normalized1000,
        }
    }
}

/// When to ask before acting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Confirm {
    /// Before every action.
    Always,
    /// Before consequential actions.
    Risky,
    /// Never.
    Never,
}

impl From<Confirm> for ConfirmMode {
    fn from(value: Confirm) -> ConfirmMode {
        match value {
            Confirm::Always => ConfirmMode::Always,
            Confirm::Risky => ConfirmMode::Risky,
            Confirm::Never => ConfirmMode::Never,
        }
    }
}

/// Where confirmation prompts and questions appear.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmUi {
    /// A system dialog on top of whatever app is in front (macOS only).
    Dialog,
    /// A prompt in the terminal that started clawdive.
    Terminal,
}

/// How text is entered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Typing {
    /// Through the clipboard: exact and fast, and not altered by
    /// autocorrect. Replaces the clipboard for a moment; plain text is put
    /// back afterwards, anything else that was on it is lost.
    Paste,
    /// Key by key, as a person types. Leaves the clipboard alone, but apps
    /// may autocorrect or autocapitalise the text.
    Keys,
}

/// Model settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ModelConfig {
    /// Wire protocol.
    pub provider: Provider,
    /// API root, without the `/chat/completions` or `/v1/messages` suffix.
    pub base_url: String,
    /// Model identifier as the server knows it.
    pub model: String,
    /// Name of the environment variable holding the API key. Empty for
    /// servers that need none.
    pub api_key_env: String,
    /// Native tool calling or JSON-in-text.
    pub tool_mode: ToolMode,
    /// Coordinate system to ask the model for.
    pub coordinates: Coordinates,
    /// Cap on the model's reply, in tokens. `None` leaves it to the server
    /// (the Anthropic API requires one, so a default is applied there).
    pub max_output_tokens: Option<u32>,
    /// Name of the request field for that cap: `max_tokens` or
    /// `max_completion_tokens`. OpenAI-compatible servers only.
    pub max_tokens_param: String,
    /// Sampling temperature. OpenAI-compatible servers only; omitted when
    /// unset.
    pub temperature: Option<f32>,
    /// Keep only this many most-recent screenshots in each request, replacing
    /// older ones with a text placeholder. `None` keeps them all.
    pub keep_images: Option<usize>,
    /// Seconds to wait for one model reply.
    pub timeout_secs: u64,
    /// Reasoning effort, where the server supports it: `none` (no
    /// reasoning, on models that allow it), `minimal`, `low`, `medium`,
    /// `high`, `xhigh` or `max`.
    pub effort: Option<String>,
    /// Anthropic only: let the API retry a safety-declined request on a
    /// fallback model.
    pub fallbacks: bool,
    /// Token prices, for the cost shown after a run. Not needed for Claude
    /// models on the Anthropic API (built-in list prices) or for servers
    /// that report cost themselves.
    pub pricing: Option<Pricing>,
    /// Extra top-level fields merged into every request body.
    pub extra_body: BTreeMap<String, toml::Value>,
    /// Extra HTTP headers sent with every request.
    pub extra_headers: BTreeMap<String, String>,
}

impl Default for ModelConfig {
    fn default() -> Self {
        ModelConfig {
            provider: Provider::Openai,
            base_url: String::new(),
            model: String::new(),
            api_key_env: String::new(),
            tool_mode: ToolMode::Native,
            coordinates: Coordinates::ImagePixels,
            max_output_tokens: None,
            max_tokens_param: "max_tokens".into(),
            temperature: None,
            keep_images: None,
            timeout_secs: 300,
            effort: None,
            fallbacks: true,
            pricing: None,
            extra_body: BTreeMap::new(),
            extra_headers: BTreeMap::new(),
        }
    }
}

/// Screenshot settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ScreenConfig {
    /// Longest side of the screenshot sent to the model, in pixels.
    pub max_edge: u32,
    /// Largest number of 28-pixel patches in that screenshot.
    pub max_patches: u32,
    /// JPEG quality, 1-100.
    pub jpeg_quality: u8,
    /// Milliseconds to let the screen settle after an action.
    pub settle_ms: u64,
}

impl Default for ScreenConfig {
    fn default() -> Self {
        // 1568 / 1568 is within every current Claude model's image limits, so
        // the API does not resize the screenshot again.
        ScreenConfig { max_edge: 1568, max_patches: 1568, jpeg_quality: 80, settle_ms: 700 }
    }
}

/// Agent loop settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AgentConfig {
    /// Most steps in one run.
    pub max_steps: u32,
    /// When to ask before acting.
    pub confirm: Confirm,
    /// Where to ask.
    pub confirm_ui: ConfirmUi,
    /// Stop when the user moves the pointer into the top-left corner.
    pub stop_corner: bool,
    /// How text is entered.
    pub typing: Typing,
}

impl Default for AgentConfig {
    fn default() -> Self {
        AgentConfig {
            max_steps: 40,
            confirm: Confirm::Risky,
            confirm_ui: if cfg!(target_os = "macos") { ConfirmUi::Dialog } else { ConfirmUi::Terminal },
            stop_corner: true,
            typing: Typing::Paste,
        }
    }
}

/// The whole configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    /// Model settings.
    pub model: ModelConfig,
    /// Screenshot settings.
    pub screen: ScreenConfig,
    /// Agent loop settings.
    pub agent: AgentConfig,
}

/// A named starting point for [`ModelConfig`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Preset {
    /// Anthropic API.
    Anthropic,
    /// OpenAI API.
    Openai,
    /// OpenRouter.
    Openrouter,
    /// Ollama on this machine.
    Ollama,
    /// LM Studio on this machine.
    Lmstudio,
    /// llama.cpp `llama-server` on this machine.
    Llamacpp,
}

impl Preset {
    /// The model settings this preset stands for. Presets for services with
    /// many models leave `model` empty for the user to fill in.
    pub fn model_config(self) -> ModelConfig {
        let base = ModelConfig::default();
        match self {
            Preset::Anthropic => ModelConfig {
                provider: Provider::Anthropic,
                base_url: "https://api.anthropic.com".into(),
                model: "claude-opus-5-5".into(),
                api_key_env: "ANTHROPIC_API_KEY".into(),
                max_output_tokens: Some(16_000),
                ..base
            },
            Preset::Openai => ModelConfig {
                base_url: "https://api.openai.com/v1".into(),
                api_key_env: "OPENAI_API_KEY".into(),
                max_tokens_param: "max_completion_tokens".into(),
                ..base
            },
            Preset::Openrouter => ModelConfig {
                base_url: "https://openrouter.ai/api/v1".into(),
                api_key_env: "OPENROUTER_API_KEY".into(),
                ..base
            },
            Preset::Ollama => ModelConfig {
                base_url: "http://localhost:11434/v1".into(),
                keep_images: Some(2),
                pricing: Some(Pricing::FREE),
                ..base
            },
            Preset::Lmstudio => ModelConfig {
                base_url: "http://localhost:1234/v1".into(),
                keep_images: Some(2),
                pricing: Some(Pricing::FREE),
                ..base
            },
            Preset::Llamacpp => ModelConfig {
                base_url: "http://localhost:8080/v1".into(),
                keep_images: Some(2),
                pricing: Some(Pricing::FREE),
                ..base
            },
        }
    }
}

/// Where the config file lives unless `--config` says otherwise.
pub fn default_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir).join("clawdive").join("config.toml"));
    }
    let home = std::env::var_os("HOME").filter(|v| !v.is_empty())?;
    Some(PathBuf::from(home).join(".config").join("clawdive").join("config.toml"))
}

impl Config {
    /// Reads a config file. Unknown keys are an error, so typos surface.
    pub fn load(path: &Path) -> Result<Config> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading config file {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing config file {}", path.display()))
    }

    /// Checks that the configuration can be used for a run.
    pub fn validate(&self) -> Result<()> {
        let m = &self.model;
        if m.base_url.trim().is_empty() {
            bail!(
                "no model server configured. Run `clawdive init --preset <name>` to write a config \
                 file, or pass --preset / --base-url"
            );
        }
        if !(m.base_url.starts_with("http://") || m.base_url.starts_with("https://")) {
            bail!("model.base_url must start with http:// or https:// (got {:?})", m.base_url);
        }
        if m.model.trim().is_empty() {
            bail!("no model selected. Set model.model in the config file or pass --model");
        }
        if !matches!(m.max_tokens_param.as_str(), "max_tokens" | "max_completion_tokens") {
            bail!("model.max_tokens_param must be \"max_tokens\" or \"max_completion_tokens\"");
        }
        if let Some(effort) = &m.effort {
            if !matches!(effort.as_str(), "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max") {
                bail!("model.effort must be one of none, minimal, low, medium, high, xhigh, max");
            }
        }
        if m.pricing.is_some_and(|pricing| !pricing.is_valid()) {
            bail!("model.pricing values must be non-negative numbers (US dollars per million tokens)");
        }
        if m.keep_images == Some(0) {
            bail!("model.keep_images must be at least 1; the model needs the current screenshot");
        }
        if self.screen.max_edge < 280 || self.screen.max_patches < 100 {
            bail!("screen.max_edge / screen.max_patches are too small for a usable screenshot");
        }
        if !(1..=100).contains(&self.screen.jpeg_quality) {
            bail!("screen.jpeg_quality must be between 1 and 100");
        }
        if self.agent.max_steps == 0 {
            bail!("agent.max_steps must be at least 1");
        }
        Ok(())
    }

    /// The config file `clawdive init` writes for a preset.
    pub fn template(preset: Preset) -> String {
        let config = Config { model: preset.model_config(), ..Config::default() };
        let m = &config.model;
        let provider = match m.provider {
            Provider::Openai => "openai",
            Provider::Anthropic => "anthropic",
        };
        let model_line = if m.model.is_empty() {
            "model = \"\"            # required: the model's id on this server".to_string()
        } else {
            format!("model = {:?}", m.model)
        };
        let max_tokens = match m.max_output_tokens {
            Some(n) => format!("max_output_tokens = {n}"),
            None => "# max_output_tokens = 4096".to_string(),
        };
        let pricing = match m.pricing {
            Some(pricing) => {
                format!("[model.pricing]\ninput = {:?}\noutput = {:?}", pricing.input, pricing.output)
            }
            None => {
                "# [model.pricing]\n# input = 3.0\n# output = 15.0\n# cache_read = 0.3\n# cache_write = 3.75"
                    .to_string()
            }
        };
        let keep_images = match m.keep_images {
            Some(n) => format!("keep_images = {n}"),
            None => "# keep_images = 3".to_string(),
        };
        format!(
            r#"# clawdive configuration. Every key is optional except the ones marked required.

[model]
# "openai" speaks the OpenAI-compatible chat completions protocol (OpenAI,
# OpenRouter, Ollama, LM Studio, llama.cpp, vLLM, ...). "anthropic" speaks the
# Anthropic Messages API.
provider = "{provider}"
base_url = {base_url:?}
{model_line}
# Environment variable that holds the API key. Leave empty for local servers.
api_key_env = {api_key_env:?}

# "native" uses tool calling. Use "json" for models without it: the model then
# replies with a JSON object in plain text.
tool_mode = "native"

# "image_pixels": the model answers in pixels of the screenshot it was sent.
# "normalized_1000": the model answers on a 0-1000 grid (Gemini-style models).
coordinates = "image_pixels"

{max_tokens}
max_tokens_param = {max_tokens_param:?}
# temperature = 0.0
# effort = "medium"

# Send only the N most recent screenshots. Small local models need this; leave
# it unset for Anthropic models, where editing history discards the model's
# earlier reasoning.
{keep_images}

timeout_secs = {timeout_secs}

# Anthropic only: retry a safety-declined request on a fallback model.
fallbacks = true

# [model.extra_body]       # merged into every request
# [model.extra_headers]    # sent with every request

# Token prices in US dollars per million tokens, for the cost shown after each
# run. Claude models on the Anthropic API have built-in list prices, and
# servers that report cost themselves (OpenRouter) need nothing here.
{pricing}

[screen]
max_edge = {max_edge}
max_patches = {max_patches}
jpeg_quality = {jpeg_quality}
settle_ms = {settle_ms}

[agent]
max_steps = {max_steps}
# "always": ask before every action. "risky": ask before actions that send,
# delete, pay or run commands. "never": do not ask.
confirm = "risky"
# "dialog" (macOS system dialog) or "terminal".
confirm_ui = {confirm_ui:?}
# Move the pointer into the top-left corner of the screen to stop a run.
stop_corner = true
# "paste" enters text through the clipboard: exact, fast and untouched by
# autocorrect, but it replaces the clipboard for a moment (plain text is put
# back; a copied image or file is lost). "keys" types key by key instead.
typing = "paste"
"#,
            base_url = m.base_url,
            api_key_env = m.api_key_env,
            max_tokens_param = m.max_tokens_param,
            timeout_secs = m.timeout_secs,
            max_edge = config.screen.max_edge,
            max_patches = config.screen.max_patches,
            jpeg_quality = config.screen.jpeg_quality,
            settle_ms = config.screen.settle_ms,
            max_steps = config.agent.max_steps,
            confirm_ui = match config.agent.confirm_ui {
                ConfirmUi::Dialog => "dialog",
                ConfirmUi::Terminal => "terminal",
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRESETS: [Preset; 6] = [
        Preset::Anthropic,
        Preset::Openai,
        Preset::Openrouter,
        Preset::Ollama,
        Preset::Lmstudio,
        Preset::Llamacpp,
    ];

    #[test]
    fn templates_parse_back_to_the_preset() {
        for preset in PRESETS {
            let text = Config::template(preset);
            let parsed: Config = toml::from_str(&text).unwrap_or_else(|e| panic!("{preset:?}: {e}"));
            let expected = preset.model_config();
            assert_eq!(parsed.model.provider, expected.provider);
            assert_eq!(parsed.model.base_url, expected.base_url);
            assert_eq!(parsed.model.model, expected.model);
            assert_eq!(parsed.model.api_key_env, expected.api_key_env);
            assert_eq!(parsed.model.max_output_tokens, expected.max_output_tokens);
            assert_eq!(parsed.model.max_tokens_param, expected.max_tokens_param);
            assert_eq!(parsed.model.keep_images, expected.keep_images);
            assert_eq!(parsed.model.pricing, expected.pricing);
            assert_eq!(parsed.agent.typing, Typing::Paste);
        }
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(toml::from_str::<Config>("[model]\nmodle = \"x\"\n").is_err());
        assert!(toml::from_str::<Config>("[agnet]\nmax_steps = 3\n").is_err());
    }

    #[test]
    fn validation() {
        let mut config = Config::default();
        assert!(config.validate().is_err(), "no base_url");
        config.model = Preset::Anthropic.model_config();
        config.validate().unwrap();
        config.model.model.clear();
        assert!(config.validate().is_err(), "no model");
        config.model = Preset::Ollama.model_config();
        assert!(config.validate().is_err(), "ollama preset needs a model");
        config.model.model = "some-vision-model".into();
        config.validate().unwrap();
        config.model.keep_images = Some(0);
        assert!(config.validate().is_err());
        config.model.keep_images = None;
        config.model.base_url = "localhost:11434".into();
        assert!(config.validate().is_err(), "missing scheme");
    }

    #[test]
    fn pricing_and_typing_parse() {
        let parsed: Config = toml::from_str(
            "[model.pricing]\ninput = 3.0\noutput = 15.0\ncache_read = 0.3\n\n[agent]\ntyping = \"keys\"\n",
        )
        .unwrap();
        let pricing = parsed.model.pricing.unwrap();
        assert_eq!(
            (pricing.input, pricing.output, pricing.cache_read, pricing.cache_write),
            (3.0, 15.0, Some(0.3), None)
        );
        assert_eq!(parsed.agent.typing, Typing::Keys);
        assert_eq!(Config::default().agent.typing, Typing::Paste);
        assert_eq!(Preset::Ollama.model_config().pricing, Some(Pricing::FREE));
        assert_eq!(Preset::Anthropic.model_config().pricing, None);

        assert!(toml::from_str::<Config>("[model.pricing]\ninput = 1.0\n").is_err(), "output is required");
        let mut config = Config { model: Preset::Anthropic.model_config(), ..Config::default() };
        config.model.pricing = Some(Pricing { input: -1.0, ..Pricing::FREE });
        assert!(config.validate().is_err());
    }

    #[test]
    fn coordinates_serde_names() {
        let parsed: Config = toml::from_str("[model]\ncoordinates = \"normalized_1000\"\n").unwrap();
        assert_eq!(parsed.model.coordinates, Coordinates::Normalized1000);
    }
}
