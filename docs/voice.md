# Saying the task instead of typing it

In the Mac app, a second shortcut (Control-Option-V, `[app] voice_shortcut`) opens the task window listening. Say the task. The recording ends when you pause, or when you press Return; a line under the field shows the step it is at. Then look at what was understood, correct it if needed, and press Return. Nothing runs before that Return.

What turns your speech into text is a job of its own, set under `[voice]`:

```toml
[voice]
engine = "apple"        # or "model"
language = ""           # such as "de-CH"; empty for the Mac's language
on_device_only = true
```

- **`apple`** uses macOS's own speech recognition, and the words appear as you speak. With `on_device_only` the recognition happens on the Mac or not at all: for a language macOS cannot recognise on the device it would send the recording to Apple, and ClawDive refuses instead and says so. It works only while Dictation or Siri is switched on (System Settings > Keyboard > Dictation): with both off, macOS recognises no speech for any app, and it does not offer to switch them on when ClawDive asks for speech recognition. The app says so when that is the reason.
- **`model`** needs neither Siri nor Dictation. It records until you pause or press Return and sends the recording to the transcription model under `[models.voice]`: any service with OpenAI's `audio/transcriptions` endpoint, which includes OpenRouter and the usual local speech servers. The text then appears for you to check, and Return runs it.

```toml
[models.voice]
provider = "openai"
base_url = "https://openrouter.ai/api/v1"
model = "openai/gpt-4o-mini-transcribe"
api_key_env = "OPENROUTER_API_KEY"
```

A voice model can also run on the Mac itself. Ollama serves the same endpoint, and then nothing you say leaves the machine and no key is needed:

```toml
[models.voice]
provider = "openai"
base_url = "http://localhost:11434/v1"
model = "lfm3-audio:2b"
api_key_env = ""
```

In the Mac app this is set under Settings > Models, with the other models: switch on "Use a voice model for spoken tasks", then choose Ollama, OpenRouter or OpenAI, or type another server's address. Fetch the model once with `ollama pull lfm3-audio:2b` (1.7 GB). `gemma4:e2b` (4.6 GB), the model Ollama's own documentation uses for this, works as well.

`clawdive transcribe recording.wav` does the same from the command line and prints the text.

Tried against the live OpenRouter service with a synthesised sentence: `openai/gpt-4o-mini-transcribe`, `mistralai/voxtral-mini-transcribe` and `openai/whisper-large-v3-turbo` each returned it correctly in 0.5 to 1.1 seconds. The two local models were tried through Ollama 0.40.25 on four processor cores without a graphics chip, with three synthesised sentences, one of them German: `lfm3-audio:2b` took about 1 second for a 4-second sentence and 3 to 4 seconds for sentences of 8 and 11 seconds, `gemma4:e2b` between 1 and 10 seconds. Both wrote the sentences down correctly apart from product names ("Connie proofs" for Kani, "Claw Haiku" for Claude Haiku), and `lfm3-audio:2b` added the punctuation more reliably. On an M2 MacBook Air, `lfm3-audio:2b` wrote down a five-second sentence in about 0.6 seconds, in English and in German, and needed 5 seconds the first time, while Ollama loaded the model. That is one synthetic voice, not a measure of how well either understands you. All of it was speech from a synthesiser, none from a microphone. The recording and macOS's recognition in the app have not run on a real Mac yet. ClawDive does not speak its answers.
