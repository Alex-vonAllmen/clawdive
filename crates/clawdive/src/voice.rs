//! Turning a dictated task into text with a model.
//!
//! The Mac app records what the user says. With `engine = "apple"` under
//! `[voice]` macOS turns it into text itself, and nothing here is used.
//! With `engine = "model"` the recording goes to the transcription model
//! under `[models.voice]`, which is this module's job: one request in the
//! form OpenAI's `audio/transcriptions` endpoint takes, which OpenRouter
//! and the usual local speech servers accept as well.
//!
//! Voice is a job of its own, with a model of its own: a transcription
//! model is not the model that looks at the screen, and need not come
//! from the same place.

use crate::config::{Config, ModelConfig, VoiceEngine};
use crate::llm::http::{join_url, key_from_env, JsonClient};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

/// The largest recording that is sent: the limit of the common services.
pub const MAX_AUDIO_BYTES: usize = 25 * 1024 * 1024;

/// The media type of a recording, from its file name.
pub fn media_type(file_name: &str) -> Option<&'static str> {
    let extension = Path::new(file_name).extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "wav" => "audio/wav",
        "m4a" | "mp4" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "ogg" | "oga" => "audio/ogg",
        "webm" => "audio/webm",
        _ => return None,
    })
}

/// The language as a transcription service wants it: the two or three
/// letters at the start of a locale such as `de-CH`. `None` for an empty
/// setting, which leaves the service to recognise the language.
pub fn language_code(language: &str) -> Option<String> {
    let primary = language.trim().split(['-', '_']).next()?.to_ascii_lowercase();
    (!primary.is_empty()).then_some(primary)
}

/// A form with a file in it, as `multipart/form-data`.
struct Form {
    boundary: String,
    body: Vec<u8>,
}

impl Form {
    fn new() -> Result<Form> {
        let mut random = [0u8; 16];
        getrandom::getrandom(&mut random).map_err(|error| anyhow!("no random numbers: {error}"))?;
        let boundary: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(Form { boundary: format!("clawdive-{boundary}"), body: Vec::new() })
    }

    fn text(&mut self, name: &str, value: &str) {
        self.body.extend_from_slice(
            format!(
                "--{}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n",
                self.boundary
            )
            .as_bytes(),
        );
    }

    fn file(&mut self, name: &str, file_name: &str, media_type: &str, bytes: &[u8]) {
        self.body.extend_from_slice(
            format!(
                "--{}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{file_name}\"\r\n\
                 Content-Type: {media_type}\r\n\r\n",
                self.boundary
            )
            .as_bytes(),
        );
        self.body.extend_from_slice(bytes);
        self.body.extend_from_slice(b"\r\n");
    }

    fn finish(mut self) -> (String, Vec<u8>) {
        self.body.extend_from_slice(format!("--{}--\r\n", self.boundary).as_bytes());
        (format!("multipart/form-data; boundary={}", self.boundary), self.body)
    }
}

/// The transcription model the configuration names, if voice is set to use
/// one.
pub fn model(config: &Config) -> Result<&ModelConfig> {
    if config.voice.engine != VoiceEngine::Model {
        bail!(
            "voice is set to macOS's own speech recognition (engine = \"apple\" under [voice]), which the \
             Mac app does by itself. To transcribe with a model, set engine = \"model\" and add [models.voice]"
        );
    }
    config.models.voice.as_ref().context("engine = \"model\" under [voice] needs a [models.voice] section")
}

/// Sends a recording to the transcription model and returns what was said.
///
/// `file_name` only tells the service what kind of audio it is. The
/// recording leaves this machine for wherever `[models.voice]` points.
pub fn transcribe(config: &Config, audio: &[u8], file_name: &str) -> Result<String> {
    let model = model(config)?;
    if audio.is_empty() {
        bail!("the recording is empty");
    }
    if audio.len() > MAX_AUDIO_BYTES {
        bail!("the recording is {} MB; at most 25 MB can be sent", audio.len() / (1024 * 1024));
    }
    let media_type = media_type(file_name).with_context(|| {
        format!("{file_name:?} is not a kind of audio that can be sent (wav, m4a, mp3, flac, ogg, webm)")
    })?;
    // Only the kind of file is passed on, not what the user called it.
    let extension = Path::new(file_name).extension().and_then(|e| e.to_str()).unwrap_or("wav");

    let mut form = Form::new()?;
    form.text("model", &model.model);
    form.text("response_format", "json");
    if let Some(language) = language_code(&config.voice.language) {
        form.text("language", &language);
    }
    form.file("file", &format!("speech.{}", extension.to_ascii_lowercase()), media_type, audio);
    let (content_type, body) = form.finish();

    let mut headers = Vec::new();
    if !model.api_key_env.is_empty() {
        let key = key_from_env(&model.api_key_env).with_context(|| {
            format!("the transcription model needs the key {}, which was not found", model.api_key_env)
        })?;
        headers.push(("authorization".to_string(), format!("Bearer {key}")));
    }
    let client =
        JsonClient::new(Duration::from_secs(model.timeout_secs)).map_err(|error| anyhow!("{error}"))?;
    let url = join_url(&model.base_url, "audio/transcriptions");
    let reply = client
        .post_bytes(&url, &headers, &content_type, &body)
        .map_err(|error| anyhow!("the transcription model did not answer: {error}"))?;
    let text = reply
        .get("text")
        .and_then(Value::as_str)
        .with_context(|| format!("the transcription model's reply has no \"text\": {reply}"))?;
    Ok(text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_of_audio_and_languages() {
        assert_eq!(media_type("speech.wav"), Some("audio/wav"));
        assert_eq!(media_type("/tmp/Recording 1.M4A"), Some("audio/mp4"));
        assert_eq!(media_type("a.mp3"), Some("audio/mpeg"));
        assert_eq!(media_type("notes.txt"), None);
        assert_eq!(media_type("noextension"), None);
        assert_eq!(language_code("de-CH").as_deref(), Some("de"));
        assert_eq!(language_code("en_US").as_deref(), Some("en"));
        assert_eq!(language_code(" FR ").as_deref(), Some("fr"));
        assert_eq!(language_code(""), None);
    }

    #[test]
    fn a_form_carries_its_fields_and_the_file_untouched() {
        let mut form = Form::new().unwrap();
        form.text("model", "whisper-1");
        form.file("file", "speech.wav", "audio/wav", &[0, 159, 146, 150, 13, 10, 45, 45]);
        let (content_type, body) = form.finish();
        let boundary = content_type.strip_prefix("multipart/form-data; boundary=").unwrap();
        assert!(boundary.starts_with("clawdive-") && boundary.len() == 41);
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nwhisper-1\r\n--{boundary}\r\n"
        )));
        assert!(text.contains("name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n"));
        assert!(text.ends_with(&format!("\r\n--{boundary}--\r\n")));
        // The bytes of the recording are in it as they were.
        let needle = [0u8, 159, 146, 150, 13, 10, 45, 45];
        assert!(body.windows(needle.len()).any(|window| window == needle));
        // Two forms do not share a boundary.
        assert_ne!(Form::new().unwrap().boundary, Form::new().unwrap().boundary);
    }

    #[test]
    fn without_a_voice_model_there_is_nothing_to_send_to() {
        let config = Config::default();
        let error = transcribe(&config, b"RIFF", "speech.wav").unwrap_err().to_string();
        assert!(error.contains("engine = \"apple\""), "{error}");
        let mut config = Config::default();
        config.voice.engine = VoiceEngine::Model;
        let error = transcribe(&config, b"RIFF", "speech.wav").unwrap_err().to_string();
        assert!(error.contains("[models.voice]"), "{error}");
    }
}
