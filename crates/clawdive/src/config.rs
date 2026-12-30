//! Configuration: defaults, presets, the config file and overrides.

use crate::llm::pricing::Pricing;
use anyhow::{anyhow, bail, Context, Result};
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

/// What the agent does when the user uses the mouse or keyboard themselves
/// while a task runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserInput {
    /// Wait until the user has stopped, then look at the screen again and
    /// go on.
    Pause,
    /// End the task.
    Stop,
    /// Carry on regardless, as before this setting existed.
    Ignore,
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

/// How long to wait after an action before looking at the screen again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Settle {
    /// Until the screen has stopped changing.
    Detect,
    /// Always `settle_ms`.
    Fixed,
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
    /// How to wait after an action.
    pub settle: Settle,
    /// The wait after an action when `settle` is `fixed`, in milliseconds.
    pub settle_ms: u64,
    /// With `detect`: the longest wait for the screen to stop changing.
    pub settle_max_ms: u64,
    /// With `detect`: the wait before the first look, which gives a change
    /// time to begin.
    pub settle_min_ms: u64,
    /// With `detect`: the least time between two looks.
    pub settle_poll_ms: u64,
}

impl Default for ScreenConfig {
    fn default() -> Self {
        // 1568 / 1568 is within every current Claude model's image limits, so
        // the API does not resize the screenshot again.
        ScreenConfig {
            max_edge: 1568,
            max_patches: 1568,
            jpeg_quality: 80,
            settle: Settle::Detect,
            settle_ms: 700,
            settle_max_ms: 2500,
            settle_min_ms: 120,
            settle_poll_ms: 150,
        }
    }
}

/// Agent loop settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AgentConfig {
    /// Most steps in one run.
    pub max_steps: u32,
    /// Most money one run may cost, in US dollars. 0 sets no limit. Only
    /// calls whose price is known count towards it.
    pub max_cost: f64,
    /// When to ask before acting.
    pub confirm: Confirm,
    /// Where to ask.
    pub confirm_ui: ConfirmUi,
    /// Stop when the user moves the pointer into the top-left corner.
    pub stop_corner: bool,
    /// How text is entered.
    pub typing: Typing,
    /// Before a click, read the label of the button or link under the
    /// pointer and ask if it says that it sends, pays, deletes or
    /// publishes. Before Return or Space, the same for what the key would
    /// press.
    pub label_check: bool,
    /// The user's own words that make a button or link one to ask about, on
    /// top of the built-in list.
    pub label_words: Vec<String>,
    /// What to do when the user uses the mouse or keyboard themselves
    /// while a task runs.
    pub user_input: UserInput,
    /// With `user_input = "pause"`: how many seconds after the user's last
    /// input the task goes on.
    pub resume_after_secs: u64,
    /// End a task after this many steps in a row whose actions changed
    /// nothing on the screen. 0 turns the check off.
    pub stall_steps: u32,
    /// Look again before a click or a drag, and do not make it if the spot
    /// it is aimed at has changed since the screenshot it was decided on.
    pub stale_check: bool,
    /// Work from the front window's outline, as text, before any
    /// screenshot is sent, where the desktop can read one.
    pub outline: bool,
    /// Have a task the model calls done checked by one more model call
    /// that sees only the task, the steps and the last screen.
    pub completion_check: CompletionCheck,
    /// How many of the user's own earlier tasks a new one is told about,
    /// so that it can follow up on them. 0 for none.
    pub earlier_tasks: u32,
}

/// Which tasks get a second look when the model calls them done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum CompletionCheck {
    /// None.
    Off,
    /// Tasks nobody watches: those another agent starts, and those the
    /// host says start by themselves.
    Unwatched,
    /// Every task.
    Always,
}

impl Default for AgentConfig {
    fn default() -> Self {
        AgentConfig {
            max_steps: 40,
            max_cost: 0.0,
            confirm: Confirm::Risky,
            confirm_ui: if cfg!(target_os = "macos") { ConfirmUi::Dialog } else { ConfirmUi::Terminal },
            stop_corner: true,
            typing: Typing::Paste,
            label_check: true,
            label_words: Vec::new(),
            user_input: UserInput::Pause,
            resume_after_secs: 3,
            stall_steps: 4,
            stale_check: true,
            outline: true,
            completion_check: CompletionCheck::Unwatched,
            earlier_tasks: 3,
        }
    }
}

/// Where approval prompts are delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum AskWhere {
    /// On this Mac's screen only.
    Screen,
    /// On the user's phone only, for a Mac without a screen or a user who
    /// is away from it.
    Remote,
    /// Both at once; the first answer counts.
    Both,
}

/// How much an approval notification says about the action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    /// The action in full, including text to be typed.
    Full,
    /// Only the kind of action and why approval is needed.
    Minimal,
}

/// Settings for the ntfy notification service.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct NtfyConfig {
    /// The ntfy server. The public one, or your own.
    pub server: String,
    /// The topic your phone subscribes to. On a server without accounts the
    /// topic name is the only secret, so it must be long and random.
    pub topic: String,
    /// The topic answers come back on. Defaults to the topic plus `-reply`.
    pub reply_topic: String,
    /// Environment variable holding an ntfy access token, for servers and
    /// topics that need one. Empty for none.
    pub token_env: String,
    /// How much the notification says about the action.
    pub detail: Detail,
    /// Also send a notification when a task ends.
    pub notify_finished: bool,
    /// A name for the phone that subscribes to the topic, such as "Sam's
    /// iPhone". It is written into the approval log with every answer
    /// that comes from there. ntfy itself says nothing about which device
    /// answered, so this is the user's own word, not a finding.
    pub device: String,
}

impl Default for NtfyConfig {
    fn default() -> Self {
        NtfyConfig {
            server: "https://ntfy.sh".into(),
            topic: String::new(),
            reply_topic: String::new(),
            token_env: String::new(),
            detail: Detail::Full,
            notify_finished: true,
            device: String::new(),
        }
    }
}

impl NtfyConfig {
    /// The topic answers come back on.
    pub fn reply_topic(&self) -> String {
        if self.reply_topic.is_empty() {
            format!("{}-reply", self.topic)
        } else {
            self.reply_topic.clone()
        }
    }
}

/// Approval delivery settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ApprovalConfig {
    /// Where prompts are delivered.
    pub ask: AskWhere,
    /// Seconds to wait for a remote answer. No answer declines the action.
    pub timeout_secs: u64,
    /// The ntfy service, used when `ask` is `remote` or `both`.
    pub ntfy: NtfyConfig,
    /// Where the record of approval prompts is kept. Empty for the default
    /// place, `off` to keep none, or a file path.
    pub audit_log: String,
}

impl Default for ApprovalConfig {
    fn default() -> Self {
        ApprovalConfig {
            ask: AskWhere::Screen,
            timeout_secs: 120,
            ntfy: NtfyConfig::default(),
            audit_log: String::new(),
        }
    }
}

/// Whether `name` is a valid ntfy topic: letters, digits, `-` and `_`, at
/// most 64 characters.
pub fn is_topic_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The longest an approval prompt may stand, in seconds.
pub const MAX_APPROVAL_SECS: u64 = 3600;

/// Shortest topic accepted when no access token protects it.
pub const MIN_SECRET_TOPIC: usize = 20;

/// Settings of the Mac app. The command line does not use them.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AppConfig {
    /// The keyboard shortcut that opens the task window from any app, in
    /// the form the `key` action takes, such as `ctrl+alt+c`.
    pub shortcut: String,
    /// The shortcut that opens the task window listening, for a task that
    /// is spoken instead of typed. Empty for none.
    pub voice_shortcut: String,
    /// Whether the app looks for a newer release by itself.
    pub updates: Updates,
    /// Draw a frame around the screen while a task works on it, so that
    /// nobody at the Mac takes the moving pointer for their own doing.
    pub screen_frame: bool,
}

/// Whether the app looks for a newer release by itself, and what it does
/// when it finds one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Updates {
    /// It does not look. Nothing is asked of GitHub unless the user
    /// chooses Check for Updates.
    Off,
    /// It looks once a day and says when there is a newer release.
    Check,
    /// It looks once a day and installs a newer release when the app is
    /// idle, where macOS keeps the app's permissions across the update.
    Install,
}

impl Default for AppConfig {
    fn default() -> Self {
        AppConfig {
            shortcut: "ctrl+alt+c".into(),
            voice_shortcut: "ctrl+alt+v".into(),
            updates: Updates::Off,
            screen_frame: true,
        }
    }
}

/// Checks a shortcut for the app's task window.
pub fn check_shortcut(shortcut: &str) -> Result<()> {
    check_app_shortcut("app.shortcut", shortcut)
}

/// Checks one of the app's system-wide shortcuts, named `setting`.
pub fn check_app_shortcut(setting: &str, shortcut: &str) -> Result<()> {
    let combo = clawdive_core::keys::KeyCombo::parse(shortcut)
        .map_err(|error| anyhow::anyhow!("{setting} {shortcut:?} is not a key combination: {error}"))?;
    let held = combo.modifiers;
    if held.function {
        bail!("{setting} cannot use fn: macOS does not offer it for system-wide shortcuts");
    }
    // A bare key, or one with Shift alone, would be taken away from typing
    // in every app.
    if !(held.cmd || held.ctrl || held.alt) {
        bail!("{setting} {shortcut:?} needs ctrl, alt or cmd, or it would swallow an ordinary key");
    }
    Ok(())
}

/// Whether `language` has the form of a locale: `de`, `de-CH`, `zh-Hant-TW`.
pub fn is_locale(language: &str) -> bool {
    let mut parts = language.split(['-', '_']);
    let primary = parts.next().unwrap_or_default();
    (2..=3).contains(&primary.len())
        && primary.chars().all(|c| c.is_ascii_alphabetic())
        && parts.all(|part| (1..=8).contains(&part.len()) && part.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// How other agents reach the MCP server (`clawdive mcp`).
///
/// There are two ways, and both stay available whatever is set here. An
/// agent that runs on this Mac launches `clawdive mcp` itself and talks to
/// it over standard input and output; nothing here applies to that. An
/// agent that cannot launch programs here, such as one in a container,
/// connects over HTTP to `clawdive mcp --http`, which these settings shape.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct McpConfig {
    /// The address `clawdive mcp --http` listens on.
    pub listen: String,
    /// Allow an address that other machines can reach. Traffic is not
    /// encrypted, so this is for a network the user trusts.
    pub allow_lan: bool,
    /// Over HTTP, stop a running task when its caller has made no call for
    /// this many seconds. 0 never stops it for that.
    pub abandon_after_secs: u64,
    /// Let the agent that starts a task also answer its approval prompts,
    /// beside the screen and the phone. Off unless the user turns it on:
    /// ClawDive cannot tell whether the agent asked a person first.
    pub agent_may_approve: bool,
    /// Have the Mac app serve other agents itself, on `listen`, for as
    /// long as it runs. Their tasks then run through the app: with its
    /// permissions, shown on its screen, stopped with its Stop. Off unless
    /// the user turns it on, since it opens a port on this Mac.
    pub in_app: bool,
}

impl Default for McpConfig {
    fn default() -> Self {
        McpConfig {
            listen: "127.0.0.1:7777".into(),
            allow_lan: false,
            abandon_after_secs: 300,
            agent_may_approve: false,
            in_app: false,
        }
    }
}

/// A command-line program the agent may run in place of driving the screen.
/// Which of the built-in tools the command-line stage may use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BuiltinsConfig {
    /// `fetch`, which reads a public web page as text, and `download`,
    /// which saves one into the Downloads folder.
    pub web: bool,
    /// Ask before a download. A fetch only reads and is never asked about.
    pub download_asks: bool,
    /// `applescript`, which runs a script through `osascript`. Always
    /// asked about.
    pub applescript: bool,
    /// Offer `applescript` on a system that is not macOS too. For tests.
    #[serde(skip)]
    pub applescript_anywhere: bool,
}

impl Default for BuiltinsConfig {
    fn default() -> Self {
        BuiltinsConfig { web: true, download_asks: true, applescript: true, applescript_anywhere: false }
    }
}

/// Its name is the key of its `[tools.<name>]` section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ToolConfig {
    /// The program's file. Empty to look the name up on the `PATH`.
    pub path: String,
    /// What the tool is for, in a sentence. Shown to the model.
    pub about: String,
    /// How to use it. Shown to the model, which otherwise reads the tool's
    /// own help first.
    pub usage: String,
    /// Commands that run without asking, as argument patterns: `*` stands
    /// for one argument, a final `**` for any further ones. Everything else
    /// is put to the user.
    pub safe: Vec<String>,
    /// Environment variables the tool needs, by name. It gets these and a
    /// few basics, not the rest of ClawDive's environment.
    pub env: Vec<String>,
    /// Longest a command may run, in seconds.
    pub timeout_secs: u64,
}

impl Default for ToolConfig {
    fn default() -> Self {
        ToolConfig {
            path: String::new(),
            about: String::new(),
            usage: String::new(),
            safe: Vec::new(),
            env: Vec::new(),
            timeout_secs: 60,
        }
    }
}

/// Models for jobs other than driving the screen. A job without one of its
/// own is done by the main `[model]`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ModelsConfig {
    /// The commander: decides whether command-line tools can do the task,
    /// and runs them. It needs no vision, so a small fast model suits it.
    pub commander: Option<ModelConfig>,
    /// The voice model: turns a dictated task into text, when `[voice]`
    /// says `engine = "model"`. Only `base_url`, `model`, `api_key_env`
    /// and `timeout_secs` are used.
    pub voice: Option<ModelConfig>,
    /// The guard: a model on this Mac that reads what is about to be sent
    /// to a model elsewhere and says whether it is private. It reads text
    /// only. Without this section there is no such check.
    pub guard: Option<ModelConfig>,
    /// The checker: looks at a task the agent calls done and says whether
    /// the evidence shows it. Without this section the model that did the
    /// work is asked, in a call of its own with no memory of the work.
    pub checker: Option<ModelConfig>,
    /// The pointer: says where on a screenshot the thing is that the
    /// screen model names. With it, the screen model need not be good at
    /// positions. It is sent the screenshot the screen model was sent and
    /// a short description. `coordinates` is the system it answers in.
    pub pointer: Option<ModelConfig>,
}

/// What turns a dictated task into text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceEngine {
    /// macOS's own speech recognition, in the Mac app.
    Apple,
    /// The transcription model under `[models.voice]`.
    Model,
}

/// Dictating a task instead of typing it. Used by the Mac app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct VoiceConfig {
    /// What turns speech into text.
    pub engine: VoiceEngine,
    /// The language spoken, as a locale such as `de-CH`. Empty for the
    /// Mac's own language.
    pub language: String,
    /// With `engine = "apple"`: only recognise speech on this Mac, and
    /// refuse where macOS would send the recording to Apple's servers
    /// because it has no on-device recognition for the language.
    pub on_device_only: bool,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        VoiceConfig { engine: VoiceEngine::Apple, language: String::new(), on_device_only: true }
    }
}

/// What is kept on the Mac.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PrivacyConfig {
    /// Blank what looks like a secret in the output of command-line tools
    /// before it is sent to the model.
    pub redact: bool,
    /// Further things to blank there, as regular expressions.
    pub patterns: Vec<String>,
    /// Apps whose windows are blanked in every screenshot, and that the
    /// agent does not click into, type into or open. Each by its name, as
    /// the app is called in the Dock, or by its bundle identifier.
    pub private_apps: Vec<String>,
    /// Blank text on the screen that looks like a secret, where the
    /// desktop can read the text in a screenshot.
    pub redact_screen: bool,
    /// Let the agent type into password fields. Off by default: a password
    /// the agent could type would have had to pass through the model.
    pub type_into_password_fields: bool,
    /// How the guard model under `[models.guard]` is used.
    pub guard: GuardConfig,
}

/// What happens to something the guard model calls private.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhenPrivate {
    /// The user is asked whether it may be sent after all.
    Ask,
    /// It is kept on the Mac without a question.
    Hold,
}

/// Something the guard model reads before it is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardCheck {
    /// The text in a screenshot, app by app. Needs a desktop that can read
    /// text in a capture.
    Screen,
    /// The outline of the window in front.
    Outline,
    /// What a command-line tool printed.
    Commands,
}

/// How the guard model is used: `[privacy.guard]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GuardConfig {
    /// Use the guard model, where `[models.guard]` names one.
    pub enabled: bool,
    /// What happens to something it calls private.
    pub when_private: WhenPrivate,
    /// What it reads.
    pub checks: Vec<GuardCheck>,
    /// Things of the user's own to count as private, in plain words.
    pub also: Vec<String>,
    /// Apps and tools whose content is sent without this check.
    pub trusted: Vec<String>,
    /// Check also what goes to a model on this Mac. Off by default: what
    /// stays on the machine needs no check. On for a local address that
    /// passes requests on to a server elsewhere.
    pub always: bool,
    /// Let the guard model itself be on another machine. Off by default:
    /// what it reads has then left the Mac before it was judged.
    pub elsewhere: bool,
}

impl Default for GuardConfig {
    fn default() -> Self {
        GuardConfig {
            enabled: true,
            when_private: WhenPrivate::Ask,
            checks: vec![GuardCheck::Screen, GuardCheck::Outline, GuardCheck::Commands],
            also: Vec::new(),
            trusted: Vec::new(),
            always: false,
            elsewhere: false,
        }
    }
}

/// The apps kept private unless the user says otherwise: password managers,
/// under the names macOS shows for them in English and German.
pub const DEFAULT_PRIVATE_APPS: &[&str] = &[
    "1Password",
    "Bitwarden",
    "Dashlane",
    "Enpass",
    "KeePassXC",
    "Keychain Access",
    "LastPass",
    "Passwords",
    "Passwörter",
    "Proton Pass",
    "Schlüsselbundverwaltung",
];

impl Default for PrivacyConfig {
    fn default() -> Self {
        PrivacyConfig {
            redact: true,
            patterns: Vec::new(),
            private_apps: DEFAULT_PRIVATE_APPS.iter().map(|app| (*app).to_string()).collect(),
            redact_screen: true,
            type_into_password_fields: false,
            guard: GuardConfig::default(),
        }
    }
}

/// What happens with a web site or an app that is on none of the user's
/// lists. It is part of the rules for sites and apps, which are in the
/// core.
pub use clawdive_core::sites::Unlisted;

/// Which web sites the agent may use.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SitesConfig {
    /// What happens with a site that is on neither list.
    pub unlisted: Unlisted,
    /// Sites used without a question. An entry is a host, which stands for
    /// its subdomains too, optionally followed by the start of a path.
    pub allow: Vec<String>,
    /// Sites never used. Written like `allow`.
    pub block: Vec<String>,
}

impl SitesConfig {
    /// The two lists, ready for matching.
    pub fn rules(&self) -> Result<clawdive_core::sites::Rules> {
        clawdive_core::sites::Rules::new(&self.allow, &self.block)
            .map_err(|problem| anyhow!("[sites]: {problem}"))
    }
}

/// Which apps the agent may use, and for what.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AppsConfig {
    /// What happens with an app that is on none of the lists.
    pub unlisted: Unlisted,
    /// Apps the agent may use for everything, typing and changing included.
    /// Each by its name, as the app is called in the Dock, or by its bundle
    /// identifier (`com.apple.Safari`).
    pub full: Vec<String>,
    /// Apps the agent may look around in: click, scroll, find and copy,
    /// but not type or change. Anything more is asked about.
    pub read: Vec<String>,
    /// Apps the agent never uses. Unlike a private app, such an app stays
    /// visible in screenshots.
    pub never: Vec<String>,
}

impl AppsConfig {
    /// The lists, ready for matching. An app named under both `full` and
    /// `read` has the lesser right.
    pub fn rules(&self) -> clawdive_core::apps::Rules {
        use clawdive_core::apps::Right;
        let mut allow: Vec<(String, Right)> =
            self.read.iter().map(|app| (app.clone(), Right::Read)).collect();
        allow.extend(self.full.iter().map(|app| (app.clone(), Right::Full)));
        clawdive_core::apps::Rules::new(&allow, &self.never)
    }

    /// Whether the user has named an app the agent must keep out of or
    /// only look at, or confined it to the listed ones. An action is then
    /// not performed where the desktop cannot say which app it goes to.
    pub fn restricts(&self) -> bool {
        !self.never.is_empty() || !self.read.is_empty() || self.unlisted == Unlisted::Block
    }
}

/// A list of strings as it is written in a TOML file.
fn toml_list(items: &[String]) -> String {
    let quoted: Vec<String> = items.iter().map(|item| format!("{item:?}")).collect();
    format!("[{}]", quoted.join(", "))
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
    /// Where approval prompts are delivered.
    pub approval: ApprovalConfig,
    /// Settings of the Mac app.
    pub app: AppConfig,
    /// How other agents reach the MCP server.
    pub mcp: McpConfig,
    /// Models for jobs other than driving the screen.
    pub models: ModelsConfig,
    /// Command-line programs the agent may run, by name.
    pub tools: std::collections::BTreeMap<String, ToolConfig>,
    /// The tools that are built in.
    pub builtins: BuiltinsConfig,
    /// What is kept on the Mac.
    pub privacy: PrivacyConfig,
    /// Which web sites the agent may use.
    pub sites: SitesConfig,
    /// Which apps the agent may use, and for what.
    pub apps: AppsConfig,
    /// Dictating a task.
    pub voice: VoiceConfig,
    /// The record of what each task did.
    pub record: RecordConfig,
}

/// How much of a task goes into its record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordDetail {
    /// What was done and what came of it, with sizes and hashes of what
    /// the models were sent in place of the content.
    Actions,
    /// The content as well: what each model was asked and answered, what
    /// tools printed, the outline of a window.
    Full,
}

/// For which tasks the record has to be written for the task to go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordRequired {
    /// None: a record that cannot be written is done without.
    Never,
    /// Tasks nobody watches: those another agent starts, and those that
    /// start by themselves.
    Unwatched,
    /// Every task.
    Always,
}

/// The record of what each task did: `[record]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RecordConfig {
    /// Keep a record of every task.
    pub enabled: bool,
    /// How much goes into it.
    pub detail: RecordDetail,
    /// For which tasks it has to be written: such a task does not start,
    /// and does not go on, without its record.
    pub required: RecordRequired,
    /// The folder it is kept in. Empty for the default place:
    /// `~/Library/Logs/ClawDive/record` on macOS.
    pub path: String,
}

impl Default for RecordConfig {
    fn default() -> Self {
        RecordConfig {
            enabled: true,
            detail: RecordDetail::Actions,
            required: RecordRequired::Unwatched,
            path: String::new(),
        }
    }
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
    /// Google's Gemini API.
    Gemini,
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
            // Through Google's OpenAI-compatible endpoint. Gemini models
            // give positions on a 0 to 1000 grid.
            Preset::Gemini => ModelConfig {
                base_url: "https://generativelanguage.googleapis.com/v1beta/openai".into(),
                api_key_env: "GEMINI_API_KEY".into(),
                coordinates: Coordinates::Normalized1000,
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
        if self.privacy.private_apps.len() > 200 {
            bail!("privacy.private_apps takes at most 200 entries");
        }
        for app in &self.privacy.private_apps {
            if app.trim().is_empty() || app.chars().count() > 100 || app.chars().any(char::is_control) {
                bail!("privacy.private_apps: {app:?} is not an app's name");
            }
        }
        if self.agent.resume_after_secs > 600 {
            bail!("agent.resume_after_secs must be at most 600");
        }
        if self.agent.label_words.len() > 200 {
            bail!("agent.label_words takes at most 200 entries");
        }
        for word in &self.agent.label_words {
            let letters = word.chars().filter(|c| c.is_alphanumeric()).count();
            if letters == 0 || word.chars().count() > 60 {
                bail!("agent.label_words: {word:?} must hold letters or digits, 60 characters at most");
            }
        }
        if self.screen.settle_max_ms > 60_000 || self.screen.settle_min_ms > self.screen.settle_max_ms {
            bail!("screen.settle_max_ms must be at most 60000 and not below screen.settle_min_ms");
        }
        if self.agent.earlier_tasks > 10 {
            bail!("agent.earlier_tasks must be at most 10");
        }
        if self.agent.max_steps == 0 {
            bail!("agent.max_steps must be at least 1");
        }
        if !self.agent.max_cost.is_finite() || self.agent.max_cost < 0.0 {
            bail!("agent.max_cost must be 0, for no limit, or an amount in dollars");
        }
        check_shortcut(&self.app.shortcut)?;
        if !self.app.voice_shortcut.is_empty() {
            check_app_shortcut("app.voice_shortcut", &self.app.voice_shortcut)?;
            let same = clawdive_core::keys::KeyCombo::parse(&self.app.voice_shortcut).ok()
                == clawdive_core::keys::KeyCombo::parse(&self.app.shortcut).ok();
            if same {
                bail!("app.voice_shortcut and app.shortcut are the same keys; each needs its own");
            }
        }
        if !self.voice.language.is_empty() && !is_locale(&self.voice.language) {
            bail!("voice.language {:?} is not a locale such as \"de-CH\" or \"en\"", self.voice.language);
        }
        match (&self.voice.engine, &self.models.voice) {
            (VoiceEngine::Model, None) => {
                bail!("voice.engine = \"model\" needs a [models.voice] section with base_url and model");
            }
            (_, Some(voice)) if voice.base_url.trim().is_empty() || voice.model.trim().is_empty() => {
                bail!("[models.voice] needs base_url and model");
            }
            _ => {}
        }
        for (name, tool) in &self.tools {
            let plain = !name.is_empty()
                && name.len() <= 64
                && !name.starts_with('-')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c));
            if !plain {
                bail!("[tools.{name}]: a tool's name must be a plain program name, without a path or spaces");
            }
            if !tool.path.is_empty() && !Path::new(&tool.path).is_absolute() {
                bail!("tools.{name}.path must be a full path starting with / (got {:?})", tool.path);
            }
            if !(1..=3600).contains(&tool.timeout_secs) {
                bail!("tools.{name}.timeout_secs must be between 1 and 3600");
            }
            if tool.safe.iter().any(|pattern| {
                pattern.contains("**") && !pattern.trim_end().ends_with(" **") && pattern.trim() != "**"
            }) {
                bail!("tools.{name}.safe: ** may only be the last word of a pattern");
            }
        }
        crate::privacy::Redactor::new(&self.privacy)?;
        if let Some(commander) = &self.models.commander {
            if commander.base_url.trim().is_empty() || commander.model.trim().is_empty() {
                bail!("[models.commander] needs base_url and model, like [model]");
            }
        }
        if let Some(guard) = &self.models.guard {
            if guard.base_url.trim().is_empty() || guard.model.trim().is_empty() {
                bail!("[models.guard] needs base_url and model, like [model]");
            }
            if !(guard.base_url.starts_with("http://") || guard.base_url.starts_with("https://")) {
                bail!("models.guard.base_url must start with http:// or https:// (got {:?})", guard.base_url);
            }
            // What the guard reads is what must not leave: it has to run
            // here, unless the user says in so many words that it need not.
            if !self.privacy.guard.elsewhere && !crate::llm::http::on_this_machine(&guard.base_url) {
                bail!(
                    "[models.guard] has to be a model on this Mac (localhost), because it reads what must \
                     not leave it; {:?} is not. If that server is yours, set elsewhere = true under \
                     [privacy.guard]",
                    guard.base_url
                );
            }
        }
        if let Some(checker) = &self.models.checker {
            if checker.base_url.trim().is_empty() || checker.model.trim().is_empty() {
                bail!("[models.checker] needs base_url and model, like [model]");
            }
            if !(checker.base_url.starts_with("http://") || checker.base_url.starts_with("https://")) {
                bail!(
                    "models.checker.base_url must start with http:// or https:// (got {:?})",
                    checker.base_url
                );
            }
        }
        if let Some(pointer) = &self.models.pointer {
            if pointer.base_url.trim().is_empty() || pointer.model.trim().is_empty() {
                bail!("[models.pointer] needs base_url and model, like [model]");
            }
            if !(pointer.base_url.starts_with("http://") || pointer.base_url.starts_with("https://")) {
                bail!(
                    "models.pointer.base_url must start with http:// or https:// (got {:?})",
                    pointer.base_url
                );
            }
        }
        let guard = &self.privacy.guard;
        if guard.also.len() > 20 {
            bail!("privacy.guard.also takes at most 20 entries");
        }
        for words in &guard.also {
            if words.trim().is_empty() || words.chars().count() > 200 || words.chars().any(char::is_control) {
                bail!("privacy.guard.also: {words:?} must be a few words, 200 characters at most");
            }
        }
        if guard.trusted.len() > 200 {
            bail!("privacy.guard.trusted takes at most 200 entries");
        }
        for name in &guard.trusted {
            if name.trim().is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
                bail!("privacy.guard.trusted: {name:?} is not the name of an app or a tool");
            }
        }
        if self
            .mcp
            .listen
            .rsplit_once(':')
            .is_none_or(|(host, port)| host.is_empty() || port.parse::<u16>().is_err())
        {
            bail!(
                "mcp.listen must be an address and a port, like 127.0.0.1:7777 (got {:?})",
                self.mcp.listen
            );
        }
        if self.approval.ask != AskWhere::Screen {
            let ntfy = &self.approval.ntfy;
            if !(ntfy.server.starts_with("http://") || ntfy.server.starts_with("https://")) {
                bail!("approval.ntfy.server must start with http:// or https://");
            }
            if ntfy.topic.is_empty() {
                bail!(
                    "remote approval needs a topic. Run `clawdive approval new-topic` and put the \
                     result under [approval.ntfy] in the config file"
                );
            }
            if !is_topic_name(&ntfy.topic) || !is_topic_name(&ntfy.reply_topic()) {
                bail!("approval.ntfy topics may contain only letters, digits, - and _, up to 64 characters");
            }
            // Whoever can read the topic can approve actions on this Mac.
            if ntfy.token_env.is_empty() && ntfy.topic.len() < MIN_SECRET_TOPIC {
                bail!(
                    "approval.ntfy.topic is too short to be a secret ({} characters; at least {MIN_SECRET_TOPIC} \
                     are needed without an access token). Generate one with `clawdive approval new-topic`",
                    ntfy.topic.len()
                );
            }
            if self.approval.timeout_secs == 0 {
                bail!("approval.timeout_secs must be at least 1");
            }
            // An approval is for what is on the screen now. A question
            // that stands for hours is answered about a screen long gone.
            if self.approval.timeout_secs > MAX_APPROVAL_SECS {
                bail!(
                    "approval.timeout_secs must be at most {MAX_APPROVAL_SECS} (an hour): a question is \
                     about the screen as it is, and does not keep"
                );
            }
        }
        self.sites.rules()?;
        for (list, apps) in
            [("full", &self.apps.full), ("read", &self.apps.read), ("never", &self.apps.never)]
        {
            if apps.iter().any(|app| app.trim().is_empty()) {
                bail!("[apps]: an entry of `{list}` is empty");
            }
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
# After an action, "detect" waits until the screen has stopped changing, up to
# settle_max_ms: short when nothing moves, longer while a page loads. "fixed"
# always waits settle_ms.
settle = "detect"
settle_max_ms = {settle_max_ms}
settle_ms = {settle_ms}

[agent]
# A task goes on until it is done or one of these two is reached. The agent
# is told to keep trying other ways rather than give up, so they are what
# bounds a task that cannot be done.
max_steps = {max_steps}
# Most a task may cost, in US dollars. 0 sets no limit. Calls whose price is
# not known do not count.
max_cost = 0.0
# "always": ask before every action. "risky": ask before actions that send,
# delete, pay or run commands. "never": do not ask.
confirm = "risky"
# "dialog" (macOS system dialog) or "terminal".
confirm_ui = {confirm_ui:?}
# Move the pointer into the top-left corner of the screen to stop a run.
stop_corner = true
# When you use the mouse or keyboard yourself while a task runs: "pause"
# waits until you have stopped for resume_after_secs, then looks at the
# screen again and goes on; "stop" ends the task; "ignore" carries on.
user_input = "pause"
resume_after_secs = 3
# End a task after this many steps in a row that changed nothing on the
# screen: it is stuck. 0 turns this off.
stall_steps = 4
# A model takes seconds to decide, and the screen can change meanwhile: a
# dialog appears, a page finishes loading and moves. Before a click or a
# drag ClawDive looks again, and if the spot it is aimed at has changed it
# sends the model the new screen in place of acting. false turns this off.
stale_check = true
# Before a screenshot is sent, try the task from an outline of the window in
# front: its buttons, fields and text as macOS describes them, in words. No
# picture leaves the Mac for a task done that way, and a model that cannot
# see pictures can do it. The task goes on with screenshots when the outline
# does not show what it needs. Only the Mac app can read the outline.
outline = true
# When the model calls a task done, that is its own word. For a task nobody
# watches, one more model call checks it: given only the task, the steps
# with their results and the last screen, it says whether the evidence shows
# the task was done. If not, the task goes back to the agent once.
# "unwatched": tasks another agent starts, and scheduled ones. "always":
# every task. "off": none. It costs one model call per task.
completion_check = "unwatched"
# A task you start is told about the tasks you gave before it, so that
# "the previous task" or "carry on" means something: how each of the last
# few was worded and how it ended, and what the most recent one did, step by
# step. Only your own tasks of the last 12 hours that ran with the same
# model are told, never to a task another agent starts, and only what that
# model was sent or wrote before. 0 tells nothing.
earlier_tasks = 3
# "paste" enters text through the clipboard: exact, fast and untouched by
# autocorrect, but it replaces the clipboard for a moment (plain text is put
# back; a copied image or file is lost). "keys" types key by key instead.
typing = "paste"
# Before a click, read the label of the button or link under the pointer and
# ask first if it says that it sends, pays, deletes or publishes, whatever
# the model said about the click. The same before Return or Space, for the
# button that has the keyboard's focus and a dialog's highlighted button.
# Needs the Accessibility permission.
label_check = true
# Your own words to ask about, on top of the built-in list, e.g.
# ["check out", "freigeben"].
label_words = []

[approval]
# Where approval prompts go. "screen": this Mac only. "remote": your phone
# only, for a Mac without a screen or when you are away from it. "both":
# both at once, and the first answer counts.
ask = "screen"
# For how many seconds a prompt can be answered, on whichever channel it was
# put: the screen, your phone, the agent that started the task. After that it
# is declined, the prompt on the screen is taken down, and an answer that
# comes later counts for nothing. 1 to 3600: a prompt is about the screen as
# it is, and does not keep. See docs/remote-approval.md for every time limit.
timeout_secs = 120
# Every approval prompt is recorded: when it was raised, how it was settled,
# when, and on which channel. Leave empty for the default file
# (~/Library/Logs/ClawDive/approvals.jsonl on macOS), give a path, or "off".
# While the record is on, an approval that cannot be written to it is declined.
audit_log = ""

# Remote prompts go through ntfy (https://ntfy.sh, or a server of your own).
# Run `clawdive approval new-topic` for a topic, subscribe to it in the ntfy
# app on your phone, and paste it here. Anyone who knows the topic can approve
# actions on this Mac, so treat it as a password.
# [approval.ntfy]
# server = "https://ntfy.sh"
# topic = ""
# detail = "full"          # "minimal" keeps typed text out of notifications
# notify_finished = true   # also notify when a task ends
# device = ""              # a name for the phone that subscribes, such as
#                          # "Sam's iPhone": written into the approval log
#                          # with every answer from there. It is your word
#                          # for the phone; ntfy does not say which device
#                          # answered.

# The Mac app. The command line ignores this section.
[app]
# The keyboard shortcut that opens the task window from any app. Modifiers are
# ctrl, alt (Option), cmd and shift; it needs ctrl, alt or cmd. Examples:
# "ctrl+alt+c", "cmd+shift+space", "ctrl+alt+f5". Restart the app after a change.
shortcut = "ctrl+alt+c"
# The same window, opened listening: say the task instead of typing it, look
# at what was understood, press Return. "" for none.
voice_shortcut = "ctrl+alt+v"
# Whether the app looks for a newer release by itself. "off": it does not;
# nothing is asked of GitHub unless you choose Check for Updates in the menu.
# "check": it looks once a day and tells you. "install": it also installs
# the newer release once it is idle, where macOS keeps the app's permissions
# across the update, and tells you otherwise.
updates = "off"
# A glowing frame around the screen for as long as a task looks at it or acts
# on it, so that it is plain when ClawDive has the screen. It is steady and
# dimmer while the task waits for you. It is never part of a screenshot.
# `clawdive run` and `clawdive mcp` in a terminal draw it too, where `clawdive`
# is the engine inside ClawDive.app; there it stays as it is until the task ends.
screen_frame = true

# Dictating a task in the Mac app. "apple" uses macOS's own speech
# recognition. With on_device_only it is done on this Mac or not at all:
# where macOS has no on-device recognition for the language, it would send
# the recording to Apple, and ClawDive then refuses instead. "model" sends
# the recording to the transcription model under [models.voice].
[voice]
engine = "apple"
# The language spoken, such as "de-CH". Empty for the Mac's own language.
language = ""
on_device_only = true

# The voice model, for engine = "model": any service with OpenAI's
# audio/transcriptions endpoint, OpenRouter and local speech servers among
# them. The recording of what you said goes there.
#
# [models.voice]
# provider = "openai"
# base_url = "https://api.openai.com/v1"
# model = "whisper-1"
# api_key_env = "OPENAI_API_KEY"

# Other agents can hand ClawDive tasks through its MCP server, in two ways.
# An agent that runs on this Mac launches `clawdive mcp` itself; nothing below
# applies to that. An agent that cannot launch programs here, such as one in a
# Docker container, connects over HTTP: start `clawdive mcp --http` on this
# Mac and leave it running. Make the token it requires with
# `clawdive mcp --new-token`.
[mcp]
# Where `clawdive mcp --http` listens. 127.0.0.1 is this Mac only; a container
# on Docker Desktop reaches it as http://host.docker.internal:7777/mcp.
listen = "127.0.0.1:7777"
# Addresses that other machines can reach are refused unless this is true.
# Traffic, the token included, is not encrypted.
allow_lan = false
# Over HTTP, a running task is stopped when its caller has made no call for
# this many seconds. 0 never stops it for that.
abandon_after_secs = 300
# Approval prompts are answered on this Mac's screen or on your phone. Set this
# to true to let the agent that started a task answer them as well, so that you
# can approve in the chat you have with that agent. Turn it on with care:
# ClawDive cannot tell whether the agent asked you or decided by itself, so the
# gate is then only as strong as that agent's own rules for asking you. Every
# answer it gives is logged as such, and announced on your phone if you use
# phone approval.
agent_may_approve = false
# Have the Mac app serve other agents itself, on the address above, while it
# runs. Their tasks then go through the app: with its permissions, shown on
# its screen and stopped with its Stop. Needs a token (clawdive mcp --new-token;
# the app makes one if there is none). Leave it off if `clawdive service` is
# installed: the two would want the same address.
in_app = false

# Which web sites ClawDive may use. A site on `allow` is used without a
# question, a site on `block` never, and you are not asked about it. An
# entry is a host, which stands for its subdomains too, and may go on with
# the start of a path: "wikipedia.org", "github.com/rust-lang". Where both
# lists match, the more specific entry decides.
#
# `unlisted` says what happens with every other site: "ask" asks you once
# per task (in the Mac app the prompt has a button that puts the site on the
# list for good), "allow" uses it, "block" keeps ClawDive to the listed
# sites. With confirm = "never" nobody is asked, so "ask" then allows.
#
# This covers the fetch and download tools, addresses ClawDive types, and,
# in the Mac app, the page a browser shows: on a blocked page ClawDive does
# nothing, and the page is blanked in the screenshot. See
# docs/sites-and-apps.md for what it cannot see.
[sites]
unlisted = "ask"
allow = []
block = []

# Which apps ClawDive may use. `full`: everything. `read`: look around
# (click, scroll, find, copy), but typing and changing are asked about.
# `never`: not used at all, and you are not asked. `unlisted` is for every
# other app, as under [sites]. An app is written by its name as in the
# Dock, "Safari", or by its bundle identifier, "com.apple.Safari", which
# is the same in every language and is what the Mac app's settings write.
[apps]
unlisted = "ask"
full = []
read = []
never = []

# Tools that are built in, for the same purpose as the command-line tools
# below: to do a task without the screen where that is possible.
#   fetch        reads a public web page or file as text. It only reads, as
#                loading an address in a browser does, and asks only for a
#                site that [sites] says to ask about. It does not reach
#                this Mac or your local network.
#   download     saves a web address as a file in your Downloads folder,
#                never over an existing file. Asks unless download_asks = false.
#   applescript  runs a script through macOS's osascript. Asks, except
#                for a script that stays within apps listed under [apps]
#                full and neither sends, deletes, pays nor runs something
#                else. A script that reaches a private app is not run.
[builtins]
web = true
download_asks = true
applescript = true

# Command-line tools ClawDive may use in place of the screen. Where one of
# them can do the task, no screenshot is taken and the task is done in a
# fraction of the time. Only the programs listed here can be run, each is
# started directly with its arguments (no shell), and a command is put to you
# for approval unless it matches one of the tool's `safe` patterns. In a
# pattern, * stands for one argument and a final ** for any further ones.
# A tool's own --help never asks.
#
# [tools.gog]
# about = "Google Workspace from the command line: Gmail, Calendar, Drive."
# safe = ["gmail search **", "calendar list **"]
# env = ["GOG_ACCOUNT"]        # variables the tool needs; it gets no others
# path = ""                    # set a full path if it is not on the PATH
# timeout_secs = 60

# The commander decides whether those tools can do a task, and runs them. It
# reads no screenshots, so a small fast model suits it. Without this section
# the main [model] does the job. The fields are the same as in [model].
#
# [models.commander]
# provider = "anthropic"
# base_url = "https://api.anthropic.com"
# model = "claude-haiku-5-5"
# api_key_env = "ANTHROPIC_API_KEY"

# The model that checks a finished task (see completion_check above). Without
# this section the model that did the work is asked, in a call of its own.
# It is sent what that model was sent, so a checker elsewhere is not used
# for a task whose own model runs on this Mac.
#
# [models.checker]
# provider = "anthropic"
# base_url = "https://api.anthropic.com"
# model = "claude-haiku-5-5"
# api_key_env = "ANTHROPIC_API_KEY"

# A model that finds positions. With it, the model above says what it wants
# to click, "the Send button", and this one says where that is on the same
# screenshot. That lets the model above be one that reasons well and aims
# badly, and costs one short call per thing clicked. `coordinates` is the
# system this model answers in. It is sent the screenshot the model above
# was sent, so one elsewhere is not used while the model above runs on
# this Mac.
#
# [models.pointer]
# provider = "openai"
# base_url = "http://localhost:11434/v1"
# model = "a-model-made-for-pointing"
# coordinates = "normalized_1000"

# What a command-line tool prints goes to the model. Before it does, ClawDive
# blanks what looks like a secret: keys and tokens, private keys, passwords
# written as name and value, one-time codes, card numbers. It goes by shape
# and does not understand what it reads, so it cannot catch everything.
[privacy]
redact = true
# Further things to blank, as regular expressions, for example an account
# number: patterns = ['CH\d{{2}}(?: ?\d{{4}}){{4}} ?\d']
patterns = []
# Every step sends a screenshot to the model. The windows of these apps are
# blanked in it, and ClawDive does not click into them, type into them or
# open them. Names as in the Dock, or bundle identifiers; add what you keep
# private, for example "Signal" or "com.apple.MobileSMS" for Messages. An
# empty list turns this off.
private_apps = {private_apps}
# Blank text on the screen that looks like a secret, by the same shapes as
# above. Only the Mac app can read text in a screenshot; the command line
# cannot, and sends the text as it is.
redact_screen = true
# ClawDive does not type into password fields: a password it could type
# would have passed through the model. Fill those in yourself, or let your
# password manager. true lifts this.
type_into_password_fields = false

# A record of what each task did: every model call, action and result, what
# was read and what was kept back, one file per task. Every entry is chained
# to the one before it, and each finished task is sealed into an index whose
# last entry is also kept in the Keychain, so a change to the record shows.
# `clawdive record` lists, shows and checks it.
[record]
enabled = true
# "actions": what was done and what came of it, with sizes and hashes of
# what the models were sent. "full": the content as well: what each model
# was asked and answered, what tools printed, a window's outline. Passwords
# from the credential store are in neither.
detail = "actions"
# A task that has to have a record does not start, and does not go on,
# when its record cannot be written. "unwatched": tasks another agent
# starts and scheduled ones. "always": every task. "never": none.
required = "unwatched"
# The folder. Empty for ~/Library/Logs/ClawDive/record.
path = ""

# A model on this Mac can read what is about to be sent to a model elsewhere:
# the text on the screen app by app, the outline of a window, what a tool
# printed. Where it finds something private (a personal conversation, health,
# money, identity papers) you are asked before it is sent, and a no keeps
# that app out of the task. It reads text, so a small model does. It has to
# run on this Mac. Nothing is checked that goes to a model on this Mac.
#
# [models.guard]
# provider = "openai"
# base_url = "http://localhost:11434/v1"
# model = ""                   # a small model you have pulled
# api_key_env = ""
# timeout_secs = 30
#
# [privacy.guard]
# when_private = "ask"         # or "hold": keep it on the Mac without asking
# checks = ["screen", "outline", "commands"]
# also = []                    # your own, in words: ["anything about my employer's customers"]
# trusted = []                 # apps and tools sent without the check: ["Notes", "gh"]
# always = false               # check also what goes to a model on this Mac
# elsewhere = false            # let the guard itself be on another machine
"#,
            base_url = m.base_url,
            api_key_env = m.api_key_env,
            max_tokens_param = m.max_tokens_param,
            timeout_secs = m.timeout_secs,
            max_edge = config.screen.max_edge,
            max_patches = config.screen.max_patches,
            jpeg_quality = config.screen.jpeg_quality,
            private_apps = toml_list(&config.privacy.private_apps),
            settle_ms = config.screen.settle_ms,
            settle_max_ms = config.screen.settle_max_ms,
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

    const PRESETS: [Preset; 7] = [
        Preset::Anthropic,
        Preset::Openai,
        Preset::Openrouter,
        Preset::Gemini,
        Preset::Ollama,
        Preset::Lmstudio,
        Preset::Llamacpp,
    ];

    #[test]
    fn the_guard_model_has_to_be_on_this_machine() {
        let with = |guard: &str, extra: &str| -> Config {
            let mut config: Config = toml::from_str(&format!(
                "[models.guard]\nprovider = \"openai\"\nbase_url = \"{guard}\"\nmodel = \"small\"\n{extra}"
            ))
            .unwrap();
            config.model = Preset::Anthropic.model_config();
            config
        };
        // A server elsewhere would be sent what must not leave.
        let error = with("https://api.example.com/v1", "").validate().unwrap_err().to_string();
        assert!(error.contains("[models.guard] has to be a model on this Mac"), "{error}");
        // Unless the user says that the server is theirs.
        with("https://api.example.com/v1", "\n[privacy.guard]\nelsewhere = true\n").validate().unwrap();
        // On this machine, under any of its names.
        for local in ["http://localhost:11434/v1", "http://127.0.0.1:8080", "http://[::1]:1234/v1"] {
            with(local, "").validate().unwrap_or_else(|error| panic!("{local}: {error}"));
        }
        assert!(with("localhost:11434", "").validate().is_err());
        assert!(with("http://localhost:11434/v1", "").models.guard.is_some());

        // The settings, and what they default to.
        let config = with(
            "http://localhost:11434/v1",
            "\n[privacy.guard]\nwhen_private = \"hold\"\nchecks = [\"commands\"]\nalso = [\"Project Heron\"]\n\
             trusted = [\"Notes\"]\nalways = true\n",
        );
        config.validate().unwrap();
        let guard = &config.privacy.guard;
        assert_eq!((guard.when_private, guard.always, guard.enabled), (WhenPrivate::Hold, true, true));
        assert_eq!(guard.checks, vec![GuardCheck::Commands]);
        let defaults = GuardConfig::default();
        assert_eq!(defaults.when_private, WhenPrivate::Ask);
        assert_eq!(defaults.checks, vec![GuardCheck::Screen, GuardCheck::Outline, GuardCheck::Commands]);
        assert!(!defaults.always && !defaults.elsewhere && defaults.also.is_empty());
        assert!(toml::from_str::<Config>("[privacy.guard]\nwhen_private = \"send\"\n").is_err());
        let mut wordy = with("http://localhost:11434/v1", "");
        wordy.privacy.guard.also = vec!["x".repeat(201)];
        assert!(wordy.validate().is_err());
    }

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
        let mut negative = Config::default();
        negative.agent.max_cost = -1.0;
        assert!(negative.validate().is_err());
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
    fn approval_settings() {
        assert_eq!(Config::default().approval.ask, AskWhere::Screen);
        let parsed: Config = toml::from_str(
            "[approval]\nask = \"both\"\ntimeout_secs = 60\n\n[approval.ntfy]\n\
             topic = \"cd-3f9a7c21e84b5d06a1c2\"\ndetail = \"minimal\"\n",
        )
        .unwrap();
        assert_eq!(parsed.approval.ask, AskWhere::Both);
        assert_eq!(parsed.approval.timeout_secs, 60);
        assert_eq!(parsed.approval.ntfy.detail, Detail::Minimal);
        assert_eq!(parsed.approval.ntfy.server, "https://ntfy.sh");
        assert_eq!(parsed.approval.ntfy.reply_topic(), "cd-3f9a7c21e84b5d06a1c2-reply");

        let mut config = Config { model: Preset::Anthropic.model_config(), ..Config::default() };
        config.approval.ask = AskWhere::Remote;
        assert!(config.validate().unwrap_err().to_string().contains("needs a topic"));
        config.approval.ntfy.topic = "short".into();
        assert!(config.validate().unwrap_err().to_string().contains("too short to be a secret"));
        config.approval.ntfy.topic = "has spaces and is long enough".into();
        assert!(config.validate().is_err());
        config.approval.ntfy.topic = "cd-3f9a7c21e84b5d06a1c2".into();
        config.validate().unwrap();
        // A short topic is acceptable when an access token protects it.
        config.approval.ntfy.topic = "mac-mini".into();
        config.approval.ntfy.token_env = "NTFY_TOKEN".into();
        config.validate().unwrap();
        // None of this matters while prompts stay on the screen.
        let mut local = Config { model: Preset::Anthropic.model_config(), ..Config::default() };
        local.approval.ntfy.topic = "x".into();
        local.validate().unwrap();
    }

    #[test]
    fn topic_names() {
        assert!(is_topic_name("abc_DEF-123"));
        assert!(!is_topic_name(""));
        assert!(!is_topic_name("a/b"));
        assert!(!is_topic_name("a b"));
        assert!(!is_topic_name(&"a".repeat(65)));
    }

    #[test]
    fn coordinates_serde_names() {
        let parsed: Config = toml::from_str("[model]\ncoordinates = \"normalized_1000\"\n").unwrap();
        assert_eq!(parsed.model.coordinates, Coordinates::Normalized1000);
    }

    #[test]
    fn the_template_loads_and_its_example_pattern_is_one() {
        let text = Config::template(Preset::Anthropic);
        let config: Config = toml::from_str(&text).unwrap();
        config.validate().unwrap();
        assert!(config.privacy.redact && config.privacy.patterns.is_empty());
        assert!(config.tools.is_empty() && config.models.commander.is_none());
        // The example in the comment is written as the user would paste it.
        let example = text.lines().find(|line| line.contains("patterns = ['")).unwrap();
        let pattern = example.split('\'').nth(1).unwrap();
        assert_eq!(pattern, r"CH\d{2}(?: ?\d{4}){4} ?\d");
        let own = PrivacyConfig { patterns: vec![pattern.to_string()], ..PrivacyConfig::default() };
        assert!(crate::privacy::Redactor::new(&own).is_ok());
    }

    #[test]
    fn the_app_shortcut_is_checked() {
        assert_eq!(Config::default().app.shortcut, "ctrl+alt+c");
        let parsed: Config = toml::from_str("[app]\nshortcut = \"cmd+shift+space\"\n").unwrap();
        assert_eq!(parsed.app.shortcut, "cmd+shift+space");
        for good in ["ctrl+alt+c", "cmd+shift+space", "alt+f5", "Control+Option+K"] {
            assert!(check_shortcut(good).is_ok(), "{good}");
        }
        // Punctuation, by its name where it has one and as itself otherwise,
        // and letters beyond the English ones.
        for good in [
            "ctrl+alt+comma",
            "ctrl+alt+period",
            "cmd+shift+slash",
            "ctrl+minus",
            "ctrl+plus",
            "ctrl+alt+;",
            "ctrl+alt+[",
            "cmd+alt+\\",
            "ctrl+alt+=",
            "ctrl+alt+ö",
            "ctrl+alt+home",
        ] {
            assert!(check_shortcut(good).is_ok(), "{good}");
        }
        // Not a key combination, a key that typing needs, and a modifier
        // macOS does not offer for this.
        for bad in ["", "ctrl+alt", "c", "shift+c", "space", "fn+ctrl+c", "ctrl+alt+nosuchkey"] {
            assert!(check_shortcut(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_prompt_does_not_stand_for_longer_than_an_hour() {
        let with = |timeout_secs: u64| {
            let mut config: Config = toml::from_str(&Config::template(Preset::Anthropic)).unwrap();
            config.approval.ask = AskWhere::Remote;
            config.approval.ntfy.topic = "clawdive-0123456789abcdef0123".into();
            config.approval.timeout_secs = timeout_secs;
            config.validate()
        };
        assert!(with(1).is_ok() && with(300).is_ok() && with(MAX_APPROVAL_SECS).is_ok());
        let refused = with(MAX_APPROVAL_SECS + 1).unwrap_err().to_string();
        assert!(refused.contains("at most 3600"), "{refused}");
        assert!(with(0).is_err());
    }
}
