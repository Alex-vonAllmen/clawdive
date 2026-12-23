//! Reading and changing the config file for a program, such as the Mac
//! app's settings window, that does not parse it itself.
//!
//! [`describe`] gives the configuration as JSON. [`apply`] changes the file:
//! it keeps everything it was not asked to change, comments included, and
//! refuses a change that would leave a file ClawDive cannot use.

use crate::config::{Config, ModelConfig, Preset};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::Path;
use toml_edit::{Array, DocumentMut, Item, Table};

/// The presets, in the order a picker should show them.
const PRESETS: &[(&str, &str, Preset)] = &[
    ("anthropic", "Anthropic (Claude)", Preset::Anthropic),
    ("openai", "OpenAI", Preset::Openai),
    ("gemini", "Google Gemini", Preset::Gemini),
    ("openrouter", "OpenRouter", Preset::Openrouter),
    ("ollama", "Ollama, on this Mac", Preset::Ollama),
    ("lmstudio", "LM Studio, on this Mac", Preset::Lmstudio),
    ("llamacpp", "llama.cpp, on this Mac", Preset::Llamacpp),
];

/// The preset with this name, as `clawdive init --preset` spells it.
pub fn preset(name: &str) -> Option<Preset> {
    PRESETS.iter().find(|(known, _, _)| *known == name).map(|(_, _, preset)| *preset)
}

/// The name of the preset a model's settings come from, going by its server.
fn preset_of(model: &ModelConfig) -> Option<&'static str> {
    PRESETS
        .iter()
        .find(|(_, _, preset)| preset.model_config().base_url == model.base_url)
        .map(|(name, _, _)| *name)
}

/// The configuration in `file` as JSON: the settings themselves, whether
/// they are usable, and the presets a model can be chosen from.
pub fn describe(file: &Path) -> Value {
    let (config, problem) = match Config::load(file) {
        Ok(config) => {
            let problem = config.validate().err().map(|error| format!("{error:#}"));
            (config, problem)
        }
        Err(error) if !file.exists() => {
            let _ = error;
            (Config::default(), Some("there is no config file yet".to_string()))
        }
        Err(error) => (Config::default(), Some(format!("{error:#}"))),
    };
    let presets: Vec<Value> = PRESETS
        .iter()
        .map(|(name, title, preset)| {
            let model = preset.model_config();
            json!({"name": name, "title": title, "model": model.model, "api_key_env": model.api_key_env})
        })
        .collect();
    json!({
        "file": file.display().to_string(),
        "exists": file.exists(),
        "problem": problem,
        "config": serde_json::to_value(&config).unwrap_or(Value::Null),
        "model_preset": preset_of(&config.model),
        "commander_preset": config.models.commander.as_ref().and_then(preset_of),
        "pointer_preset": config.models.pointer.as_ref().and_then(preset_of),
        "presets": presets,
    })
}

/// What to change in the config file.
#[derive(Debug, Default, Clone)]
pub struct Changes {
    /// Replace `[model]` with this preset's settings.
    pub model_preset: Option<Preset>,
    /// Replace `[models.commander]` with this preset's settings.
    pub commander_preset: Option<Preset>,
    /// Replace `[models.pointer]` with this preset's settings.
    pub pointer_preset: Option<Preset>,
    /// Settings by dotted path, such as `agent.confirm`. `null` removes
    /// the setting, or the whole section if the path names one.
    pub set: Vec<(String, Value)>,
}

fn toml_value(value: &Value, path: &str) -> Result<toml_edit::Value> {
    Ok(match value {
        Value::String(text) => text.as_str().into(),
        Value::Bool(flag) => (*flag).into(),
        Value::Number(number) => match (number.as_i64(), number.as_f64()) {
            (Some(integer), _) => integer.into(),
            (None, Some(float)) => float.into(),
            _ => bail!("{path}: the number {number} is out of range"),
        },
        Value::Array(items) => {
            let mut array = Array::new();
            for item in items {
                array.push(toml_value(item, path)?);
            }
            array.into()
        }
        Value::Object(_) | Value::Null => {
            bail!("{path}: expected a text, a number, true or false, or a list")
        }
    })
}

/// The table at `path` below `root`, made if it is not there.
fn table_at<'a>(root: &'a mut Table, path: &[&str]) -> Result<&'a mut Table> {
    let mut table = root;
    for part in path {
        if !table.contains_key(part) {
            table.insert(part, Item::Table(Table::new()));
        }
        table = table[part]
            .as_table_mut()
            .with_context(|| format!("`{part}` in the config file is not a section"))?;
    }
    Ok(table)
}

/// A model's settings as a section of the file.
fn model_table(model: &ModelConfig) -> Result<Table> {
    let text = toml::to_string(model).context("writing the model's settings")?;
    let document: DocumentMut = text.parse().context("writing the model's settings")?;
    Ok(document.as_table().clone())
}

/// Applies `changes` to `file`. A file that is not there yet is started from
/// the standard one. Nothing is written unless the result loads and passes
/// the same checks as at start-up.
pub fn apply(file: &Path, changes: &Changes) -> Result<()> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Config::template(Preset::Anthropic),
        Err(error) => return Err(error).with_context(|| format!("reading {}", file.display())),
    };
    let mut document: DocumentMut =
        text.parse().with_context(|| format!("{} is not valid TOML", file.display()))?;

    if let Some(preset) = changes.model_preset {
        document.insert("model", Item::Table(model_table(&preset.model_config())?));
    }
    if let Some(preset) = changes.commander_preset {
        let models = table_at(document.as_table_mut(), &["models"])?;
        models.insert("commander", Item::Table(model_table(&preset.model_config())?));
    }
    if let Some(preset) = changes.pointer_preset {
        let models = table_at(document.as_table_mut(), &["models"])?;
        models.insert("pointer", Item::Table(model_table(&preset.model_config())?));
    }
    for (path, value) in &changes.set {
        let parts: Vec<&str> = path.split('.').collect();
        let Some((name, sections)) = parts.split_last().filter(|(name, _)| !name.is_empty()) else {
            bail!("{path:?} is not a setting");
        };
        if value.is_null() {
            // Only where the path leads somewhere: removing must not create.
            let mut table = Some(document.as_table_mut());
            for part in sections {
                table = table.and_then(|table| table.get_mut(part)).and_then(Item::as_table_mut);
            }
            if let Some(table) = table {
                table.remove(name);
            }
            continue;
        }
        let table = table_at(document.as_table_mut(), sections)?;
        let mut new = toml_value(value, path)?;
        // A setting that is already there is changed in place, so that the
        // comments above it and after it stay.
        match table.get_mut(name).and_then(Item::as_value_mut) {
            Some(existing) => {
                *new.decor_mut() = existing.decor().clone();
                *existing = new;
            }
            None => {
                table.insert(name, Item::Value(new));
            }
        }
    }

    let written = document.to_string();
    let config: Config =
        toml::from_str(&written).context("that change would leave a config file that does not load")?;
    config.validate().context("that change would leave a config that cannot be used")?;
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    std::fs::write(file, written).with_context(|| format!("writing {}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(pairs: &[(&str, Value)]) -> Changes {
        Changes {
            set: pairs.iter().map(|(path, value)| (path.to_string(), value.clone())).collect(),
            ..Changes::default()
        }
    }

    #[test]
    fn a_change_keeps_the_rest_of_the_file_and_its_comments() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("clawdive/config.toml");
        // No file yet: the standard one is the starting point.
        apply(&file, &set(&[("agent.confirm", json!("always")), ("app.shortcut", json!("cmd+shift+space"))]))
            .unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("# \"always\": ask before every action."), "{text}");
        let config = Config::load(&file).unwrap();
        assert_eq!(config.agent.confirm, crate::config::Confirm::Always);
        assert_eq!(config.app.shortcut, "cmd+shift+space");
        assert_eq!(config.model.model, "claude-opus-5-5");

        // Several kinds of value, a new section, and a removal.
        apply(
            &file,
            &set(&[
                ("privacy.redact", json!(false)),
                ("privacy.patterns", json!(["ACC-\\d+"])),
                ("approval.timeout_secs", json!(120)),
                ("approval.ask", json!("both")),
                ("approval.ntfy.topic", json!("clawdive-0123456789abcdef0123456789abcdef")),
                ("agent.confirm", Value::Null),
            ]),
        )
        .unwrap();
        let config = Config::load(&file).unwrap();
        assert!(!config.privacy.redact);
        assert_eq!(config.privacy.patterns, vec!["ACC-\\d+"]);
        assert_eq!(config.approval.timeout_secs, 120);
        assert_eq!(config.approval.ntfy.topic, "clawdive-0123456789abcdef0123456789abcdef");
        // Removed, so the default applies again.
        assert_eq!(config.agent.confirm, crate::config::Confirm::Risky);
        // Removing what is not there is not an error and creates nothing.
        apply(&file, &set(&[("nowhere.at.all", Value::Null)])).unwrap();
    }

    #[test]
    fn a_change_that_would_break_the_config_is_refused_and_nothing_is_written() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("config.toml");
        apply(&file, &Changes::default()).unwrap();
        let before = std::fs::read_to_string(&file).unwrap();
        for bad in [
            set(&[("agent.confirm", json!("sometimes"))]),
            set(&[("agent.no_such_setting", json!(true))]),
            set(&[("app.shortcut", json!("c"))]),
            set(&[("approval.ask", json!("remote"))]),
            set(&[("privacy.patterns", json!(["("]))]),
            set(&[("model.model", json!(""))]),
            set(&[("agent.max_steps", json!({"a": 1}))]),
            set(&[("", json!(1))]),
        ] {
            assert!(apply(&file, &bad).is_err(), "{bad:?}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
        }
    }

    #[test]
    fn a_model_is_chosen_by_preset_and_a_commander_can_be_added_and_removed() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("config.toml");
        // A preset without a model of its own needs one named with it.
        let openai = Changes { model_preset: preset("openai"), ..Changes::default() };
        assert!(apply(&file, &openai).is_err());
        let openai =
            Changes { model_preset: preset("openai"), ..set(&[("model.model", json!("gpt-6-luna"))]) };
        apply(&file, &openai).unwrap();
        let config = Config::load(&file).unwrap();
        assert_eq!(config.model.base_url, "https://api.openai.com/v1");
        assert_eq!(config.model.model, "gpt-6-luna");
        assert_eq!(config.model.max_tokens_param, "max_completion_tokens");

        let commander = Changes {
            commander_preset: preset("anthropic"),
            ..set(&[("models.commander.model", json!("claude-haiku-5-5"))])
        };
        apply(&file, &commander).unwrap();
        let config = Config::load(&file).unwrap();
        let chosen = config.models.commander.unwrap();
        assert_eq!(
            (chosen.model.as_str(), chosen.base_url.as_str()),
            ("claude-haiku-5-5", "https://api.anthropic.com")
        );

        let described = describe(&file);
        assert_eq!(described["model_preset"], "openai");
        assert_eq!(described["commander_preset"], "anthropic");
        assert_eq!(described["problem"], Value::Null);
        assert_eq!(described["config"]["models"]["commander"]["model"], "claude-haiku-5-5");
        assert_eq!(described["presets"].as_array().unwrap().len(), 7);

        // A model that finds positions, with a coordinate system of its own.
        let pointer = Changes {
            pointer_preset: preset("openrouter"),
            ..set(&[
                ("models.pointer.model", json!("qwen/qwen3-vl-30b-a3b-instruct")),
                ("models.pointer.coordinates", json!("normalized_1000")),
            ])
        };
        apply(&file, &pointer).unwrap();
        let chosen = Config::load(&file).unwrap().models.pointer.unwrap();
        assert_eq!(chosen.model, "qwen/qwen3-vl-30b-a3b-instruct");
        assert_eq!(chosen.base_url, "https://openrouter.ai/api/v1");
        assert_eq!(describe(&file)["pointer_preset"], "openrouter");
        assert_eq!(describe(&file)["config"]["models"]["pointer"]["coordinates"], "normalized_1000");
        apply(&file, &set(&[("models.pointer", Value::Null)])).unwrap();
        assert!(Config::load(&file).unwrap().models.pointer.is_none());
        assert_eq!(describe(&file)["pointer_preset"], Value::Null);

        apply(&file, &set(&[("models.commander", Value::Null)])).unwrap();
        assert!(Config::load(&file).unwrap().models.commander.is_none());
        assert_eq!(describe(&file)["commander_preset"], Value::Null);
        assert!(preset("nope").is_none());
    }

    #[test]
    fn a_missing_or_broken_file_is_described_not_refused() {
        let directory = tempfile::tempdir().unwrap();
        let missing = describe(&directory.path().join("none.toml"));
        assert_eq!(missing["exists"], false);
        assert_eq!(missing["problem"], "there is no config file yet");
        assert_eq!(missing["config"]["app"]["shortcut"], "ctrl+alt+c");

        let broken = directory.path().join("broken.toml");
        std::fs::write(&broken, "[agent]\nconfirm = \"sometimes\"\n").unwrap();
        let described = describe(&broken);
        assert!(described["problem"].as_str().unwrap().contains("parsing config file"), "{described}");
    }
}
