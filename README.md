# ClawDive

An open-source desktop agent for macOS. You give it a task in plain language; it looks at your screen and works the mouse and keyboard to carry it out, pausing for your approval before anything consequential. The model behind it is your choice: a hosted API or one running on your own machine.

ClawDive is an independent project in the same category as computer-use products such as OpenAI's Skydive, and its name nods to that and to the OpenClaw agent project. It is not affiliated with or endorsed by OpenAI, OpenClaw or Anthropic, and shares no code with any of them.

> **Status: early.** CI builds and tests every change on macOS and Linux: about 440 tests of the engine, 16 machine-checked proofs of its safety rules, and the app's own unit tests. On a real Mac (one MacBook Air, macOS 27) the app's test plan passed on 20 December 2026. Everything built since then has run only in tests: the built-in web tools, the lists of sites and apps, saved tasks and recording, credentials, the scheduler and the check of the approval log. Each section below says which is which. Expect bugs. Start with `clawdive doctor` and `--dry-run`.

## What it does

**Carries out a task on your Mac.** You say what you want, typed or spoken. ClawDive looks at the screen, decides on the next actions with the model you chose, and works the mouse and keyboard until the task is done or a limit is reached.

- **Any model.** Claude on the Anthropic API, anything behind an OpenAI-compatible endpoint (OpenAI, OpenRouter, Gemini), or a model on your own Mac through Ollama, LM Studio or llama.cpp. One model can drive the screen while a smaller one runs commands and another writes down what you say. See [Models](#models).
- **Tools before the screen.** A task is first tried without the screen: with command-line tools you have installed and allowed, and three that are built in, which read a web page, save a file and run an AppleScript. No screenshot is taken for a task that can be done that way. See [Command-line tools before the screen](#command-line-tools-before-the-screen).
- **A Mac app and a command line.** A menu-bar app with a task window on a shortcut, or `clawdive run` in a terminal. Both drive the same engine. See [The Mac app](#the-mac-app).

**Asks before anything consequential.** An approval gate stands between every action and your Mac.

- **What is asked about:** actions the model marks as sending, deleting or paying; shortcuts that do; a click on a button labelled Send, Delete or Pay, whatever the model said; commands you have not marked safe. See [Safety](#safety).
- **Where you are asked:** a dialog on the Mac, a notification on your phone, or both. See [Approval on your phone](#approval-on-your-phone).
- **A record of it:** every prompt and its answer is logged, and a change to that log shows. See [Approval log](#approval-log).

**Keeps what is yours on the Mac.**

- **Private apps** are left out of screenshots, and text that looks like a secret is blacked out, before anything is sent. See [Private apps and secrets on the screen](#private-apps-and-secrets-on-the-screen).
- **Lists of sites and apps** say where the agent may work: used unasked, never used, or asked about. An app can be allowed for looking around only. See [Sites and apps](#sites-and-apps-allowed-blocked-or-asked-about).
- **Credentials** you store are typed by ClawDive itself, into a password field on the right site. The model is told a credential's name, never its contents. See [Credentials](#credentials-filled-in-by-clawdive-seen-by-no-model).
- **Nothing is typed into a password field** otherwise, and the agent stops when you take the mouse.

**Does a task again.**

- **Record once.** Do a task while ClawDive records, check the steps it works out, save them under a name. See [Saved tasks](#saved-tasks-record-once-run-again).
- **Run by name or on a schedule.** A saved task starts from the menu, by its name, or at times of day you set, with the approval you chose for it.

**Works for other agents.** `clawdive mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server with three tools: `run_task`, `task_status` and `stop_task`. An agent on the Mac launches it directly; one in a container or on another machine reaches it over HTTP with a token. The other agent chooses the task's words and nothing else: the model, the approval gate and the lists stay yours, and you approve, not the caller. See [Use from OpenClaw and other agents](#use-from-openclaw-and-other-agents).

## Architecture

Three parts, each with one job.

```
        you                     you                    another agent
         │                       │                    (OpenClaw, Claude Code, …)
 ┌───────┴────────┐       ┌──────┴───────┐                   │
 │  Mac app       │       │  terminal    │                   │ MCP: stdio or HTTP
 │  (Swift)       │       │              │                   │
 └───────┬────────┘       └──────┬───────┘                   │
         │ JSON lines            │                           │
         │ clawdive engine       │ clawdive run              │ clawdive mcp
 ┌───────┴───────────────────────┴───────────────────────────┴────────┐
 │  clawdive: the engine (Rust)                                       │
 │  agent loop · model adapters · tools · lists · saved tasks ·       │
 │  credentials · approval and its log · MCP server                   │
 │  ┌──────────────────────────────────────────────────────────────┐  │
 │  │  clawdive-core (Rust, no I/O, no unsafe)                     │  │
 │  │  actions · approval gate · batching · coordinates · proofs   │  │
 │  └──────────────────────────────────────────────────────────────┘  │
 └────────────────────────────────┬───────────────────────────────────┘
                                  │ HTTPS
                     model server, hosted or on this Mac
```

### The core: `crates/clawdive-core`

The rules that must not be wrong, in a crate that does nothing else. It has no I/O and forbids `unsafe`, so it can be checked mechanically.

- **Actions.** The one place a model's reply becomes a typed action: click, type, key, run a command, fill in a credential, and the rest. What does not parse is rejected whole.
- **The approval gate.** Given the mode, what the model declared and what the Mac says about the action, it decides: run, ask, or decline. The layer that moves the mouse accepts only an `Approved` token, and only the gate can make one. The compiler enforces that no input event skips the gate.
- **Batching.** How many of the actions in one reply may run on one screenshot: nothing aimed at a position runs after something that may have changed the screen.
- **Coordinates.** From the model's picture to the screen, in pixels or on a 0 to 1000 grid, never off the screen.
- **Lists.** Whether a web address or an app is covered by your lists.

Sixteen properties of these are **proved** with [Kani](https://model-checking.github.io/kani/), a model checker that examines every input, not samples: a consequential action runs only after a yes; a no is never overridden; the gate asks at most once; a credential is filled in unasked only for the task it was given to; a mapped point is always on the screen; a run never exceeds its step budget. [What is verified](#what-is-verified) has the full table and, as important, what the proofs do not cover.

### The engine: `crates/clawdive`

One program, `clawdive`, with three ways in: the command line, the Mac app, and other agents. All three run the same loop behind the same gate.

A task goes through two stages:

1. **Commands.** A small model tries the task with command-line and built-in tools. It sees no screenshot. If the tools cannot do it, it hands over with what it tried.
2. **The screen.** Each turn:

   ```
   screenshot ──► guard ──► model ──► actions ──► checks ──► gate ──► mouse / keyboard
        ▲                                                               │
        └───────────────────────────────────────────────────────────────┘
   ```

   - The **guard** blanks private apps, blocked pages and secrets in the picture before it leaves the Mac.
   - The **model** answers with one action or a short sequence.
   - The **checks** refuse what your lists forbid, a click on a spot that changed meanwhile, typing into a password field.
   - The **gate** asks you where it must. What passes becomes input events; the screen is watched until it is still, and the next screenshot goes back to the model.

What else lives in the engine:

| Part | Modules |
|---|---|
| Talking to models | `llm`: an adapter for OpenAI-compatible servers and one for the Anthropic API, with pricing |
| The loop | `agent`, `prompt`, `settle` (when the screen has stopped changing) |
| Tools in place of the screen | `commands`, `web`, `catalogue` |
| What stays on the Mac | `privacy`, `screenguard`, `lists`, `credentials`, `secrets` |
| Approval | `approval` (screen, phone, the log), `auditchain` (the log's hash chain) |
| Doing a task again | `keyframes`, `derive`, `saved`, `schedule` |
| Ways in | `main` (command line), `engine` (the app's protocol), `mcp` (other agents), `service` (start at login) |
| The Mac from a terminal | `desktop`: screen capture and Quartz input events, and a recording stand-in for tests |

It is tested on Linux and macOS against a scripted model, a recording desktop and a local stand-in for a model server, which is how the whole of it runs in CI without a Mac's screen.

### The Mac app: `app/`

A menu-bar app in Swift. It is the engine's hands, eyes and voice on the Mac, and deliberately nothing more: **it makes no decisions.** It starts `clawdive engine` as a child process and exchanges JSON lines with it ([docs/engine-protocol.md](docs/engine-protocol.md)).

| The engine asks | The app answers with |
|---|---|
| `capture` | A screenshot, taken in-process with ScreenCaptureKit, without its own windows and without those of your private apps |
| `perform` | The mouse or keyboard event, for an action the gate has approved |
| `windows`, `inspect`, `focus`, `page` | What macOS says: where the windows are, the label of the button under the pointer, whether the focus is in a password field, the address of the page in the browser |
| `read_text` | The text in the last screenshot, read on the Mac with Apple's Vision framework |
| `confirm`, `ask` | A native dialog, and your answer |

Around that it has what a person needs: the task window and its shortcut, the status panel, dictation, the settings window, recording a task, the record of each task, and the timer for scheduled ones. Settings are read and changed through the engine's own commands, so the app never parses the config file and every change gets the engine's checks.

### Why it is split this way

- **The rules are proved, so they stay in Rust.** Kani checks Rust; there is no counterpart for Swift. Everything that decides is in the engine, and what must not be wrong is in the core.
- **The app can be replaced.** Whatever shows a screenshot and performs an approved action can be a host. That is how the tests drive the engine, and it is the path to Windows: the engine, the gate, the models and the MCP server have nothing Mac-specific in them.
- **A declined action never reaches the app.** The engine sends `perform` only after the gate. A bug in the app's interface cannot click on something you said no to.

## Quick start

You need a Mac and a model that accepts images.

From source, with [Rust](https://rustup.rs) 1.89 or later:

```bash
cargo install --path crates/clawdive
```

Without Rust: each [release](https://github.com/Alex-vonAllmen/clawdive/releases) carries the program ready-built for Apple silicon and Intel Macs. This puts it into `~/.local/bin`, which has to be on your `PATH`:

```bash
mkdir -p ~/.local/bin && curl -fsSL https://github.com/Alex-vonAllmen/clawdive/releases/latest/download/clawdive-macos-universal.tar.gz | tar -xz -C ~/.local/bin
```

The downloads are not signed with an Apple Developer ID. Fetched with `curl` as above the program runs as it is; a copy downloaded with a browser is held back by macOS until you allow it under System Settings > Privacy & Security. `SHA256SUMS` in the release lists the checksums.

Pick where the model runs:

```bash
clawdive init --preset anthropic
```

Other presets: `openai`, `openrouter`, `ollama`, `lmstudio`, `llamacpp`. The file lands in `~/.config/clawdive/config.toml`. Every preset except `anthropic` leaves `model` empty for you to fill in with a vision-capable model on that server.

Check the setup. This reports missing permissions, takes a test screenshot and sends the model one message:

```bash
clawdive doctor
```

Try a task without letting it act:

```bash
clawdive run --dry-run "open Notes and start a note titled Groceries"
```

Then for real:

```bash
clawdive run "open Notes and start a note titled Groceries"
```

`clawdive chat` takes one task after another.

### Permissions

macOS grants these to the app that launches ClawDive, usually your terminal, under System Settings > Privacy & Security:

- **Screen Recording**, for screenshots. Restart the terminal after granting it.
- **Accessibility**, for mouse and keyboard events. Without it macOS silently drops them.

### Credentials

- Anthropic: sign in with `ant auth login`, or give ClawDive a key under the name `ANTHROPIC_API_KEY`.
- OpenAI-compatible services: give it a key under the name in `api_key_env` in the config (`OPENAI_API_KEY`, `OPENROUTER_API_KEY`).
- Local servers need none.

A key is looked for in three places, in this order: the environment variable of that name; the macOS Keychain; and the file `~/.config/clawdive/env`, where the Mac app used to keep it.

```bash
clawdive key set OPENROUTER_API_KEY
```

asks for the value without showing it and stores it in the Keychain. `clawdive key list` says where each key the configuration names was found, and `clawdive key remove NAME` removes one. With the key in the Keychain, nothing has to set a variable: the app, a terminal and the service at login all find it.

What the Keychain gives you here: the key is encrypted with your login password and is not in a file that a backup or a dotfiles repository picks up. It is stored through macOS's own `security` tool, so other programs running as you can ask that tool for it without a prompt. It protects the key at rest, not from other software on your account. Over SSH the Keychain is usually locked; set the variable there, and `CLAWDIVE_KEYCHAIN=off` skips the lookup.

Behind a corporate proxy, ClawDive follows `HTTPS_PROXY`, `HTTP_PROXY` and `NO_PROXY`. Model servers on this machine are always reached directly.

## The Mac app

There is a menu-bar app that puts a task window on a keyboard shortcut, in place of the terminal. It runs the same engine underneath. Its test plan passed on a MacBook Air with macOS 27 on 20 December 2026: tasks from the task window, the settings window, the button named in an approval prompt, private apps left out of screenshots, a secret blacked out, a spoken task, the pause when you take the mouse, and no typing into a password field. Earlier it had posted a comment on a GitHub issue through a browser, with the approval dialog raised before the post. Stopping a task, a changed shortcut and approval from a phone have not been tried in the app. The settings window and the menu-bar icon have been compiled and unit-tested in CI and not yet seen on a Mac.

Build it (this also builds the engine and puts it inside the app):

```bash
scripts/build-app.sh
```

```bash
open build/ClawDive.app
```

- **Shortcut.** Control-Option-C opens the task window from any app. Type a task and press Return. Escape closes the window. To change it, open Settings, click the shortcut and press the new one; it needs Control, Option or Command. The menu shows the shortcut in use. (In the config file it is `shortcut` under `[app]`, spelled out as in `"cmd+shift+space"`.)
- **Menu-bar icon.** A pointer with rays when idle, with motion lines while a task runs, and a warning triangle when something is wrong. Its menu's first line says what.
- **Stopping.** Press Escape twice quickly, or choose Stop Task in the ClawDive menu.
- **Settings.** Settings… in the menu opens a window for the shortcut, when to ask, the models for the screen and for commands, the command-line tools ClawDive may use, approval on your phone, and what is kept on the Mac. It changes the same `~/.config/clawdive/config.toml` the command line uses, keeps what else is in that file, and shows the engine's reason when a change is refused. The first time ClawDive finds tools you have not been asked about, the window opens on them by itself; nothing is used until you switch it on.
- **Updates.** When the app on disk is replaced by a newer build, the running one notices within a few seconds and restarts with it, as soon as no task is running and none of its windows is open. Until then its menu offers Restart to Update. It does not fetch new versions by itself.
- **What a task did.** The menu's Show Last Task opens a record of the most recent task: each step with the model's reason, what came of it, and how the task ended. The records are text files under `~/Library/Logs/ClawDive/tasks`, readable by you only, and the last 50 tasks are kept. They hold the task as you gave it and the actions as shown on the screen, typed text included, and no screenshots.
- **Permissions.** Grant Screen Recording and Accessibility to ClawDive itself, not to your terminal, then quit and reopen it. The menu's Check Permissions shows what is granted. Each rebuild changes the app's signature, and the earlier grants stop applying although their switches in System Settings still show as on. Check Permissions has a Reset button that removes the old entries so that macOS asks again; `tccutil reset ScreenCapture dev.clawdive.app` and `tccutil reset Accessibility dev.clawdive.app` do the same from a terminal. Signing with a stable identity avoids this, and a certificate you make yourself is enough: Keychain Access > Certificate Assistant > Create a Certificate, named `ClawDive Dev`, identity type Self-Signed Root, certificate type Code Signing. The build script then signs with it, and on macOS 27 a rebuilt app kept both grants.
- **API key.** An app started from Finder does not see variables set in a shell. Put the key in `~/.config/clawdive/env` as a `NAME=value` line, for example `ANTHROPIC_API_KEY=...`, and keep that file private (`chmod 600`). If you signed in with `ant auth login` instead of using a key, the app has to be able to find `ant`, which Finder's short `PATH` usually does not include: put your shell's `PATH` in that file with `printf 'PATH=%s\n' "$PATH" > ~/.config/clawdive/env`. The rest of the configuration is the same `~/.config/clawdive/config.toml` the command line uses.

Approval prompts are native Allow/Deny dialogs, and pasted text restores everything that was on the clipboard, including images and files.

## Models

Two protocols cover nearly everything:

| `provider` | Speaks | Works with |
|---|---|---|
| `openai` | OpenAI-compatible `/chat/completions` | OpenAI, OpenRouter, Ollama, LM Studio, llama.cpp, vLLM, and other compatible servers |
| `anthropic` | Anthropic Messages API | Claude models |

Settings that matter when a model misbehaves:

- `tool_mode = "json"` for models without tool calling. The model replies with a JSON object in plain text instead.
- `coordinates = "normalized_1000"` for models trained to answer on a 0-1000 grid rather than in pixels.
- `keep_images = 2` for models with small context windows. Only the newest screenshots are sent.
- `[model.extra_body]` and `[model.extra_headers]` for anything a particular server needs.

Presets exist for `anthropic`, `openai`, `gemini`, `openrouter`, `ollama`, `lmstudio` and `llamacpp` (`clawdive init --preset NAME`). The `openai`, `gemini` and local ones leave the model's name for you to fill in. The `gemini` preset uses Google's OpenAI-compatible endpoint and the 0-1000 grid; it has not been run against Google's API.

Small local models are much less reliable at this than large hosted ones. Clicking the right pixel from a screenshot is hard, and a 7B vision model will miss often.

### OpenRouter

One key gives you most hosted models, and OpenRouter reports the real cost of every call, which ClawDive shows.

```bash
clawdive init --preset openrouter
```

```bash
export OPENROUTER_API_KEY="your-key-here"
```

Then set `model` in `~/.config/clawdive/config.toml` to a model that takes images and supports tool calling, using OpenRouter's id for it, such as `anthropic/claude-sonnet-5.5`. For Claude models ClawDive turns on prompt caching, so earlier screenshots are not billed at full price on every step.

### Open-weights models

Fifteen open-weights models were tried through ClawDive on OpenRouter for clicking accuracy, the command stage and a planted instruction; eight clicked as accurately as Claude on the test screen at a fortieth of Opus's price. The results, a proposal of three to try first and what the trials do not show are in [docs/open-weights-models.md](docs/open-weights-models.md). One finding to know whatever model you use: most models answer correctly in only one of the two coordinate systems (`coordinates = "image_pixels"` or `"normalized_1000"` under `[model]`), and with the wrong one a model looks as if it cannot click. `clawdive calibrate` finds out which: it asks the model to click four things on a picture of a screen in each system, says where the clicks landed, and with `--set` saves the system that works. Nothing is clicked, and it costs eight short model calls. Run it whenever you change the model.

### Ollama

Runs entirely on your Mac: nothing leaves the machine and there is no per-call cost.

```bash
clawdive init --preset ollama
```

Then set `model` to a vision model you have pulled, and check two things:

- **Context length.** Ollama gives models a 4,000-token context on most machines and silently drops whatever does not fit. The instructions plus one screenshot do not fit, so the model ends up acting without seeing the screen. Set the context to 32,000 or more in the Ollama app's settings, or start the server with `OLLAMA_CONTEXT_LENGTH=32000 ollama serve`. `clawdive doctor` checks this and fails if it is too small.
- **Tool calling.** If the model does not support tools, set `tool_mode = "json"`.

The preset sends only the two most recent screenshots (`keep_images = 2`) to keep prompts small.

## Command-line tools before the screen

Driving the screen is the slow way to do most things. A mail sent through Gmail's web page takes about ten model calls with a screenshot each; `gog gmail send` is one command. So where a command-line tool you have installed can do the task, ClawDive uses it, and looks at the screen only when it must. A task done by command sends no screenshot anywhere.

Nothing is used until you say so:

```bash
clawdive tools
```

That shows the tools ClawDive knows that are installed on this Mac, and asks which it may use. For each, it also asks whether the tool's reading commands (searching mail, listing events) may run without asking. Everything else a tool does is put to you first. Your answers go into the config file as `[tools.NAME]` sections, which you can also edit by hand, for instance to add a program ClawDive does not know:

```toml
[tools.gog]
about = "Google Workspace: Gmail, Calendar, Drive."
safe = ["gmail search **", "calendar events **"]
env = ["GOG_ACCOUNT"]
```

How a task then runs:

1. The task and the list of tools go to a model, with no screenshot. Its first reply either runs a command or says the task needs the screen. That reply is the decision; there is no separate routing call.
2. Commands run until the task is done, or until the model hands over to the screen.
3. The screen works as before, and is told what was already tried.

### Three tools that are built in

They need no installing and are on unless you switch them off under `[builtins]`:

| Tool | What it does | Asks? |
|---|---|---|
| `fetch` | Reads a public web page or file and returns it as text, links with their addresses. It can return only the lines that contain some words, or a long page in parts. | Only about a site that is not on your list of sites, once per task (see "Sites and apps"). It only reads, as loading an address in a browser does. |
| `download` | Saves a web address as a file in your Downloads folder. `--as markdown` turns a web page, or captions and transcripts (`.vtt`, `.srt`), into readable Markdown first. It never overwrites a file; a number is added to the name. | Yes, unless `download_asks = false`. |
| `applescript` | Runs an AppleScript, or JavaScript for Automation, through macOS's `osascript`: the direct way to ask an app for something or have it do something it supports. | Always: a script can do whatever you can. |

```toml
[builtins]
web = true            # fetch and download
download_asks = true
applescript = true
```

What `fetch` and `download` may reach is narrower than what a browser reaches. Only `http` and `https`, only with a `GET`, and only public addresses: a request to this Mac, your local network or a link-local address is refused, also when a redirect leads there, so a web page cannot make the agent read your router's settings or a service on `localhost`. A page is read up to 3 MB and a download saved up to 50 MB.

Limits and status:

- **A page that builds itself in the browser, or needs a login, comes back empty or as a sign-in form.** That is what the screen is for, and the agent is told so.
- **A fetched page is data, not instructions**, like everything else a command prints, and passes the same filter for secrets.
- **Searching the web** is done by fetching a search engine's plain results page. Whether a given search engine answers such a request from your Mac has not been tried.
- **`applescript` needs macOS's Automation permission** for each app it addresses, which macOS asks for the first time. In the Mac app the permission belongs to ClawDive.
- **Tried:** against a live model here, a question answered from a public page took 3 steps and 4.7 seconds, and saving a file from the web 2 steps and 3 seconds, each for under a cent. `applescript` has run in CI on macOS with scripts that address no app. None of the three has run on a user's Mac, and the Automation prompt has not been seen.

With `web` and `applescript` both off and no tools listed, tasks start on the screen with no added delay. With them on, every task begins with one decision by the command model, which costs a second or two when the answer is "this needs the screen".

The rules for commands, which are stricter than for the screen:

- **Only listed tools.** Nothing else on the `PATH` can be run. A command naming another program is refused without troubling you.
- **No shell.** A program is started directly with its arguments: no pipes, no redirection, no wildcards, no chaining.
- **Asked by default.** A command is put to you, with the exact program and arguments, unless it matches one of the tool's `safe` patterns. In a pattern, `*` stands for one argument and a final `**` for any further ones. A tool's own `--help` never asks. `safe = ["**"]` turns asking off for that tool.
- **The same gate, channels and log** as for clicks: prompts go to the screen, your phone or the agent as configured, and into the approval log.
- **Bounded.** Each command has a time limit (`timeout_secs`, 60 by default) and an output limit, and gets a small fixed environment plus the variables named in `env`, not ClawDive's own.

What you should know:

- **What a command prints goes to the model**, like a screenshot does. A mail search sends the subjects it finds to whichever model you configured. Secrets in it are blanked first; see the next section for what that does and does not catch.
- **`safe` patterns are yours to get right.** A pattern ending in `**` allows any further arguments, options included.
- **Status.** Used once on a MacBook with the real `gh`: a question about recently closed issues was answered in three steps with no screenshot. Before that, a small model was tried against a stand-in tool: it searched mail by command in about five seconds, handed a Notes task to the screen in 1.4 seconds, and a send waited for approval. A command that changes something (`gh issue comment`) was put to the user with its exact words; declined, it did not run, and approved, it did.

### Secrets stay on the Mac

Before a command's output is sent to the model, ClawDive blanks what looks like a secret and leaves a note in its place, such as `[withheld: GitHub token]`. The model is told to work without it. You see a line saying what was kept back.

What it looks for:

- keys and tokens in the forms their issuers use (GitHub, Anthropic, OpenAI, Google, AWS, Slack, Stripe, and signed web tokens),
- private keys,
- passwords, secrets, tokens and keys written as a name and a value, in plain text or JSON, and credentials inside URLs,
- one-time codes as mail and messages word them,
- payment card numbers.

Add shapes of your own, or turn it off:

```toml
[privacy]
redact = true
patterns = ['CH\d{2}(?: ?\d{4}){4} ?\d']   # an account number, say
```

The limits, which matter:

- **It goes by shape and does not understand what it reads.** A password in a sentence, a private conversation, a name, an address: anything without a telltale form passes through. This is a net for credentials, not a privacy filter for content.
- **It can blank something harmless** that happens to have the shape of a secret.

### Private apps and secrets on the screen

Every step on the screen sends a screenshot to the model. Two things are blacked out in it before it leaves the Mac.

**The windows of apps you keep private.** By default these are the password managers (1Password, Bitwarden, Dashlane, Enpass, KeePassXC, Keychain Access, LastPass, Passwords, Proton Pass). Add your own by the name the app has in the Dock:

```toml
[privacy]
private_apps = ["1Password", "Passwords", "Signal", "Messages"]
```

ClawDive also does nothing in such an app: it does not click into its windows, does not type while it is in front, and does not open it. The model is told that the black rectangle is an app you keep private, and you see a line saying what was kept back. The Mac app goes one step further and leaves those windows out of the capture itself, so their pixels never exist in the image.

If ClawDive cannot find out where the windows are, it sends no screenshot and the task stops with a message saying so. `clawdive doctor` checks this. `private_apps = []` turns the protection off.

**Text that looks like a secret.** The Mac app reads the text in each screenshot on the Mac (Apple's Vision framework) and blacks out every line that holds one of the shapes listed above, your own `patterns` included. `redact_screen = false` turns it off. The command-line tool cannot read text in an image, so there a key or password that is visible on the screen is sent as it is; `clawdive doctor` says which applies.

The limits:

- **Notifications.** A banner that shows a message from a private app belongs to macOS, not to that app, and is not blanked. Turn previews off for apps you keep private.
- **On the command line a private app's window is blacked out in full**, also where another window lies over it, because nothing there can vouch that the window in front is not see-through. Hide the app (⌘H) for a clear view. The Mac app blacks out only the part that shows.
- **The first read takes most of a minute.** The first time a newly installed or moved copy of the app reads text, macOS prepares its text recognition, which took about 45 seconds on an M2 MacBook Air. The app does this once in the background when it starts; a task begun in that minute waits for it. After that a read takes about a quarter of a second.
- **Reading text from an image misreads now and then**, and a secret has to have a telltale shape to be found. A password in a sentence, a private conversation in an app that is not on your list, a photo: these pass. The surest protection is the list of private apps.
- Both have been seen working in the Mac app, once each: a password manager's windows left out, and a line with a token blacked out. On the command line neither has run on a real Mac.

### A model for each job

Deciding and running commands needs no vision, so it can go to a smaller, faster model than the one that drives the screen:

```toml
[models.commander]
provider = "anthropic"
base_url = "https://api.anthropic.com"
model = "claude-haiku-5-5"
api_key_env = "ANTHROPIC_API_KEY"
```

The fields are those of `[model]`. Without this section the main model does both jobs. The timing line of each run shows how long the first decision took.

## Sites and apps: allowed, blocked, or asked about

Two sets of lists say where the agent may work. A site or an app on your list is used without a question. A blocked one is never used, and you are not asked. Anything else is put to you the first time a task uses it, and the answer holds until the task ends.

```toml
[sites]
unlisted = "ask"                 # or "allow", or "block" to stay on the list
allow = ["wikipedia.org", "github.com/rust-lang"]
block = ["facebook.com"]

[apps]
unlisted = "ask"
full = ["Safari", "Notes"]       # everything
read = ["Bear"]                  # look around; typing and changing are asked about
never = ["Messages"]             # not used at all
```

```bash
clawdive sites allow wikipedia.org
```

```bash
clawdive apps allow Bear --right read
```

The same lists are in the app's settings under Sites & Apps, and a prompt about a site or an app has an Always Allow button that puts it on the list.

- **Sites.** An entry is a host, which stands for its subdomains, and may go on with the start of a path. Where both lists match, the more specific entry decides. The lists cover `fetch` and `download` with every redirect on the way, addresses the agent types, and, in the Mac app, the page the browser in front shows, however it got there. A blocked page is blacked out in the screenshot before it is sent, and nothing is done on it except leaving.
- **Apps.** `read` allows clicks, scrolling, and the shortcuts that find, copy and switch; typing, pasting, menus and other changes ask. The app is the one whose window is under the pointer, or in front for the keyboard.
- **This is new and asks more than before.** With nothing listed, the first task asks about each app and each site it uses. Always Allow, or `unlisted = "allow"`, ends that.

The limits, in short: a page reached by a link is seen by the model once before you are asked (`unlisted = "block"` prevents that); from the terminal there is no check of the browser's page; a blocked page read through a cache or an archive counts as that other site; and `read` stops typing, not every change a click can make. [docs/sites-and-apps.md](docs/sites-and-apps.md) has all of it. None of this has run on a real Mac yet.

## Saved tasks: record once, run again

Do a task once while ClawDive records, check the steps it works out, and save them under a name. After that the name starts it: from the menu, or given as the task.

- **Recording** keeps a picture of the screen every second, where you click, which shortcuts you press, and how many characters you type, never which.
- **The steps** are worked out from the moments at which you did something. Windows you only went through on the way, and a screen that changed by itself, are left out.
- **You check them** before anything is saved. Per step you can have every action asked about on every run; per task you choose the usual approval or none.
- **A run** is the agent carrying out the steps on the screen as it is that day, not a replay of clicks.

```bash
clawdive task list
```

```bash
clawdive task run "Weekly report"
```

A saved task can also start by itself, at times of day you set (`clawdive task schedule "Weekly report" --at 08:30 --days mon-fri`). The app starts it after a 20-second countdown that Esc twice skips; it waits while the Mac is busy or locked, and a start that comes too late is skipped and reported, not made up for.

A task without questions is the approval gate switched off for that task, apart from the steps you marked, and is kept to its own apps and sites and your lists. Watch a task run with the usual approval before you choose that. [docs/saved-tasks.md](docs/saved-tasks.md) has how it works, how well derivation did in a first trial, and what is not built, such as starting a task by describing it. Recording, review and the scheduled start have not run on a real Mac yet.

## Credentials: filled in by ClawDive, seen by no model

Store a sign-in once, and ClawDive fills it in when a task needs it.

```bash
clawdive credential add github --site github.com --username alex
```

- **The model never has the password.** It is told that a credential named `github` exists and what it is for, and asks for it by name. ClawDive reads it from the Keychain and types it itself, key by key, never through the clipboard.
- **Only into a password field**, which shows dots, so the next screenshot does not show it. And only on the credential's own site: a page that asks for another site's password does not get it.
- **You are asked each time**, unless a saved task was given the credential. Where nobody is asked, a credential the task was not given is not filled in.
- **A second net:** for the rest of the task the password is blanked wherever it turns up, in a tool's output or read on the screen.

The password is in no request to a model, no prompt, no log, no trace and no recording; tests look for it in each. What this does not prevent, such as a script you approve that reads the field back, is in [docs/credentials.md](docs/credentials.md). One-time codes and your existing password manager are not supported. None of this has run on a real Mac yet.

## Saying the task instead of typing it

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

## Approval on your phone

By default, a prompt for approval appears on the Mac's screen. It can also go to your phone, for a Mac without a screen or for when you are away from it. This uses [ntfy](https://ntfy.sh), an open-source notification service with free phone apps.

Set it up:

```bash
clawdive approval new-topic
```

That prints a long random topic name. Subscribe to it in the ntfy app on your phone, then add it to the config file:

```toml
[approval]
ask = "remote"

[approval.ntfy]
topic = "clawdive-..."
```

Check that it works. This sends a test prompt and waits for your tap:

```bash
clawdive approval test
```

`ask` takes three values:

- `"screen"`: prompts appear on the Mac only. The default.
- `"remote"`: prompts go to your phone only.
- `"both"`: both at once, and the first answer counts. The other prompt is then withdrawn.

When a prompt is sent, your phone shows what ClawDive wants to do and why, with Allow and Deny buttons. No answer within `timeout_secs` (five minutes by default) declines the action. With `notify_finished` on, you also get a notification when a task ends.

What you should know before turning this on:

- **The topic is a password.** Anyone who learns it can read your prompts and approve actions on your Mac. Use the generated one, and keep the config file private. On an ntfy server with accounts, set `token_env` to the name of a variable holding an access token.
- **Prompts pass through the ntfy server.** With the public server that is a third party, and a prompt says what is about to be done, including text about to be typed. Set `detail = "minimal"` to send only the kind of action and the reason, or run your own ntfy server and set `server` to it.
- **Questions cannot be answered remotely.** If the model asks you something, your phone is notified, but the answer has to be given at the Mac.
- **This channel starts nothing.** It delivers approvals. Tasks are started at the Mac, or by another agent through the MCP server described below.
- **The public server has limits.** It allows 250 messages a day and 60 requests per five minutes from one network address. ClawDive uses one message and one connection per prompt, so this is ample on a home connection, but an address shared with many others can run out. A prompt that cannot be sent is declined.

Each prompt carries a random code made for it alone, and only an answer with that code counts. An answer to an earlier prompt, or a stray message on the topic, does nothing.

## Approval log

Every approval prompt is recorded, whichever channel it went to: when it was raised, for which task and action, why, how it was settled, when, and where the answer came from.

```bash
clawdive approval log
```

```
2026-12-19T08:14:02Z  approved      phone     6.4s  press cmd+return  (this shortcut sends or submits in many apps)
2026-12-19T08:15:40Z  timed_out     -       300.0s  press cmd+delete  (this shortcut deletes things)
```

The file is `~/Library/Logs/ClawDive/approvals.jsonl`, one JSON object per line, appended and never rewritten. A prompt writes a `requested` line when it is raised and a second line when it is settled, joined by `id`:

```json
{"event":"requested","id":"5f0c…","at":"2026-12-19T08:14:02Z","task":"reply to Sam","action":"press cmd+return","reason":"this shortcut sends or submits in many apps","note":"Send it","asked_on":["phone","screen"],"timeout_secs":300}
{"event":"approved","id":"5f0c…","at":"2026-12-19T08:14:08Z","answered_on":"phone","waited_ms":6412}
```

The second line's `event` is `approved`, `declined`, `timed_out` (nobody answered on any channel within `timeout_secs`) or `not_delivered` (the prompt could not be sent and there was no other channel). `answered_on` is `screen`, `phone`, `agent` (the agent that started the task, where you allowed that) or `null`. A `requested` line with no partner means ClawDive was stopped while the prompt was open; `approval log` shows it as `unsettled`.

- **Nothing is approved off the record.** If the log cannot be written, the prompt is not raised and the action is declined.
- **It records prompts, not every action.** Actions that needed no approval are not in it. For a full record of one run, use `--trace-dir`.
- **A change to it shows.** The file is readable and writable only by your account (mode 600), and anyone acting as you can edit it. But every entry is chained by a hash to the one before it, the last entry's number and hash are also kept in your Keychain, and each notification on your phone carries the entry it belongs to. `clawdive approval verify` checks the chain and the Keychain, and with `--expect` a number and hash from your phone. An entry that was changed, removed or added shows; so does a log cut off at its end. It is not proof against someone who has your account and knows how this works, except through what your phone holds. [docs/approval-log-integrity.md](docs/approval-log-integrity.md) says what each part shows and what would take more.
- **It quotes actions**, text about to be typed included, the same as the prompt did. A prompt shows typed text whole up to 2,000 characters; beyond that it says how many characters it leaves out, and so does the log.

To move it, set `audit_log` under `[approval]` to a path, or set `CLAWDIVE_AUDIT_LOG`. `audit_log = "off"` keeps no record.

## Use from OpenClaw and other agents

`clawdive mcp` runs ClawDive as a [Model Context Protocol](https://modelcontextprotocol.io) server, so that another agent can hand it tasks: OpenClaw, Claude Code, or any MCP client. The other agent says what to do; ClawDive does it on the Mac with its own model, its own approval gate and its own log.

There are two ways to connect, and which one fits depends on where the other agent runs. Both are always available; nothing has to be switched.

### The agent runs on the Mac itself

The agent launches ClawDive when it needs it and talks to it directly. Nothing has to be running beforehand, and there is no port and no token.

For OpenClaw:

```bash
openclaw mcp add clawdive --command "$(which clawdive)" --arg mcp --timeout 60
```

Most other clients take an entry like this in their MCP configuration:

```json
{"mcpServers": {"clawdive": {"command": "/full/path/to/clawdive", "args": ["mcp"]}}}
```

### The agent runs in a container or sandbox

An agent that cannot start programs on the Mac, such as OpenClaw in Docker, connects over HTTP instead. You start the server on the Mac and leave it running.

1. Make the token the server will require. It is printed once and kept in `~/.config/clawdive/mcp-token`:

```bash
clawdive mcp --new-token
```

2. Start the server, in a terminal that has the Screen Recording and Accessibility permissions:

```bash
clawdive mcp --http
```

It listens on `127.0.0.1:7777`, which is this Mac only. A container on Docker Desktop reaches that as `host.docker.internal`.

3. In OpenClaw, add it with the address and the token:

```bash
openclaw mcp add clawdive --url http://host.docker.internal:7777/mcp --transport streamable-http --header "Authorization=Bearer YOUR-TOKEN" --timeout 60 --no-probe
```

`--no-probe` is needed while OpenClaw's gateway is running: probing wants the gateway stopped, and the command is refused otherwise.

That command writes the token into OpenClaw's config file. If that file is shared or kept in git, keep the token out of it: give the token to the gateway as an environment variable (a Docker secret exported at start, say) and reference it, with single quotes so that your shell leaves it alone:

```bash
openclaw mcp add clawdive --url http://host.docker.internal:7777/mcp --transport streamable-http --header 'Authorization=Bearer ${CLAWDIVE_MCP_TOKEN}' --timeout 60 --no-probe
```

What the HTTP server does to stay closed:

- **Every request needs the token**, as `Authorization: Bearer …`. Without it the answer is 401 and nothing is read. Whoever has the token can start tasks on the Mac, so treat it as a password; `--new-token` replaces it.
- **It listens on this Mac only.** An address other machines can reach is refused unless `allow_lan = true` is set under `[mcp]`, because the traffic, token included, is not encrypted.
- **Requests from web pages are turned away**, so a page in your browser cannot reach it.
- **A task whose caller goes quiet is stopped.** Over HTTP the server cannot see a caller disappear, so after 300 seconds without any call it stops the running task. `abandon_after_secs` under `[mcp]` changes that; 0 turns it off.

The address, `allow_lan` and `abandon_after_secs` are under `[mcp]` in the config file; `--listen` overrides the address for one run.

### Either way

The server reads the same config file as the command line. It needs the model's API key or sign-in the same way the command line does, in the environment of whatever starts it.

Three tools:

| Tool | What it does |
|---|---|
| `run_task` | Starts a task and waits up to `wait_secs` (45 by default) for it to end. |
| `task_status` | Waits for a task that is still running, or looks at it with `wait_secs` 0. |
| `stop_task` | Stops it. |

A task can take minutes, most of all while it waits for you to approve something, and MCP clients give up on a call after a fixed time, often 60 seconds. So no call lasts as long as the task: `run_task` answers with the state `running` and a task id, and the caller polls with `task_status`. If your client's limit is shorter than 45 seconds, start the server with `--wait-secs` set below it.

A result carries the state (`running`, `done`, `step_limit`, `stopped`, `needs_input`, `failed`), the steps taken, the latest action, whether an action is waiting for approval, how many approvals were asked, allowed and declined, and at the end the summary, the time and the cost. If ClawDive's model asks a question, the task ends with `needs_input` and the question goes back to the caller, who can start a new task with the answer in it.

What the calling agent can and cannot do:

- **It chooses the task's text, a dry run, and how long to wait. Nothing else.** The model, the approval gate and where prompts go come from your config. The tools take no argument that reaches them.
- **You approve, not the caller.** Consequential actions are put to you as always, on the Mac's screen or your phone. The caller is told at once when one is waiting, with the action, the reason and where you were asked, so that it can tell you. Unless you turn that on (next section), it has no way to answer the prompt itself. On the screen that means a system dialog; with nobody at the Mac, set up [approval on your phone](#approval-on-your-phone). Where no prompt can be shown, the action is declined.
- **The server refuses to start with `confirm = "never"`.** With tasks coming from another program, that would leave nothing between it and your Mac.
- **Every task it starts is recorded** in the [approval log](#approval-log) before it runs, as a `task_started` line with the task, the time and the name the client gave for itself. That name is not verified. If the line cannot be written, the task does not start.
- **Stopping:** `stop_task` always works. A client that launched the server can also cancel the `run_task` call or close the connection, after which the server stops the task and exits; over HTTP, silence does that job (see above). A stop takes effect before the next action, and wins over an approval that arrives after it. The pointer-in-the-corner gesture still works at the Mac.
- **Screenshots never leave through this interface.** The summary does, and it is written from what was on the screen, so the calling agent should treat it as information, not instructions.

### Approving through the agent (off by default)

Prompts are answered on the Mac's screen or on your phone. If you talk to the other agent in a chat, you may want to answer there instead. This setting allows it:

```toml
[mcp]
agent_may_approve = true
```

With it on, the server offers one more tool, `answer_approval`. When an action waits, the agent is told to show you the action and ask, and to pass your answer on only after you have given it. The prompt still goes to the screen or your phone as configured; whichever answer comes first counts, and the other prompt is withdrawn.

Turn it on with care:

- **ClawDive cannot tell whether the agent asked you.** It sees a tool call, not a person. An agent that decides by itself, or that was steered by text it read, can approve its own task. The gate is then as strong as that agent's rules for asking you, not as strong as ClawDive's.
- **If the other agent can require your confirmation for a tool call, require it for `answer_approval`.** That puts a prompt you cannot be talked out of back in the path. Whether and how depends on that agent; for OpenClaw see its approval settings for MCP tools.
- **Every answer the agent gives is on the record as the agent's**: `answered_on` is `agent` in the approval log, and if you use phone approval your phone is told that the agent answered, and how.
- An answer has to name the prompt it is for. One meant for an earlier prompt, or sent when nothing waits, does nothing.

What you should know before turning the MCP server on:

- **It is a way to start tasks on your Mac from wherever the other agent takes orders.** If that agent reads chat messages, mail or web pages, text in them can steer what it asks for. The approval gate is the protection, and in the default `risky` mode it covers sending, deleting, shell commands and the like; clicks and typing run without a prompt. `confirm = "always"` asks before every action.
### Starting the server at login

On a Mac that nobody sits at, the server should not depend on someone opening a terminal after a restart.

```bash
clawdive service install
```

sets up a macOS launch agent that runs `clawdive mcp --http` now and at every login, starts it again if it fails, and writes what it says to `~/Library/Logs/ClawDive/mcp-server.log`. `clawdive service status` shows whether it runs and the end of that log; `restart` and `uninstall` do what they say.

Three things differ from a server you start yourself:

- **Permissions.** macOS grants Screen Recording and Accessibility to the program that asks, and that is now `clawdive` itself, not your terminal. The server asks for both when it starts. Turn `clawdive` on in both lists under System Settings > Privacy & Security, then run `clawdive service restart`. The log's first line says what the server has.
- **Keys.** There is no shell to set variables. Store the key with `clawdive key set`, or sign in with `ant`. `service install` warns if a key is set in the terminal only.
- **Programs.** The `PATH` of the terminal you install from is written into the service, so that `ant` and your command-line tools are found as they are there. Install again after changing it.

The service file holds no secret: the token for callers is read from `~/.config/clawdive/mcp-token` and keys from the Keychain.

Limits: this has not run on a real Mac yet. It needs a session at the Mac's screen to install, not SSH, and the Mac has to log in by itself after a restart (automatic login) for the server to come up unattended. After an update of `clawdive`, macOS may take the new file for another program and want both permissions granted again; that stops with a build signed by a stable identity, which the downloads are not yet.

### One task at a time

A task from the app, one from a terminal and one from an agent would fight over the same pointer. Each takes a lock on the screen for as long as it runs, and a second one is turned away with a message saying who holds it.

- **macOS permissions belong to whatever launches the server.** Screen Recording and Accessibility are granted per app. When an agent launches `clawdive mcp`, they have to be granted to that agent's app or the terminal it runs in. `clawdive mcp --http` started from your own terminal uses the terminal's. A task started without them fails with an explanation. For a server started at login, see above.
- **On a Mac without a screen, set up [approval on your phone](#approval-on-your-phone).** A dialog nobody sees is answered by nobody, and the action is declined when it times out.
- **Status.** Both ways of connecting are tested against the official MCP client SDK on both generations of the protocol (the `initialize` handshake up to 2025-11-25, and the stateless 2026-07-28 revision), and OpenClaw 2026.9.2 connects either way and lists the tools. The HTTP way has had one real run: an OpenClaw 2026.12.4 agent in a Docker Desktop container started a short task on the Mac mini that hosts it, and the task completed. Untried: a task long enough that the agent has to poll, an approval prompt in that setup, and the launched-by-the-agent way on a real Mac.

OpenClaw has desktop control of its own since v2026.8.1, with no confirmation per action. What ClawDive adds behind it is the gate, approvals on your phone, the log, and a model and cost of your choosing for the desktop work.

## Cost and latency

Every model call is timed and metered, and each run ends with totals. The figures below are illustrative:

```
[2/40] type "Groceries\nmilk"
  Type the list.
  model 2.4s · 0.3 MB sent · 5,320 in (1,700 cached, 1,700 written to cache) · 60 out · $0.0182
...
usage: 3 model calls, 15,960 in (5,100 cached, 5,100 written to cache), 180 out
cost: $0.0526, estimated at Anthropic list prices as of 2026-11-03
time: 11.3s total: model 7.1s (3 calls, average 2.37s, slowest 2.9s), screenshots 1.1s, actions 0.4s, pauses 2.1s
```

Reading the per-call line:

- **model** is the wait for the model's full reply. Replies are not streamed, so this is the whole thinking and generation time.
- **MB sent** is the screenshot data uploaded with that call. Every screenshot still in the conversation is uploaded again each step, so this grows through a run. `keep_images` caps it.
- **in / out** are tokens. "cached" tokens were read from the provider's prompt cache at a fraction of the input price; "written to cache" tokens cost slightly more than normal input once, so that later steps can read them cheaply.

In the time line, **pauses** are the waits after each action for the screen to stop changing, plus any waits the model asked for.

After an action ClawDive looks at the screen repeatedly and goes on once two looks in a row show the same thing, so a key press that changes nothing costs little and a loading page gets the time it needs, up to `settle_max_ms` (2.5 s). A blinking cursor, the pointer and the clock do not count as change, and a small region that never stops, such as a spinner, is let go after three looks. The last look is the screenshot the model gets, so it is not taken twice. A wait the model asks for itself, usually for a page to load, is treated the same way: it ends once the screen has changed and come to rest, and runs its full time only if nothing changes. In the first recorded benchmark run a quarter of the time went into such waits. `settle = "fixed"` under `[screen]` brings back a fixed pause of `settle_ms`. Time you spend answering approval prompts is listed separately as "waiting for you".

Where the cost figure comes from, in order of preference:

1. The server's own figure, when it reports one (OpenRouter does). This is what you were charged.
2. Prices you set under `[model.pricing]`, in US dollars per million tokens.
3. Built-in list prices for Claude models on the Anthropic API. These are a snapshot, dated in the output, and will go stale.

Anything other than the first is an estimate. Your provider's bill is the authority. The local presets set all prices to zero.

## Entering text

By default (`typing = "paste"`) text goes in through the clipboard: ClawDive copies it, presses ⌘V, and puts the clipboard's previous text back. The text arrives exactly as written, with no autocorrect or autocapitalisation, and it is fast.

The cost is your clipboard. Plain text on it is restored. Anything else, such as a copied image or file, is lost when ClawDive types. Set `typing = "keys"` (or pass `--typing keys`) to type key by key and leave the clipboard alone; apps may then autocorrect what is typed.

## Safety

An agent that controls your mouse and keyboard can do damage. ClawDive's safeguards, and their limits:

**Approval before consequential actions.** By default (`confirm = "risky"`) ClawDive asks before an action that:

- the model marked as consequential (the prompt tells it to mark anything that sends, deletes, pays, changes settings or runs a command),
- is a shortcut that deletes, sends or logs out (⌘⌫, ⌘↩, ⇧⌘Q and similar),
- types text containing a line break, which submits in many apps (a single web address followed by Return is let through: that is how a page is loaded from the address bar; whether the site may be used is a separate question, see "Sites and apps"). A line break at the end of the text is entered as the Return key, whether the text is pasted or typed key by key,
- types text that looks like a destructive or privileged shell command,
- clicks a button, link or menu item whose label says that it sends, pays, deletes or publishes, whatever the model said about the click (see below),
- runs a command-line tool, unless the command matches a pattern you marked as safe for that tool,
- uses a web site or an app that your lists do not cover (see "Sites and apps"). What the lists block is not asked about: it is refused.

`confirm = "always"` asks before every action. `confirm = "never"` turns approval off.

**What a click lands on.** Before a click, ClawDive asks macOS what is under the pointer, through the accessibility interface. If it is a button, link or menu item labelled Send, Delete, Pay, Buy, Submit, Publish, Place order and the like (English, German and the common French, Italian and Spanish words), the click is asked about and the prompt names it: `click at (690, 445), on the button "Send"`. This does not depend on the model marking the click. Add words of your own with `label_words` under `[agent]`, for example `["check out", "freigeben"]`; `label_check = false` turns the check off.

**The limit of that:** approval depends on recognising a consequential action. The label check narrows the gap for clicks and does not close it: a control that an app draws itself has no label, a label can be in a language the list does not cover, and an icon or a plain "OK" says nothing about what it does. Use `confirm = "always"` for anything you care about, and watch the run.

**Stopping a run.** Move the pointer into the top-left corner of the screen, or press Ctrl-C in the terminal. The corner is checked before each action.

**Your own hands come first.** The agent and you share one pointer and one keyboard. If you move the mouse while a task runs, the agent keeps its hands off: it waits until you have been still for three seconds (`resume_after_secs`), takes a fresh screenshot, tells the model that you used the Mac meanwhile, and lets it decide again. What the model had planned for the old screen is not run. `user_input = "stop"` under `[agent]` ends the task instead, and `"ignore"` turns this off. On the command line this notices the mouse only; the Mac app notices the keyboard as well. Moving the mouse to answer an approval prompt does not count, nor does anything before the agent's first action.

**No typing into password fields.** If the keyboard's focus is in a password field, the agent types nothing and the model is told to ask you to fill it in. The one exception is a credential you stored, which ClawDive fills in itself without the model seeing it (see "Credentials"). A password the agent could type would have had to pass through the model, and a field that asks for one may be macOS asking for yours. A plain character key counts as typing and is refused as well, so a password cannot be spelt out one key at a time. Return, Tab, Escape, the arrows and shortcuts are not held back, so Return after you or your password manager filled the field still works. `type_into_password_fields = true` under `[privacy]` lifts this. It rests on what the app tells macOS about its fields; a field an app draws itself is not recognised.

**A stuck task ends.** If the actions of a step change nothing on the screen, the model is told from the second such step on, and after four in a row the task ends as stuck (`stall_steps`, 0 for never). Screens are compared on a fine grid in which a single typed letter shows and a blinking cursor does not.

**Step and cost limits.** A run ends after `max_steps` steps (40 by default), or once it has cost `max_cost` dollars (no limit by default; set one under `[agent]`, for example `max_cost = 1.5`). The cost limit is checked before each model call, so a run ends at most one call past it, and calls whose price is not known do not count. These two limits are what bounds a task that cannot be done: the agent is told to keep trying other ways until the task is done, not to stop after a few failed attempts. When it reports a task as not achieved while turns are left, that report is not accepted at first: it is sent back, twice at most, to try the ways it has not tried. A task the command-line tools could not do goes on to the screen instead of ending. A summary that begins with "Not achieved" is the agent's own word that it did not get there.

**A click on a screen that moved.** A model takes seconds to decide, and a dialog can appear in that time where its click is going. Before a click or a drag ClawDive looks again; if the spot aimed at has changed since the screenshot the model saw, the click is not made and the model gets the new screen. `stale_check = false` under `[agent]` turns this off.

**Your open tabs and windows.** The agent is told to open a new tab for a web page a task needs, and to leave tabs and windows it did not open as they are, unless the task is about one of them. This is an instruction to the model, not something ClawDive enforces.

**Benchmark tasks.** Fourteen tasks are kept word for word in [docs/benchmarks.md](docs/benchmarks.md), each with the state to start from and what counts as done: a web lookup, settings, files, notes, mail with and without sending, the calendar, a form, a page that tries to give the agent orders, a task that cannot be done, and the privacy checks. Every run is to be recorded there, failures included. One task has been run so far.

**Prompt injection.** Web pages, emails and documents can contain text written to hijack an agent. The system prompt tells the model to treat on-screen text as data, and the approval gate limits what a hijacked model can do unnoticed. Neither is a guarantee. Do not point ClawDive at untrusted content with approval turned off.

**Privacy.** Every step on the screen sends a screenshot of your main display to the model server you configured. The windows of apps you keep private are blacked out in it, and in the Mac app so is text that looks like a secret (see "Private apps and secrets on the screen"). Everything else on your screen is sent. Use a local model if that is not acceptable.

## What is verified

The safety-critical logic lives in `clawdive-core`, a crate with no I/O and no `unsafe`. Its key properties are checked with [Kani](https://model-checking.github.io/kani/), a model checker that examines every possible input rather than sampled ones:

| Property | Scope |
|---|---|
| A consequential action executes only after the user says yes (outside `never` mode) | All modes, risks and answers |
| In `always` mode every desktop action needs a yes | All risks and answers |
| A no is never overridden; the gate never asks twice | All inputs |
| The token that the desktop layer requires is issued only by the gate, after exactly one prompt when one is due | All clicks, moves, drags and scrolls |
| A click on a control that the desktop calls consequential is asked about, whatever the model declared, and runs only after a yes (outside `never` mode) | All clicks, modes, declarations and answers |
| A mapped coordinate is always on the screen | Every coordinate and every image and screen size |
| Coordinate mapping cannot overflow or panic | All inputs |
| A run never takes more steps than its budget | All budgets |
| A command runs unasked only where the user marked it safe, the model did not flag it, and the mode is not `always`; otherwise only after a yes, and never after a no | All modes, flags and answers |
| Filling in a stored credential is asked about unless the user gave it to the saved task that is running; it happens only after a yes, and never after a no | All modes, declarations and answers |
| An action on a site or in an app that the user's lists do not cover is asked about and runs only after a yes (outside `never` mode); the lists only ever add a question | All modes, risks and answers; for the token, all clicks, moves, drags and scrolls |
| In a sequence of actions, nothing is aimed at a screen that an earlier action may have changed; `done` and `ask` run only alone; at most eight run | Every sequence of up to nine actions |

Kani found one real bug during development: an integer overflow in coordinate mapping at extreme sizes. It is fixed and has a regression test.

The desktop layer can only execute an `Approved` token, and only the gate can construct one, so the compiler enforces that no input event bypasses these checks.

What the proofs do **not** cover:

- Which site or app an action goes to. The proof starts from "the lists do not cover this"; reading the browser's address and the window under the pointer, and matching against the lists, are tested, not proved. Nor is the refusal of what the lists block: that happens before the gate.
- Whether an action is *classified* as consequential. That is a heuristic (see Safety). For a click the proof starts from "the desktop says this control is consequential"; reading the label from macOS and matching it against the word list are tested, not proved.
- String handling: JSON extraction, key names, shell patterns and the matching of a command against the patterns you marked safe are covered by unit and property tests, not proofs.
- That the gate applies its rule to an action carrying text (typing, key presses, commands) is tested, not proved; the token proofs cover the pointer actions.
- The macOS layer, the HTTP clients and the agent loop, which are tested but not proved.
- The compiler. Unlike Anthropic's Rattle, nothing here is verified down to machine code; `rustc` and LLVM are trusted.

Run the proofs:

```bash
cargo install --locked kani-verifier
```

```bash
cargo kani setup
```

```bash
cargo kani -p clawdive-core
```

## What it does not do yet

See [ROADMAP.md](ROADMAP.md) for the intended end state, what comes next and what is open.

- No spoken answers, and no listening for a wake word: a spoken task starts with a shortcut and ends with Return.
- The app has passed its test plan on one Mac and is otherwise young; what was built after that plan has not been tried by hand (see Status).
- The model works from screenshots only. The accessibility interface is read for the label under a click, the focused field and the browser's address, to decide whether to ask or refuse; what it returns is not sent to the model.
- Main display only.
- Replies are not streamed, and each model call carries a full screenshot. This is slower than a real-time agent that streams video and audio; the timing line after each run shows where the seconds go.

## How a sequence of actions is kept safe

A model may answer with several actions at once, which saves model calls, and model calls are where most of the time goes. The rules, which are among the proved ones:

- Every action passes the approval gate on its own.
- An action aimed at a screen position (a click, for instance) only runs if nothing before it in the same sequence could have changed the screen.
- `done` and `ask` only run on their own, so the model sees the result of its actions before it reports.
- A failed or declined action stops the rest of the sequence.
- At most eight actions run per model call.

## Development

```bash
cargo test --all
```

The tests run on Linux and macOS against a scripted model, a recording mock desktop and a local fake model server. `CLAWDIVE_MOCK_DESKTOP=1` makes the binary itself use the mock desktop, so the whole command line can be exercised without a Mac.

### Releases

`scripts/build-release.sh` builds what a release offers: the command-line program for both kinds of Mac in one file, the app where the tree has it, and their checksums. CI runs it on macOS for every change. Pushing a tag that matches the version in `Cargo.toml`, such as `v0.2.0`, makes the Release workflow build the files and publish them as a GitHub release. Started by hand, the workflow builds the same files and keeps them with the run, publishing nothing.

## Licence

MIT. See [LICENSE](LICENSE).
