# Roadmap

Where ClawDive is going, where it stands, and what is open. Last updated 18 December 2026.

## End state

A desktop agent for macOS that feels immediate and works with any model.

- **Latency decides whether this works.** Each action should follow the last without a noticeable wait. This is the main criterion; the rest serves it.
- **Two ways in, both on a keyboard shortcut.** Dictate the task by voice, or type it into a small window that appears over whatever you are doing, like Spotlight.
- **Streaming audio and video** between the Mac and the model, in place of one screenshot per request.
- **Any model.** Hosted or local, including OpenRouter and Ollama.
- **Two pointer modes.** A separate agent pointer that leaves the Mac's own pointer free while the agent works, and the current mode in which the agent drives the real pointer. The user picks.
- **Safe by construction.** Consequential actions need approval, and the rules that enforce that are machine-checked.
- **Cost in view.** Every task shows what it used and what it cost.

## Where it stands

ClawDive today is a command-line tool that works one step at a time: screenshot, one model call, one action.

What has been confirmed, and how:

| Area | Status |
|---|---|
| Runs on a real Mac | Yes, on one MacBook Air: app launch, shortcuts, clicks, paste typing with non-ASCII text, approval dialog |
| Claude on the Anthropic API | Used for all hands-on runs (Claude Opus 5.5) |
| OpenRouter | Four models completed a short task against the live service, with the mock desktop |
| Ollama | One local model completed a short task against a live server, with the mock desktop |
| Safety gate, coordinate mapping, step budget, action sequences | 13 Kani proofs |
| Everything else | 165 tests on Linux and macOS in CI |

The one full measurement so far, a ten-step task in Notes with Claude Opus 5.5:

| | Seconds | Share |
|---|---|---|
| Model replies (10 calls, 2.2 s average) | 21.8 | 64% |
| Pauses after actions (fixed 0.7 s each) | 6.3 | 18% |
| Screenshots | 3.4 | 10% |
| Actions | 2.5 | 7% |
| **Total** | **34.1** | |

It cost about $0.15 at list prices. A prompt problem, since fixed, made that task take ten steps where five would do, so treat the totals as an upper bound and the shares as the useful part.

## Next: three things to borrow from OpenDive

[OpenDive](https://github.com/zicojiao/opendive) is an MIT-licensed Mac agent built on Gemini Live. Three of its design choices address ClawDive's weakest points. They are listed in the order they should be done.

### 1. Several actions per model call

**Status: built, not yet measured on a real Mac.**

The model may now send up to eight actions in one call. They run in order on the one screenshot the model saw, under rules that are machine-checked for every possible sequence:

- every action passes the approval gate on its own;
- an action aimed at a screen position only runs if nothing before it in the sequence could have changed the screen;
- `done` and `ask` only run alone, so the model sees the result of its actions before reporting;
- a failed or declined action stops the rest, and the model is told which actions ran.

Three real models used it as intended in a test against the live OpenRouter service with the mock desktop: Claude Opus 5.5 sent "open the app, new note, type the text" as one call.

**Still open.**

- The effect on time and cost for a real task has not been measured. The Notes task that took ten calls should now take two or three.
- Each action in a sequence is still followed by the fixed 0.7 s pause. Whether shorter gaps are safe on a real Mac is unknown, and is what item 2 replaces.
- `open_app` now waits until the app is in front before the next action runs. That wait has not run on a real Mac.

### 2. Screen-settle detection

**Why.** The fixed 0.7 s pause after every action is 18% of the time, and it is wrong in both directions: too long after a key press, too short for a page load.

**Shape.** After an action, capture frames until two in a row match, up to a ceiling, then send the last one. This needs screen capture that is cheap to repeat, which means capturing in-process (ScreenCaptureKit) instead of launching `screencapture` each time. That change also cuts the 10% spent on screenshots.

**Open questions.** How to compare frames cheaply, and what to do with screens that never settle (video, animations, a blinking cursor).

### 3. Accessibility-label check on clicks

**Why.** This is ClawDive's main safety gap. Approval is triggered by shortcuts, typed text and the model's own flag. A click on a Send or Delete button that the model does not flag goes through unasked.

**Shape.** Before a click, read the accessibility label of the control under the pointer. If it starts with a word such as Send, Delete, Pay or Submit, require approval, whatever the model said.

**Open questions.**

- The label lookup is an operating-system call and cannot live in the I/O-free core. The decision that uses the label can, and should be covered by the proofs.
- Custom-drawn controls have no label, and labels are in the user's language. The check narrows the gap; it does not close it.

## Open

### Latency, beyond the three items above

- Replies are not streamed. Acting on a tool call as soon as it arrives would hide part of the model's time.
- Every screenshot still in the conversation is uploaded again on each step (1.1 MB by step ten in the measured run). A persistent session, or the provider's own conversation storage where it exists, would avoid that.
- Faster models and lower reasoning effort are available now through configuration but have not been compared on real tasks. On a synthetic test, Claude Haiku 5.5 replied in about 1.5 s at roughly a thirtieth of the cost per step of Opus 5.5. Its accuracy on real screens is unmeasured.

### The app: shortcut, text window, voice

Not started. It needs a proper Mac app in place of a terminal command: a menu-bar process, a global shortcut, a floating text window, microphone capture and its own permission grants, plus signing so those grants survive updates. The current engine can sit underneath it unchanged.

### A separate agent pointer

Not started. Today the agent moves the Mac's real pointer, so the user cannot use the mouse while it works.

OpenDive shows the other way: mouse events are posted straight to the target app's process and window, the real pointer stays where it is, and a drawn arrow shows where the agent is acting. Both modes are wanted, because the separate pointer has limits:

- It relies on an undocumented event field and a private macOS function. OpenDive looks the function up at run time and turns the mode off if it is missing. An OS update can break it.
- It only reaches visible windows of the app in front.
- Apps that read the hardware pointer's position ignore such events and need the real-pointer mode.

It also needs an overlay window to draw the agent's arrow, which is user-interface code and belongs with the app described above.

### Open decision: the language of the end state

ClawDive is written in Rust. The owner's view is that Rattle or Swift would suit the end state better. The facts as they stand:

- **Rattle cannot build a Mac program today.** Its README says it compiles only to x86-64 Linux without glibc, lists other targets as an open question, and describes itself as an unmaintained research preview that should not be used for deployment. Its purpose is verifying programs down to machine code. That purpose fits `clawdive-core` well, which is small, pure and already Rust-shaped, but a Rattle build of it could not ship inside a Mac app.
- **Swift is the natural language for the Mac-facing half.** The shortcut, the text window, voice capture, the agent pointer's overlay, in-process screen capture and accessibility labels are all Apple frameworks that are simplest to use from Swift.
- **Rust is where the checked and tested half lives.** The approval gate and batching rules are proved with Kani, for which Swift has no counterpart, and the model adapters are tested against live services.

Options:

1. **Swift app on top of the Rust engine.** The app owns everything the user sees and every OS call; the engine keeps the gate, the batching rules, the model adapters and the proofs. They talk over a small interface. This keeps what is verified and tested.
2. **All Swift.** One language and one build, at the price of the proofs and a rewrite of the tested engine. OpenDive is already an MIT-licensed Swift agent of this shape, so adding model choice there would be less work than rewriting ClawDive.
3. **Rattle for the core, later.** Worth revisiting only if Rattle gains an Apple Silicon macOS target.

Undecided.

### Streaming audio and video

Not started, and it conflicts with "any model": only providers with a real-time interface can do it, so it would be one path among several, not a replacement.

- No real-time audio or video interface for Claude was found in the API reference consulted for this project.
- What OpenAI and Google currently offer has not been checked first-hand.
- A comment in OpenDive's source reports that sending frames as live video performed worse on Gemini Live than sending a screenshot after each batch. We have not verified this. If it holds, a persistent session with batching may deliver most of the benefit without video.

### Local models

- The one local model tested (`qwen3-vl:2b`) wrote 1,000 to 6,600 tokens of reasoning per step, and none of four request settings turned that off through Ollama's OpenAI-compatible endpoint. At that volume a step takes minutes even on fast hardware.
- Ollama's own API has a switch for reasoning. Using it means a third model adapter.
- No local model has been tried on a real screen, so accuracy is unknown.

### Not yet tried on a real Mac

- Drag and scroll.
- More than one display.
- Keyboard layouts other than the one on the test machine.
- Approval prompts in the terminal (`--confirm-ui terminal`).
- Whether the clipboard's previous text is restored after paste typing.

### Safety

- Clicks on consequential buttons are not caught unless the model flags them (item 3 above).
- Text containing a line break always asks for approval, because a line break submits when typed key by key. With paste typing it does not submit, so that prompt is stricter than it needs to be.
- Prompt injection from on-screen content is mitigated by the prompt and the approval gate, not prevented.

### Cost reporting

- Built-in prices for Claude models are a snapshot dated 3 November 2026 and will go stale.
- For OpenAI-compatible servers, tokens written to a prompt cache are not shown separately. The cost itself is still right where the server reports it, as OpenRouter does.

### Housekeeping

- The repository's description on GitHub is not set.
- The names `clawdive` and `clawdive-core` are free on crates.io but nothing is published there.
