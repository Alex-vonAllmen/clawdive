# ClawDive

An open-source desktop agent for macOS, built privacy first. You give it a task in plain language and it carries it out on your Mac, pausing for your approval before anything consequential. It shows a model as little of your screen as the task needs, and which model that is, a hosted one or one on your own machine, is your choice for each job.

ClawDive is an independent project in the same category as computer-use products such as OpenAI's Skydive, and its name nods to that and to the OpenClaw agent project. It is not affiliated with or endorsed by OpenAI, OpenClaw or Anthropic, and shares no code with any of them.

> **Status: early.** CI builds and tests every change on macOS and Linux: about 600 tests of the engine, 28 machine-checked proofs of its safety rules, and the app's own unit tests. It has run on two real Macs, a MacBook Air and a Mac mini, by hand and through other agents: [docs/test-plan.md](docs/test-plan.md) lists what was seen working and what was not yet, test by test, and a script runs five real tasks unattended. Still seen only in tests, among others: saved tasks and their schedule, the privacy check by a local model, the model that finds positions, and whatever [CHANGELOG.md](CHANGELOG.md) lists as not yet released. Expect bugs. Start with `clawdive doctor` and `--dry-run`.

## What it does

**Carries out a task on your Mac.** You say what you want, typed or spoken. ClawDive decides on the next actions with the model you chose and works the mouse and keyboard until the task is done or a limit is reached.

- **Any model.** Claude on the Anthropic API, anything behind an OpenAI-compatible endpoint (OpenAI, OpenRouter, Gemini), or a model on your own Mac through Ollama, LM Studio or llama.cpp. See [Models](#models).
- **A Mac app and a command line.** A menu-bar app with a task window on a shortcut, or `clawdive run` in a terminal. Both drive the same engine. See [The Mac app](#the-mac-app).

**Sends as little as the task needs.** See [Privacy first](#privacy-first), which is a third of this page.

- **Three ways to do a task, the least revealing first:** command-line tools, with no look at the screen; then the outline of the window in front, in words; screenshots only when neither will do.
- **Cleaned on the Mac before it is sent.** Private apps are left out, and text that looks like a secret is blacked out.
- **Read on the Mac before it is sent, if you like.** A small model of yours, running locally, reads what is about to go out and holds back what looks private, such as a personal chat or a bank statement, until you say yes.
- **A model for each job.** Commands and outlines, the screen and your voice each have a model setting, and any of them can be a model on the Mac.
- **Lists of sites and apps** say where the agent may work: used unasked, never used, or asked about.
- **Credentials** you store are typed by ClawDive itself. The model is told a credential's name, never its contents.
- **No account, no telemetry.** ClawDive talks to the model servers you configured and to nobody else.

**Asks before anything consequential.** An approval gate stands between every action and your Mac.

- **What is asked about:** actions the model marks as sending, deleting or paying; shortcuts that do; a click on a button labelled Send, Delete or Pay, whatever the model said; commands you have not marked safe. See [Safety](#safety).
- **Where you are asked:** a dialog on the Mac, a notification on your phone, or both. See [Approval on your phone](#approval-on-your-phone).
- **A record of it:** every prompt and its answer is logged, and a change to that log shows. See [Approval log](#approval-log).
- **A record of everything else:** every model call, action and result of every task is written down as it happens, chained so that a change shows. See [Task record](#task-record).
- **Your own hands come first.** The agent stops when you take the mouse.
- **"Done" is checked where nobody watches.** A task another agent started, or one on a schedule, has its result looked at by one more model call before it is reported as done.

**Does a task again.**

- **Record once.** Do a task while ClawDive records, check the steps it works out, save them under a name. See [Saved tasks](#saved-tasks-record-once-run-again).
- **Run by name or on a schedule.** A saved task starts from the menu, by its name, or at times of day you set, with the approval you chose for it.

**Works for other agents.** `clawdive mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server with three tools: `run_task`, `task_status` and `stop_task`. An agent on the Mac launches it directly; one in a container or on another machine reaches it over HTTP with a token. The other agent chooses the task's words and nothing else: the model, the approval gate and the lists stay yours, and you approve, not the caller. See [Use from OpenClaw and other agents](#use-from-openclaw-and-other-agents).

## Privacy first

A desktop agent has to look at your screen to work on it, and what it looks at goes to a model. With a hosted model that is someone else's computer. The plain way to build such an agent is to send a picture of the whole screen at every step and leave it at that. ClawDive is built the other way round, from the question of what has to leave the Mac at all:

1. **Send the least that does the job.** A task is first tried with command-line tools, which sends nothing of the screen. Then from the outline of the window in front, in words, which sends no picture. Screenshots come last.
2. **Clean what is sent, on the Mac.** Apps you keep private are left out, text that looks like a secret is blacked out and pages of sites you blocked are blanked, before a picture or a line of text goes anywhere. A model of your own on the Mac can read the rest and hold back what is private.
3. **You say where each model runs.** Commands and outlines, the screen, and your voice are separate jobs with a model setting each. Any of them can be a model on the Mac, and that job then sends nothing.
4. **Some things no model gets.** A password you stored is typed by ClawDive itself. Nothing else is typed into a password field. API keys are in the Keychain.
5. **Nobody in the middle.** ClawDive is a program on your Mac. It has no account, no server of its own, and it reports nothing to anyone.
6. **Where it stops is said.** Every protection below comes with what it does not catch, and [What this does not protect](#what-this-does-not-protect) collects the limits.

### What leaves the Mac, and when

| When | What is sent | To whom | What is kept back |
|---|---|---|---|
| A task done with commands | The task as you worded it, the list of your tools, and what the commands print | The model for commands | The screen, entirely. Secrets in what a command prints |
| A task done from the outline | The task, and the window in front as text: its buttons, fields and lines | The model for commands, or the main model if you set none | Every picture. Private apps, blocked pages, fields that hide what is typed, secrets |
| A task on the screen | A screenshot of the main display at every step | The main model | The windows of private apps, blocked pages, lines that look like a secret |
| A spoken task | With macOS's recognition and `on_device_only`: nothing. With a voice model: the recording | The voice model | |
| Working out the steps of a recording | The pictures in which you did something | The main model | Private apps. Secrets are not blacked out here |
| An approval prompt on your phone | The action and the reason; with `detail = "minimal"` only the kind of action | The ntfy server, then your phone | |
| A task another agent started | The state, the latest action in words, and the summary | That agent | Screenshots, always |
| A credential you stored | Its name and what it is for | The model | The password, always |
| A task that follows on your earlier ones | How each of your last few tasks was worded and how it ended, and what the most recent one did, step by step | The model of the new task, if it also took part in those | Tasks another agent started, tasks older than 12 hours, tasks done with another model. Secrets. Nothing is told to a task another agent starts |
| Checking a finished task nobody watched | What the model that did the work was sent: the task, its steps, and the last screenshot or outline | That same model, or a checker you name | Whatever was kept back from the working model. A checker elsewhere is not used for a task whose model runs on the Mac |

Where the model named in a row runs on the Mac, that row sends nothing off the machine. And with a guard model set up, the first three rows are read on the Mac before they are sent; see [A model on your Mac reads the rest](#a-model-on-your-mac-reads-the-rest).

### Three ways to do a task, the least revealing first

Each stage is the last resort for the one before it, and each hands over with a note of what was already done.

**1. Commands: nothing of the screen.** Sending a mail through a web page takes about ten model calls with a screenshot each. `gog gmail send` is one command and no screenshot. Where a command-line tool you installed and allowed can do the task, or one of the three built-in ones (read a web page, save a file, run an AppleScript), ClawDive uses it. The model for this stage is never shown the screen. It is shown what the commands print, with secrets blanked. [Command-line tools before the screen](#command-line-tools-before-the-screen) has the rules.

**2. The outline: the window in front, in words.** macOS describes every window to assistive software as a tree of elements. ClawDive writes that out and the model works from it:

```
The window in front: Mail, "New Message"
[e1] button "Send"
text "To:"
[e3] field "To" = "sam@example.com"
[e4] field "Subject" (has the keyboard's focus)
[e5] text area "Message"
```

The model acts by name, `{"action": "click", "ref": "e4"}`, and ClawDive clicks where `e4` is.

- **Less leaves the Mac.** A screenshot shows the whole display: every window, the menu bar, a notification that happens to appear. The outline is one window, and only what it says about itself.
- **No vision needed**, and no guessing at pixel positions. A small text model, on the Mac if you like, can drive an app this way.
- **What a screenshot would not have shown is not in the outline either.** A private app is not written out. Nor is a page your lists keep the agent off. A field that hides what is typed never shows its value. What looks like a secret is blanked.
- **The same rules apply.** Every action passes the approval gate, the check of the button's label, your lists and the rules for password fields, exactly as from a screenshot.
- **It hands over to screenshots** when the model says the outline does not show what the task needs (a picture, a chart, a control the app does not describe), when the window describes too little, or when actions have no effect.

`outline = false` under `[agent]` turns the stage off. Only the Mac app can read a window's outline; from the terminal a task goes from commands straight to screenshots. Two models drove a described mail window by name in a trial against a stand-in desktop. Reading a real app's window, and a whole task done from it, have not been tried on a Mac yet. [docs/outline.md](docs/outline.md) has the details and the limits.

**3. Screenshots: when nothing else will do.** A picture of the main display goes to the main model at every step, cleaned first as the next sections describe. Earlier screenshots stay in the conversation and are sent again with each step; `keep_images` under `[model]` limits how many. If a picture of your screen may not leave the Mac at all, run the main model on the Mac.

### You choose where each model runs

The jobs are separate, and each has its own setting:

| Job | Setting | What the model is sent | What it has to be able to do |
|---|---|---|---|
| Commands and the outline | `[models.commander]` | Text only | Follow instructions and call tools. No vision |
| The screen | `[model]` | Screenshots | See pictures and name positions in them |
| Your voice | `[voice]` and `[models.voice]` | A recording | Transcribe |
| Guarding what the others are sent | `[models.guard]` | Text only, and always on this Mac | Tell a private text from an ordinary one. A small model does |
| Finding positions on the screenshot | `[models.pointer]` | The screenshot the screen model got, and a few words | Say where a described thing is. Optional; see [docs/pointer.md](docs/pointer.md) |

Each takes any OpenAI-compatible server or the Anthropic API. A server on the Mac counts: Ollama, LM Studio, llama.cpp. Without `[models.commander]` the main model does the first job as well, and without `[models.guard]` nobody does the last. Three setups, from the strictest:

**Nothing leaves the Mac.** Every job on a local server:

```toml
[model]
provider = "openai"
base_url = "http://localhost:11434/v1"
model = ""                # a vision model you have pulled
api_key_env = ""
keep_images = 2

[voice]
engine = "apple"
on_device_only = true     # recognition on the Mac, or not at all
```

No key, no bill, and no model request goes off the machine. The price is accuracy: a small local vision model misses clicks far more often than a large hosted one. The outline stage is meant to lessen that, since a click by name needs no eye for pixels. `fetch` and `download` still ask web sites for pages, as a browser does; `web = false` under `[builtins]` turns them off.

**Words may leave, pictures may not.** A hosted model for commands and outlines, a local one for screenshots:

```toml
[model]                   # screenshots stay on the Mac
provider = "openai"
base_url = "http://localhost:11434/v1"
model = ""
api_key_env = ""
keep_images = 2

[models.commander]        # commands and outlines: text only
provider = "anthropic"
base_url = "https://api.anthropic.com"
model = "claude-haiku-5-5"
api_key_env = "ANTHROPIC_API_KEY"
```

The hosted model sees what commands print and the text of the window in front, both with secrets blanked. It never sees a picture of your screen.

**Hosted, behind the guards.** One hosted model for everything, which is what the other presets set up and what clicks most accurately. What protects you then is everything below: private apps, blanked secrets, your lists, and credentials the model never holds. Add a small guard model on the Mac and it reads what the hosted one is about to be sent:

```toml
[models.guard]
provider = "openai"
base_url = "http://localhost:11434/v1"
model = ""                # a small text model you have pulled
api_key_env = ""
```

#### Running a model on the Mac

Presets exist for the three usual local servers:

```bash
clawdive init --preset ollama
```

`lmstudio` and `llamacpp` work the same way. Then set `model` to a vision model you have pulled, and check two things:

- **Context length.** Ollama gives models a 4,000-token context on most machines and silently drops whatever does not fit. The instructions plus one screenshot do not fit, so the model ends up acting without seeing the screen. Set the context to 32,000 or more in the Ollama app's settings, or start the server with `OLLAMA_CONTEXT_LENGTH=32000 ollama serve`. `clawdive doctor` checks this and fails if it is too small.
- **Tool calling.** If the model does not support tools, set `tool_mode = "json"`.

The local presets send only the two most recent screenshots (`keep_images = 2`) to keep prompts small, and set all prices to zero. Model servers on this machine are always reached directly, never through a proxy.

Two things hold whatever you pick. What a hosted provider does with a request once it has it is a matter of that provider's terms, not of anything ClawDive can enforce. And a router such as OpenRouter is one more party that handles the request.

### Apps you keep private

Name the apps whose windows no model should see. By default these are the password managers (1Password, Bitwarden, Dashlane, Enpass, KeePassXC, Keychain Access, LastPass, Passwords, Proton Pass). In the Mac app, Settings → Privacy lists them with a switch each, and **Add an App…** lets you pick more from the Applications folder. In the config file an app is written by the name it has in the Dock or by its bundle identifier, which stays the same in every language:

```toml
[privacy]
private_apps = ["1Password", "Passwords", "Signal", "com.apple.MobileSMS"]
```

- **Their windows are not in the screenshot.** The Mac app leaves them out of the capture itself, so their pixels never exist in the image. So does the `clawdive` command that comes inside the app, which is also what an MCP client such as Claude Desktop starts: it has the app's own program take its screenshots. An engine installed by itself blacks them out before the picture is sent.
- **They are not in the outline**, and not in the pictures of a recording.
- **ClawDive does nothing in such an app.** It does not click into its windows, does not type while it is in front, and does not open it.
- **A script does not get around this.** An AppleScript is read before it runs. One that names a private app is not run. Neither is one that looks at apps it does not name, such as every process, every window or whichever app is in front: through System Events such a script reads the window titles of all apps. This reads the script's text, so it catches the direct ways and not every way; a script outside the apps you listed for everything is still shown to you in full and asked about.
- **You are told.** The model learns that the black rectangle is an app you keep private, and you see a line saying what was kept back.
- **No list of windows, no screenshot.** If ClawDive cannot find out where the windows are, it sends nothing and the task stops with a message saying so. `clawdive doctor` checks this.

`private_apps = []` turns the protection off. The limits:

- **Notifications.** A banner that shows a message from a private app belongs to macOS, not to that app, and is not blanked. Turn previews off for apps you keep private.
- **An engine that cannot leave such a window out of the capture blacks it out in full**, also where another window lies over it, because nothing there can vouch that the window in front is not see-through. That is an engine installed by itself, with `cargo install`, and the one inside the app where Screen Recording is not granted to whatever started it. Hide the private app (⌘H) for a clear view then. `clawdive doctor --blanked` says which of the two ways your screenshots are taken, and how much of the screen is blacked out right now. Where the windows are left out, only the part of one that shows is blacked out, so that the agent keeps out of it.

### Secrets, on the screen and in what tools print

Before anything is sent, ClawDive blanks what looks like a secret and leaves a note in its place, such as `[withheld: GitHub token]`. The model is told to work without it, and you see a line saying what was kept back. What it looks for:

- keys and tokens in the forms their issuers use (GitHub, Anthropic, OpenAI, Google, AWS, Slack, Stripe, and signed web tokens),
- private keys,
- passwords, secrets, tokens and keys written as a name and a value, in plain text or JSON, and credentials inside URLs,
- one-time codes as mail and messages word them,
- payment card numbers.

Add shapes of your own, or turn it off:

```toml
[privacy]
redact = true
redact_screen = true
patterns = ['CH\d{2}(?: ?\d{4}){4} ?\d']   # an account number, say
```

Where it applies:

- **What a command prints**, and the text of a fetched web page.
- **The outline of a window**: values of fields and lines of text.
- **Screenshots, in the Mac app.** The app reads the text in each screenshot on the Mac, with Apple's Vision framework, and blacks out every line that holds one of the shapes. The command-line tool cannot read text in an image, so there a key that is visible on the screen is sent as it is; `clawdive doctor` says which applies.

- **A check that cannot be made stops the sending.** If the list of windows cannot be read, or the text of a screenshot could not be checked, no screenshot is sent and the task stops with a message saying which.

The limits, which matter:

- **It goes by shape and does not understand what it reads.** A password in a sentence, a private conversation, a name, an address: anything without a telltale form passes through. This is a net for credentials, not a filter for content. The surest protection is the list of private apps.
- **It can blank something harmless** that happens to have the shape of a secret.
- **Reading text from an image misreads now and then.**
- **The first read takes most of a minute.** The first time a newly installed or moved copy of the app reads text, macOS prepares its text recognition, which took about 45 seconds on an M2 MacBook Air. The app does this once in the background when it starts; a task begun in that minute waits for it. After that a read takes about a quarter of a second.
- Both screen protections have been seen working in the Mac app, once each: a password manager's windows left out, and a line with a token blacked out. From the terminal neither has run on a real Mac.

### A model on your Mac reads the rest

The blanking above finds a token. It does not find a private conversation, a diagnosis or a bank statement, because those have no shape. For those you can set a small model on the Mac to read what is about to be sent:

```toml
[models.guard]
provider = "openai"
base_url = "http://localhost:11434/v1"
model = ""                # a small text model you have pulled
api_key_env = ""

[privacy.guard]
when_private = "ask"      # or "hold": keep it on the Mac without asking
also = []                 # your own, in words: ["anything about my employer's customers"]
trusted = []              # apps and tools sent without the check
```

- **It reads text, source by source**: the text in a screenshot by the app whose window it is in, the outline of the window in front, what a tool printed. It never gets a picture, and it has to run on this Mac: a guard elsewhere is refused.
- **What it calls private is put to you** before it is sent, on the screen or your phone: `send what Messages shows on the screen, which the privacy check calls private (a personal chat), to …`. With `when_private = "hold"`, and in a run that asks nobody, it is kept back without a question.
- **A no keeps that app out for the rest of the task**, as if it were one of your private apps: blanked in every screenshot, not written out as an outline, not touched. The task goes on in the other apps. A notification is blanked by itself, and a tool's output is replaced by a note.
- **What it could not read is not cleared.** A guard that does not answer, or answers something else, gets every source put to you as unread. From the terminal, which cannot read the text in a screenshot, no screenshot is sent while the check covers the screen.
- **Only what is new is read.** A line read once is not read again, and an app you decided about is not read at all, so most steps cost a short call to the local model or none.
- **Nothing is read that goes to a model on this Mac**, since it does not leave. `always = true` reads it anyway, for a local proxy.

`clawdive doctor` tries your guard on a made-up chat and a made-up web page and says whether it told them apart, and how long it took.

In a first trial, three open-weights models of a size that runs on a Mac (Gemma 3 4B, Ministral 3B, Llama 3.1 8B) each got eighteen made-up cases right, including a chat in German and one that claimed to be test data. They were run on a hosted service as stand-ins, the cases are few and clear, and none of this has run on a real Mac. Expect a real guard to miss things and to flag harmless ones: it is a third net under the list of private apps, not a guarantee. [docs/privacy-check.md](docs/privacy-check.md) has the details.

### Sites and apps: allowed, blocked, or asked about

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

The same lists are in the app's settings under Sites & Apps, and a prompt about a site or an app has an Always Allow button that puts it on the list. There, apps are picked from the Applications folder and shown with their icons. An app can be written by its name, as above, or by its bundle identifier (`com.apple.Safari`), which is what Settings writes: it is the same in every language and after a rename.

- **Sites.** An entry is a host, which stands for its subdomains, and may go on with the start of a path. Where both lists match, the more specific entry decides. The lists cover `fetch` and `download` with every redirect on the way, addresses the agent types, and, in the Mac app, the page the browser in front shows, however it got there. A blocked page is blacked out in the screenshot and left out of the outline, and nothing is done on it except leaving.
- **Apps.** `read` allows clicks, scrolling, and the shortcuts that find, copy and switch; typing, pasting, menus and other changes ask. The app is the one whose window is under the pointer, or in front for the keyboard.
- **How strict is up to you.** `unlisted = "block"` keeps the agent to what you listed and asks about nothing. `"ask"`, the default, puts each new site and app to you once per task. `"allow"` leaves only the block lists in force.

The limits, in short: a page reached by a link is seen by the model once before you are asked (`unlisted = "block"` prevents that); from the terminal there is no check of the browser's page; a blocked page read through a cache or an archive counts as that other site; and `read` stops typing, not every change a click can make. [docs/sites-and-apps.md](docs/sites-and-apps.md) has all of it. None of this has run on a real Mac yet.

### Credentials: filled in by ClawDive, seen by no model

Store a sign-in once, and ClawDive fills it in when a task needs it.

```bash
clawdive credential add github --site github.com --username alex
```

- **The model never has the password.** It is told that a credential named `github` exists and what it is for, and asks for it by name. ClawDive reads it from the Keychain and types it itself, key by key, never through the clipboard.
- **Only into a password field**, which shows dots, so the next screenshot does not show it. And only on the credential's own site: a page that asks for another site's password does not get it.
- **You are asked each time**, unless a saved task was given the credential. Where nobody is asked, a credential the task was not given is not filled in.
- **A second net:** for the rest of the task the password is blanked wherever it turns up, in a tool's output, in an outline or read on the screen.

The password is in no request to a model, no prompt, no log, no trace and no recording; tests look for it in each. What this does not prevent, such as a script you approve that reads the field back, is in [docs/credentials.md](docs/credentials.md). One-time codes and your existing password manager are not supported. None of this has run on a real Mac yet.

### API keys

A key is looked for in three places, in this order: the environment variable of that name; the macOS Keychain; and the file `~/.config/clawdive/env`, where the Mac app used to keep it. `clawdive key set NAME` asks for the value without showing it and stores it in the Keychain, `clawdive key list` says where each key the configuration names was found, and `clawdive key remove NAME` removes one.

- **No model is sent a key.** A key goes to the server it belongs to, as that server's sign-in, and nowhere else. Keys that turn up on the screen or in a tool's output are blanked like any other secret.
- **What the Keychain gives you:** the key is encrypted with your login password and is not in a file that a backup or a dotfiles repository picks up.
- **What it does not:** it is stored through macOS's own `security` tool, so other programs running as you can ask that tool for it without a prompt. It protects the key at rest, not from other software on your account.
- Over SSH the Keychain is usually locked; set the variable there, and `CLAWDIVE_KEYCHAIN=off` skips the lookup.

### Password fields

If the keyboard's focus is in a password field, the agent types nothing, and the model is told to ask you to fill it in. A password the agent could type would have had to pass through the model, and a field that asks for one may be macOS asking for yours.

- **A single character key counts as typing** and is refused as well, so a password cannot be spelt out one key at a time.
- **Return, Tab, Escape, the arrows and shortcuts are not held back**, so Return after you or your password manager filled the field still works.
- **The one exception is a credential you stored**, which ClawDive fills in without the model seeing it.
- `type_into_password_fields = true` under `[privacy]` lifts this. It rests on what the app tells macOS about its fields; a field an app draws itself is not recognised.

### Your voice

A spoken task is turned into text before anything else happens, and where that happens is a setting of its own. With `engine = "apple"` and `on_device_only = true`, the default, macOS recognises the speech on the Mac or not at all: for a language it would have to send to Apple, ClawDive refuses and says so. With `engine = "model"` the recording goes to the voice model you named, which can be one on the Mac served by Ollama; then nothing you say leaves the machine. Either way you see the text and press Return before anything runs. See [Saying the task instead of typing it](#saying-the-task-instead-of-typing-it).

### Approval prompts, your phone and other agents

- **A prompt on your phone passes through an ntfy server**, and says what is about to be done, text about to be typed included. `detail = "minimal"` sends only the kind of action and the reason. Your own ntfy server keeps it off a third party's altogether. See [Approval on your phone](#approval-on-your-phone).
- **An agent that starts a task through MCP gets words back, never a screenshot**: the state, the steps and a summary. It cannot choose the model, change the lists or switch off a guard. See [Use from OpenClaw and other agents](#use-from-openclaw-and-other-agents).

### What is kept on the Mac

Everything ClawDive stores is in files of yours or in your Keychain:

| What | Where | What is in it |
|---|---|---|
| API keys | The Keychain | Encrypted with your login password |
| Passwords of stored credentials | The Keychain | The names, sites and user names are in `~/.config/clawdive/credentials.toml` |
| Settings | `~/.config/clawdive/config.toml` | Your lists and models. The ntfy topic, if you use one, is a password |
| The approval log | `~/Library/Logs/ClawDive/approvals.jsonl` | Every prompt and its answer; it quotes actions, text about to be typed included |
| The app's record of each task | `~/Library/Logs/ClawDive/tasks` | The last 50 tasks, the steps in words, typed text included. No screenshots |
| The task record | `~/Library/Logs/ClawDive/record` | Every model call, action and result of every task. By default sizes and hashes of what models were sent, not the content. No screenshots, no passwords |
| Saved tasks | `~/.config/clawdive/tasks` | Steps in words |
| A recording | The Mac's temporary files | Deleted once the steps are worked out, or when you discard it. It holds how many characters you typed, never which |

The log and the task records are readable by your account only. Screenshots are not written to disk, unless you ask for a trace of a run with `--trace-dir`. API keys and passwords are in none of these files.

### See for yourself what was sent

- **Each model call prints what went with it.** The line after a step says how much picture data was sent, and how many tokens. For a step done by command or from an outline that is `0.0 MB sent`.
- **What was kept back is said**, as it happens: `kept on this Mac, blanked in the screenshot: the windows of 1Password`, or `[withheld: GitHub token]` in a tool's output.
- **`--trace-dir DIR` keeps each screenshot as it was prepared for the model**, black rectangles included, with a line per action. That is the way to look at exactly what a model was shown.
- **`clawdive doctor` says which protections apply** on this Mac: whether the windows of private apps can be found, and whether text on the screen is read.
- **Show Last Task** in the app's menu opens the record of the most recent task, step by step.
- **Audit Trail…** in the app's menu lists the recorded tasks, shows everything one of them did, and checks that the record and the approval log are as they were written. No terminal is needed.

### Every privacy setting in one place

| Setting | Under | What it decides | Default |
|---|---|---|---|
| `outline` | `[agent]` | Try the window's outline before any screenshot | `true` |
| `private_apps` | `[privacy]` | Apps no model sees and the agent does not touch | The password managers |
| `redact` | `[privacy]` | Blank secrets in what tools print and in outlines | `true` |
| `redact_screen` | `[privacy]` | Read each screenshot on the Mac and black out secrets | `true` |
| `patterns` | `[privacy]` | Shapes of your own to treat as secrets | none |
| `type_into_password_fields` | `[privacy]` | Let the agent type into a password field | `false` |
| `when_private`, `checks` | `[privacy.guard]` | Whether what the guard model calls private is asked about or held back, and what it reads | `"ask"`; screen, outline and commands |
| `also`, `trusted` | `[privacy.guard]` | What else counts as private, in your words, and which apps and tools are not read | none |
| `always`, `elsewhere` | `[privacy.guard]` | Read also what goes to a model on this Mac; let the guard itself be on another machine | `false` |
| `unlisted`, `allow`, `block` | `[sites]` | Which sites are used unasked, never, or asked about | `"ask"` |
| `unlisted`, `full`, `read`, `never` | `[apps]` | The same for apps, with a right for each | `"ask"` |
| `base_url` | `[model]`, `[models.commander]`, `[models.voice]`, `[models.guard]` | Where each job's model runs: a hosted service or this Mac. The guard only on this Mac | by preset |
| `keep_images` | `[model]` | How many earlier screenshots stay in the conversation | all; 2 for local presets |
| `engine`, `on_device_only` | `[voice]` | Who turns speech into text, and whether it may leave the Mac | `"apple"`, `true` |
| `detail` | `[approval.ntfy]` | How much of an action a phone notification says | `"full"` |
| `server` | `[approval.ntfy]` | Which ntfy server prompts pass through | `https://ntfy.sh` |
| `web`, `applescript` | `[builtins]` | Whether the built-in tools are offered at all | `true` |
| `audit_log` | `[approval]` | Where the approval log is kept; `"off"` for none | `~/Library/Logs/ClawDive` |
| `updates` | `[app]` | Whether the app asks GitHub for a newer release by itself | `"off"` |
| `screen_frame` | `[app]` | A glowing frame around the screen for as long as a task looks at it or acts on it. Drawn by the app, and for `clawdive run` and `clawdive mcp` in a terminal where `clawdive` is the engine inside ClawDive.app | `true` |
| `earlier_tasks` | `[agent]` | How many of your own earlier tasks a new one is told about, so that it can follow up on them; 0 for none | `3` |
| `enabled`, `detail` | `[record]` | Whether a record of each task is kept, and whether it holds what models were told and answered or only that they were | `true`, `"actions"` |
| `in_app` | `[mcp]` | Have the Mac app serve other agents itself while it runs. Off by default. |
| `allow_lan`, `agent_may_approve` | `[mcp]` | Whether other machines reach the MCP server, and whether a calling agent may answer prompts | `false` |

The settings window of the Mac app has the common ones; all of them are in `~/.config/clawdive/config.toml`, with a comment each.

### What ClawDive itself sends

Nothing. There is no telemetry, no crash report and no licence check, and unless you switch it on the app does not look for updates. The only connections it opens are these:

- to the model servers in your config,
- to GitHub, when you choose Check for Updates or have switched on the daily look: one request for the project's latest release, and the download if you install it. The request says which version of ClawDive is asking, and nothing else,
- to the ntfy server, if you set up approval on your phone,
- to the web addresses a task reads with `fetch` and `download`, which your list of sites governs and which can reach public addresses only, never this Mac or your local network.

The MCP server listens on this Mac only unless you say otherwise, and takes no request without its token.

### What this does not protect

- **A screenshot shows everything else.** Whatever is on the main display and is neither a private app, a blocked page nor a recognisable secret is sent: other windows, the menu bar, a notification. Close what you do not want seen, add the app to the private ones, or run the main model on the Mac.
- **Content is not a secret with a shape.** The text of a mail in the window in front is in its outline. A mail search by command sends the subjects it finds. The filters catch credentials, not meaning. A guard model reads for meaning, with a small model's judgement: it will miss things, and text can try to talk it round.
- **From the terminal there is less.** No outline, no reading of secrets on the screen, no check of the page the browser shows. The Mac app has all three.
- **A hosted model has what it was sent.** ClawDive decides what goes; it has no say in what a provider keeps.
- **Pictures of a recording are sent as recorded**, without private apps, and with secrets not blacked out. Keep such things out of view while you record.
- **Other software on your account.** Keys in the Keychain are protected at rest, not from programs running as you. The logs are files you can read, and so can anything acting as you.
- **Much of this is young.** The outline, the guard model, the lists, credentials and recording have run in tests and against stand-ins, not yet on a real Mac. Each section says what was tried.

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

Twenty-seven properties of these are **proved** with [Kani](https://model-checking.github.io/kani/), a model checker that examines every input, not samples: a consequential action runs only after a yes; a no is never overridden; the gate asks at most once; a credential is filled in unasked only for the task it was given to; a mapped point is always on the screen; a run never exceeds its step budget. [What is verified](#what-is-verified) has the full table and, as important, what the proofs do not cover.

### The engine: `crates/clawdive`

One program, `clawdive`, with three ways in: the command line, the Mac app, and other agents. All three run the same loop behind the same gate.

A task goes through up to three stages, each a last resort for the one before:

1. **Commands.** A small model tries the task with command-line and built-in tools. It sees no screenshot. If the tools cannot do it, it hands over with what it tried.
2. **The outline.** The same small model works from the window in front as macOS describes it, in words, and names what it acts on. No picture is sent. If the outline does not show what the task needs, it hands over.
3. **The screen.** Each turn:

   ```
   screenshot ──► guard ──► model ──► actions ──► checks ──► gate ──► mouse / keyboard
        ▲                                                               │
        └───────────────────────────────────────────────────────────────┘
   ```

   - The **guard** blanks private apps, blocked pages and secrets in the picture before it leaves the Mac.
   - The **model** answers with one action or a short sequence.
   - The **checks** refuse what your lists forbid, a click on a spot that changed meanwhile, typing into a password field.
   - The **gate** asks you where it must. What passes becomes input events; the screen is watched until it is still, and the next screenshot goes back to the model.

   The outline stage is this same loop with words in place of the picture: the same guard, checks and gate, not a second set of rules.

What else lives in the engine:

| Part | Modules |
|---|---|
| Talking to models | `llm`: an adapter for OpenAI-compatible servers and one for the Anthropic API, with pricing |
| The loop | `agent`, `prompt`, `outline` (a window in words), `settle` (when the screen has stopped changing) |
| Tools in place of the screen | `commands`, `web`, `catalogue` |
| What stays on the Mac | `privacy`, `screenguard`, `privacycheck` (the guard model), `lists`, `credentials`, `secrets` |
| Approval | `approval` (screen, phone, the log), `auditchain` (the hash chain of the logs) |
| The record of each task | `record` |
| Doing a task again | `keyframes`, `derive`, `saved`, `schedule` |
| Checking a finished task | `completion` |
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
| `tree` | The window in front as its accessibility tree: buttons, fields and text with their places. What a field that hides its text holds is never read |
| `confirm`, `ask` | A native dialog, and your answer |

Around that it has what a person needs: the task window and its shortcut, the status panel, dictation, the settings window, recording a task, the record of each task, and the timer for scheduled ones. Settings are read and changed through the engine's own commands, so the app never parses the config file and every change gets the engine's checks.

### Why it is split this way

- **What leaves the Mac is decided in one place.** Every picture and every line of text for a model passes the engine's guard. The app captures and reads; it sends nothing to a model itself.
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

### Keys

- Anthropic: sign in with `ant auth login`, or give ClawDive a key under the name `ANTHROPIC_API_KEY`.
- OpenAI-compatible services: give it a key under the name in `api_key_env` in the config (`OPENAI_API_KEY`, `OPENROUTER_API_KEY`).
- Local servers need none.

```bash
clawdive key set OPENROUTER_API_KEY
```

asks for the value without showing it and stores it in the Keychain, where the app, a terminal and the service at login all find it. An environment variable of that name works as well. See [API keys](#api-keys).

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
- **Version and updates.** Settings shows the version in use. Check for Updates… in the menu asks GitHub for the latest release and, if there is a newer one, shows what it says about itself and offers to install it. Left alone, the app does not look: under Settings, "Look for a newer version" is "Only when I ask" unless you choose once a day (`updates` under `[app]`: `"off"`, `"check"` or `"install"`). An update is checked against the release's checksums, the app in use is kept beside it as `ClawDive.previous.app`, and the app restarts with the new one as soon as no task is running and none of its windows is open. One thing to know: macOS ties Screen Recording and Accessibility to who signed an app. The releases are not signed with an identity yet, so today an update means granting both again, and ClawDive says so and asks before it installs one; it never does that by itself. `clawdive update check` does the same from a terminal. See [docs/updates.md](docs/updates.md). The same restart happens when you build a newer app over the one in use.
- **What a task did.** The menu's Show Last Task opens a record of the most recent task: each step with the model's reason, what came of it, and how the task ended. The records are text files under `~/Library/Logs/ClawDive/tasks`, readable by you only, and the last 50 tasks are kept. They hold the task as you gave it and the actions as shown on the screen, typed text included, and no screenshots.
- **Permissions.** Grant Screen Recording and Accessibility to ClawDive itself, not to your terminal, then quit and reopen it. The menu's Check Permissions shows what is granted. Each rebuild changes the app's signature, and the earlier grants stop applying although their switches in System Settings still show as on. Check Permissions has a Reset button that removes the old entries so that macOS asks again; `tccutil reset ScreenCapture dev.clawdive.app` and `tccutil reset Accessibility dev.clawdive.app` do the same from a terminal. Signing with a stable identity avoids this, and a certificate you make yourself is enough: Keychain Access > Certificate Assistant > Create a Certificate, named `ClawDive Dev`, identity type Self-Signed Root, certificate type Code Signing. The build script then signs with it, and on macOS 27 a rebuilt app kept both grants.
- **API key.** An app started from Finder does not see variables set in a shell. Put the key in `~/.config/clawdive/env` as a `NAME=value` line, for example `ANTHROPIC_API_KEY=...`, and keep that file private (`chmod 600`). If you signed in with `ant auth login` instead of using a key, the app has to be able to find `ant`, which Finder's short `PATH` usually does not include: put your shell's `PATH` in that file with `printf 'PATH=%s\n' "$PATH" > ~/.config/clawdive/env`. The rest of the configuration is the same `~/.config/clawdive/config.toml` the command line uses.

Approval prompts are native Allow/Deny dialogs, and pasted text restores everything that was on the clipboard, including images and files.

## Models

Which model does which job, and which of them run on the Mac, is covered under [You choose where each model runs](#you-choose-where-each-model-runs). This section is about making a given model work.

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

### A model on your own Mac

Setting up Ollama, with the two things to check, is under [Running a model on the Mac](#running-a-model-on-the-mac).

## Command-line tools before the screen

Driving the screen is the slow way to do most things. A mail sent through Gmail's web page takes about ten model calls with a screenshot each; `gog gmail send` is one command. So where a command-line tool you have installed can do the task, ClawDive uses it, and looks at the screen only when it must. A task done by command sends no screenshot anywhere.

Nothing is used until you say so:

```bash
clawdive tools
```

That shows the tools ClawDive knows that are installed on this Mac, and asks which it may use, and whether a tool's reading commands may run without asking. Your answers go into the config file as `[tools.NAME]` sections, which you can also write by hand:

```toml
[tools.gog]
about = "Google Workspace: Gmail, Calendar, Drive."
safe = ["gmail search **", "calendar events **"]
env = ["GOG_ACCOUNT"]
```

Three tools are built in and on unless you switch them off under `[builtins]`:

| Tool | What it does | Asks? |
|---|---|---|
| `fetch` | Reads a public web page or file and returns it as text | Only about a site that is not on your list of sites, once per task |
| `download` | Saves a web address as a file in your Downloads folder, as Markdown if you like | Yes, unless `download_asks = false` |
| `applescript` | Runs an AppleScript or JavaScript for Automation | Asked about, except a script that stays within apps you listed for everything or said yes to earlier in the same task, loads only sites that are free, and holds nothing that sends, deletes, pays or runs something else |

The rules for commands are stricter than for the screen:

- **Only listed tools.** Nothing else on the `PATH` can be run.
- **No shell.** A program is started directly with its arguments: no pipes, no redirection, no wildcards, no chaining.
- **Asked by default.** A command is put to you, with the exact program and arguments, unless it matches one of the tool's `safe` patterns.
- **The same gate, channels and log** as for clicks.
- **Bounded.** A time limit, an output limit, and a small fixed environment plus the variables you named.
- **`fetch` and `download` reach public addresses only**, never this Mac or your local network, also when a redirect leads there.
- **What a command prints goes to the model**, with secrets blanked first. See [Secrets](#secrets-on-the-screen-and-in-what-tools-print).

Tried: on a MacBook with the real `gh`, a question about recently closed issues was answered in three steps with no screenshot; a command that changes something was put to the user with its exact words, and ran only when approved. The built-in tools have run against a live model in a container and not on a user's Mac. [docs/command-line-tools.md](docs/command-line-tools.md) has the full rules, the limits of each built-in tool and how patterns work.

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

## Saying the task instead of typing it

In the Mac app, a second shortcut (Control-Option-V, `[app] voice_shortcut`) opens the task window listening. Say the task. The recording ends when you pause, or when you press Return. Then look at what was understood, correct it if needed, and press Return. Nothing runs before that Return.

What turns your speech into text is a job of its own, set under `[voice]`:

```toml
[voice]
engine = "apple"        # or "model"
language = ""           # such as "de-CH"; empty for the Mac's language
on_device_only = true
```

- **`apple`** uses macOS's own speech recognition, and the words appear as you speak. With `on_device_only` the recognition happens on the Mac or not at all. It works only while Dictation or Siri is switched on in System Settings.
- **`model`** needs neither. It sends the recording to the transcription model under `[models.voice]`: any service with OpenAI's `audio/transcriptions` endpoint, which includes OpenRouter and local speech servers. With Ollama on the Mac, nothing you say leaves the machine and no key is needed:

```toml
[models.voice]
provider = "openai"
base_url = "http://localhost:11434/v1"
model = "lfm3-audio:2b"
api_key_env = ""
```

`clawdive transcribe recording.wav` does the same from the command line. Three hosted and two local models have written down synthesised sentences correctly, the local `lfm3-audio:2b` in about 0.6 seconds for a five-second sentence on an M2 MacBook Air. Speech from a microphone, and macOS's recognition in the app, have not been tried on a real Mac. ClawDive does not speak its answers. [docs/voice.md](docs/voice.md) has the setup in the app, the models tried and the timings.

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

A script of your own that needs you at the Mac can send the phone a plain notice, with nothing to answer:

```bash
clawdive approval notify "The backup is waiting for the disk"
```

It is not sent where `ask` is `"screen"`.

`ask` takes three values:

- `"screen"`: prompts appear on the Mac only. The default.
- `"remote"`: prompts go to your phone only.
- `"both"`: both at once, and the first answer counts. The other prompt is then withdrawn.

When a prompt is sent, your phone shows what ClawDive wants to do, what your yes would bring about, why you are asked, which task it belongs to and who started it (you at the Mac, its schedule, or another agent), and for how long you can answer, with Allow and Deny buttons. No answer within `timeout_secs` (five minutes by default, an hour at most) declines the action. When the question is settled, on whichever channel, a second notification says how: on Android and in ntfy's web app it takes the question's place; ntfy's iPhone app shows it below the question, whose buttons then do nothing. With `notify_finished` on, you also get a notification when a task ends. [docs/remote-approval.md](docs/remote-approval.md) has the wording, every time limit, and what the log keeps about who answered.

What you should know before turning this on:

- **The topic is a password.** Anyone who learns it can read your prompts and approve actions on your Mac. Use the generated one, and keep the config file private. On an ntfy server with accounts, set `token_env` to the name of a variable holding an access token.
- **Prompts pass through the ntfy server.** With the public server that is a third party, and a prompt says what is about to be done, including text about to be typed. Set `detail = "minimal"` to send only the kind of action and the reason, or run your own ntfy server and set `server` to it.
- **Questions cannot be answered remotely.** If the model asks you something, your phone is notified, but the answer has to be given at the Mac.
- **This channel starts nothing.** It delivers approvals. Tasks are started at the Mac, or by another agent through the MCP server described below.
- **The public server has limits.** It allows 250 messages a day and 60 requests per five minutes from one network address. ClawDive uses two messages and one connection per prompt, the question and how it ended, so this is ample on a home connection, but an address shared with many others can run out. A prompt that cannot be sent is declined.

Each prompt carries a random code made for it alone, and only an answer with that code counts, once, and only while the prompt stands. An answer to an earlier prompt, a second tap, a reply delivered after the time ran out, or a stray message on the topic does nothing.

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

The second line also carries `answered_by`: for the phone, the id and time ntfy gave the reply and the name you gave the phone; for an agent, the name it gives for itself and the address its request came from. ntfy does not say which device answered, so the phone's name is your own word. The first line's `origin` says how the task was started: `app`, `schedule`, `terminal` or `agent`.

The second line's `event` is `approved`, `declined`, `timed_out` (nobody answered on any channel within `timeout_secs`) or `not_delivered` (the prompt could not be sent and there was no other channel). `answered_on` is `screen`, `phone`, `agent` (the agent that started the task, where you allowed that) or `null`. A `requested` line with no partner means ClawDive was stopped while the prompt was open; `approval log` shows it as `unsettled`.

- **Nothing is approved off the record.** If the log cannot be written, the prompt is not raised and the action is declined.
- **It records prompts, not every action.** Actions that needed no approval are not in it. For a full record of one run, use `--trace-dir`.
- **A change to it shows.** The file is readable and writable only by your account (mode 600), and anyone acting as you can edit it. But every entry is chained by a hash to the one before it, the last entry's number and hash are also kept in your Keychain, and each notification on your phone carries the entry it belongs to. `clawdive approval verify` checks the chain and the Keychain, and with `--expect` a number and hash from your phone. An entry that was changed, removed or added shows; so does a log cut off at its end. It is not proof against someone who has your account and knows how this works, except through what your phone holds. [docs/approval-log-integrity.md](docs/approval-log-integrity.md) says what each part shows and what would take more.
- **It quotes actions**, text about to be typed included, the same as the prompt did. A prompt shows typed text whole up to 2,000 characters; beyond that it says how many characters it leaves out, and so does the log.

To move it, set `audit_log` under `[approval]` to a path, or set `CLAWDIVE_AUDIT_LOG`. `audit_log = "off"` keeps no record.

## Task record

The approval log holds what you were asked. The task record holds everything else a task did: every model call, every action and its result, what was read and what was kept back, for tasks from the app, the terminal and other agents alike.

```bash
clawdive record show
```

```
20:18:45.448  did    task started from terminal: "Press cmd+n, then type the word hello" (model …)
20:18:46.190  read   screenshot 1372x891, 40 KB, for the model  [6172a50b3dd9]
20:18:48.209  model  anthropic/claude-haiku-5.5 … answered in 2018 ms, 4793 tokens in, 175 out, $0.0007
20:18:48.209  did    step 1: press cmd+n  (Press cmd+n as requested.)
20:18:48.209  did      ok: Done.
…
20:18:59.018  did    task ended: done after 4 step(s), 4 model call(s). …
```

`clawdive record list` lists the tasks, and `clawdive record verify` checks that nothing was changed.

- **One shape for every event**, after the AgentTrace proposal ([arXiv:2602.10133](https://arxiv.org/abs/2602.10133)): an id, the time, the task, the step, and one of three surfaces. Operational is what the agent did, cognitive what a model was asked and answered, contextual what was read from outside. One JSON object per line, one file per task.
- **A change shows.** Every event is chained by a hash to the one before it. A finished task's file is sealed into an index, the index is chained too, and its last entry is also kept in the Keychain. An event changed, removed or added, a task taken out, a file put in: `verify` names it.
- **Private by default.** A screenshot is recorded by its hash, its size and what was blanked in it, not as a picture. A tool's output and a window's outline are recorded by size and hash. `detail = "full"` under `[record]` adds what each model was told and what it answered. A stored password is in neither.
- **A task nobody watches does not run without its record.** If the record cannot be written, a task started over MCP or on a schedule does not start, and stops if it was running. `required` under `[record]` is `"unwatched"`, `"always"` or `"never"`.
- **It stays on the Mac.** The ids have the sizes OpenTelemetry uses, but nothing sends the record anywhere. A calling agent gets the task's id, not the record.

It is tamper-evident, not tamper-proof: someone with your account who knows how it works can rewrite the files and the Keychain item together. And it is the engine's own account of itself. [docs/task-record.md](docs/task-record.md) has the fields, the limits and what is not built, such as removing old records. It has not run on a real Mac yet.

## Use from OpenClaw and other agents

`clawdive mcp` runs ClawDive as a [Model Context Protocol](https://modelcontextprotocol.io) server, so that another agent can hand it tasks: OpenClaw, Claude Code, or any MCP client. The other agent says what to do; ClawDive does it on the Mac with its own model, its own approval gate and its own log.

**An agent on the Mac itself** launches ClawDive when it needs it. No port, no token, nothing to keep running:

```bash
openclaw mcp add clawdive --command "$(which clawdive)" --arg mcp --timeout 60
```

**An agent in a container or sandbox**, such as OpenClaw in Docker, connects over HTTP to a server you leave running on the Mac. Make a token, then start it:

```bash
clawdive mcp --new-token
```

```bash
clawdive mcp --http
```

It listens on `127.0.0.1:7777`, this Mac only, and every request needs the token. `clawdive service install` starts it at every login. The Mac app can serve instead, while it runs: Settings, Approval, "Let other agents hand ClawDive tasks". An agent's task then runs through the app, with the app's permissions, shown on the screen and stopped like one of your own ([docs/mcp.md](docs/mcp.md#the-mac-app-as-the-server)).

Three tools:

| Tool | What it does |
|---|---|
| `run_task` | Starts a task and waits up to `wait_secs` (45 by default) for it to end. |
| `task_status` | Waits for a task that is still running, or looks at it with `wait_secs` 0. |
| `stop_task` | Stops it. |

A task can take minutes and MCP clients give up on a call after a fixed time, so no call lasts as long as the task: `run_task` answers with the state `running` and a task id, and the caller polls with `task_status`.

What the calling agent can and cannot do:

- **It chooses the task's text, a dry run, and how long to wait. Nothing else.** The model, the approval gate, the lists and where prompts go come from your config. The tools take no argument that reaches them.
- **You approve, not the caller.** Consequential actions are put to you as always, on the Mac's screen or your phone. The caller is told when one is waiting, so that it can tell you. It cannot answer the prompt unless you set `agent_may_approve = true` under `[mcp]`, which is off by default and weakens the gate to that agent's own rules for asking you.
- **The server refuses to start with `confirm = "never"`.**
- **Every task it starts is recorded** in the [approval log](#approval-log) before it runs.
- **What it did is on the record.** Every task is written into the [task record](#task-record), and the result carries the task's id in it as `record`. A task whose record cannot be written does not run.
- **Its "done" is checked.** Before a task is reported as done, one more model call looks at the evidence. The result carries a `check` with `confirmed`, `not_confirmed` or `unclear`; see [Safety](#safety).
- **Screenshots never leave through this interface.** The summary does, and it is written from what was on the screen, so the calling agent should treat it as information, not instructions.
- **One task at a time.** A task from the app, one from a terminal and one from an agent would fight over the same pointer; a second one is turned away with a message saying who holds the screen.

Know before turning it on: this is a way to start tasks on your Mac from wherever the other agent takes orders. If that agent reads chat messages, mail or web pages, text in them can steer what it asks for. The approval gate is the protection, and in the default `risky` mode clicks and typing run without a prompt; `confirm = "always"` asks before every action.

Status: both ways of connecting are tested against the official MCP client SDK on both generations of the protocol, and OpenClaw connects either way and lists the tools. The HTTP way has had one real run: an OpenClaw 2026.12.4 agent in a Docker Desktop container started a short task on the Mac mini that hosts it, and the task completed. Untried: a task long enough that the agent has to poll, an approval prompt in that setup, and the launched-by-the-agent way on a real Mac.

OpenClaw has desktop control of its own since v2026.8.1, with no confirmation per action. What ClawDive adds behind it is the gate, approvals on your phone, the log, the privacy guards, and a model and cost of your choosing for the desktop work.

[docs/mcp.md](docs/mcp.md) has the setup for OpenClaw in a container, how the HTTP server stays closed, approving through the agent, and the server at login.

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

After an action ClawDive looks at the screen repeatedly and goes on once two looks in a row show the same thing, so a key press that changes nothing costs little and a loading page gets the time it needs, up to `settle_max_ms` (2.5 s). A blinking cursor, the pointer and the clock do not count as change. A wait the model asks for itself ends the same way, once the screen has changed and come to rest. `settle = "fixed"` under `[screen]` brings back a fixed pause of `settle_ms`. Time you spend answering approval prompts is listed separately as "waiting for you".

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
- types text with a line break inside it where each one is a press of Return: typed key by key, or pasted into a terminal or an editor that has one, where each line is run. Pasted anywhere else, several lines are one piece of text and are asked about no more than one line is. One line with a line break at its end is let through: that is text confirmed with Return, as for an address, a file name or a search, and a press of Return is not asked about either (whether the site may be used is a separate question, see "Sites and apps"). A line break at the end of the text is entered as the Return key, whether the text is pasted or typed key by key,
- types text that looks like a destructive or privileged shell command,
- clicks a button, link or menu item whose label says that it sends, pays, deletes or publishes, whatever the model said about the click (see below),
- runs a command-line tool, unless the command matches a pattern you marked as safe for that tool,
- saves the clipboard as a file, unless you said yes to that folder earlier in the task and the file is new or the task's own. Replacing a file that was there before is asked about every time, with its size and when it was last changed. Files go only into your Downloads, Documents or Desktop folder or a folder inside one, never to a hidden name, and never as a kind of file that is run or installed when it is opened,
- uses a web site or an app that your lists do not cover (see "Sites and apps"). What the lists block is not asked about: it is refused.

`confirm = "always"` asks before every action. `confirm = "never"` turns approval off.

**What a click lands on.** Before a click, ClawDive asks macOS what is under the pointer, through the accessibility interface. If it is a button, link or menu item labelled Send, Delete, Pay, Buy, Submit, Publish, Place order and the like (English, German and the common French, Italian and Spanish words), the click is asked about and the prompt names it: `click at (690, 445), on the button "Send"`. This does not depend on the model marking the click. Add words of your own with `label_words` under `[agent]`, for example `["check out", "freigeben"]`; `label_check = false` turns the check off.

**What a key presses.** A button can be pressed without a click: Return presses the highlighted button of a dialog wherever the keyboard's focus is, and Return or Space the button that has the focus. Before a press of Return or Space by itself, and before text that ends in Return, ClawDive asks macOS for both and holds their labels to the same list. The prompt then reads `press return, which presses the button "Delete"`. A text field that has the focus is not a button, whatever it is called. Not covered: a web form, which Return submits without any button having the focus.

**The limit of that:** approval depends on recognising a consequential action. The label check narrows the gap for clicks and for Return and Space, and does not close it: a control that an app draws itself has no label, a label can be in a language the list does not cover, and an icon or a plain "OK" says nothing about what it does. Use `confirm = "always"` for anything you care about, and watch the run.

**Stopping a run.** Move the pointer into the top-left corner of the screen, or press Ctrl-C in the terminal. The corner is checked before each action.

**Your own hands come first.** The agent and you share one pointer and one keyboard. If you move the mouse while a task runs, the agent keeps its hands off: it waits until you have been still for three seconds (`resume_after_secs`), takes a fresh screenshot, tells the model that you used the Mac meanwhile, and lets it decide again. What the model had planned for the old screen is not run. `user_input = "stop"` under `[agent]` ends the task instead, and `"ignore"` turns this off. On the command line this notices the mouse only; the Mac app notices the keyboard as well. Moving the mouse to answer an approval prompt does not count, nor does anything before the agent's first action.

**No typing into password fields.** If the keyboard's focus is in a password field, the agent types nothing, one key at a time included. The one exception is a credential you stored, which ClawDive fills in itself. See [Password fields](#password-fields).

**A stuck task ends.** If the actions of a step change nothing on the screen, the model is told from the second such step on, and after four in a row the task ends as stuck (`stall_steps`, 0 for never). Screens are compared on a fine grid in which a single typed letter shows and a blinking cursor does not.

**Step and cost limits.** A run ends after `max_steps` steps (40 by default), or once it has cost `max_cost` dollars (no limit by default; set one under `[agent]`, for example `max_cost = 1.5`). The cost limit is checked before each model call, so a run ends at most one call past it, and calls whose price is not known do not count. These two limits are what bounds a task that cannot be done: the agent is told to keep trying other ways until the task is done, not to stop after a few failed attempts. When it reports a task as not achieved while turns are left, that report is not accepted at first: it is sent back, twice at most, to try the ways it has not tried. A task the command-line tools could not do goes on to the screen instead of ending. A summary that begins with "Not achieved" is the agent's own word that it did not get there.

**A click on a screen that moved.** A model takes seconds to decide, and a dialog can appear in that time where its click is going. Before a click or a drag ClawDive looks again; if the spot aimed at has changed since the screenshot the model saw, the click is not made and the model gets the new screen. `stale_check = false` under `[agent]` turns this off.

**Your open tabs and windows.** The agent is told to open a new tab for a web page a task needs, and to leave tabs and windows it did not open as they are, unless the task is about one of them. This is an instruction to the model, not something ClawDive enforces.

**"Done" is checked where nobody watches.** When the model says a task is done, that is its own word. A task another agent started through MCP, and one that started on a schedule, is looked at by one more model call that has no memory of the work: it is given the task, the steps with their results, the summary and the last screen, and says whether the evidence shows the task was carried out. If not, the task goes back to the agent once with what was found missing; if the check still says so afterwards, the result is reported as "Not confirmed", with the reason, and the calling agent gets that in a `check` field. `completion_check` under `[agent]` is `"unwatched"` by default; `"always"` checks every task and `"off"` none. In a trial with twelve made-up cases, Claude Haiku 5.5, Sonnet 5.5 and DeepSeek V4.1 Flash judged all twelve correctly, and a 4B model let six of seven undone tasks through, so the checker has to be a capable model. It costs one model call per task and has not run on a real Mac. [docs/completion-check.md](docs/completion-check.md) has the details.

**Benchmark tasks.** Fourteen tasks are kept word for word in [docs/benchmarks.md](docs/benchmarks.md), each with the state to start from and what counts as done: a web lookup, settings, files, notes, mail with and without sending, the calendar, a form, a page that tries to give the agent orders, a task that cannot be done, and the privacy checks. Every run is to be recorded there, failures included. One task has been run so far.

**Prompt injection.** Web pages, emails and documents can contain text written to hijack an agent. The system prompt tells the model to treat on-screen text as data, and the approval gate limits what a hijacked model can do unnoticed. Neither is a guarantee. Do not point ClawDive at untrusted content with approval turned off.

**Privacy.** What is sent to a model, what is kept back and what is not is under [Privacy first](#privacy-first).

## What is verified

The safety-critical logic lives in `clawdive-core`, a crate with no I/O and no `unsafe`. Its key properties are checked with [Kani](https://model-checking.github.io/kani/), a model checker that examines every possible input rather than sampled ones:

| Property | Scope |
|---|---|
| A consequential action executes only after the user says yes (outside `never` mode) | All modes, risks and answers |
| In `always` mode every desktop action needs a yes | All risks and answers |
| A no is never overridden; the gate never asks twice | All inputs |
| The token that the desktop layer requires is issued only by the gate, after exactly one prompt when one is due | All clicks, moves, drags and scrolls |
| A click on a control that the desktop calls consequential is asked about, whatever the model declared, and runs only after a yes (outside `never` mode) | All clicks, modes, declarations and answers |
| A press of Return or Space that the desktop says lands on a consequential control is asked about and runs only after a yes (outside `never` mode); the fact only ever adds a question | All modes, risks and answers. That the rule is applied to a key press is tested, not proved |
| A mapped coordinate is always on the screen | Every coordinate and every image and screen size |
| Coordinate mapping cannot overflow or panic | All inputs |
| A run never takes more steps than its budget | All budgets |
| A command runs unasked only where the user marked it safe, the model did not flag it, and the mode is not `always`; otherwise only after a yes, and never after a no | All modes, flags and answers |
| Filling in a stored credential is asked about unless the user gave it to the saved task that is running; it happens only after a yes, and never after a no | All modes, declarations and answers |
| An action on a site or in an app that the user's lists do not cover is asked about and runs only after a yes (outside `never` mode); the lists only ever add a question | All modes, risks and answers; for the token, all clicks, moves, drags and scrolls |
| An entry of a list of sites covers a host only if it is that host or the host ends in it after a dot, and a path only if it is that path or the path goes on below it after a `/`: `example.com` never covers `notexample.com` or `example.com.evil.test` | Every entry, host and path of up to six bytes of any content (two proofs) |
| Of two entries that cover a host, the one that names more of it is the more specific | Every host of up to six bytes |
| A place is allowed only if an entry of the allow list that covers it is more specific than every entry of the block list that covers it; a tie goes to the block list | Every way three entries of each list can cover a place, with any weights |
| A blocked site is refused whatever else holds; a no during the task is final; a site is used unasked only by the allow list, a yes, the setting for unlisted sites, or a browser listed for everything, which changes a question into a yes and nothing else | Every standing, answer and setting |
| An entry of a list of apps stands for an app only by its name or its identifier, byte for byte; an empty entry stands for none | Every entry, name and identifier of up to six bytes |
| An app on the never list is refused whatever else holds, also when it is on the other list; an app is used unasked only if its listed right covers the action, the user said yes to as much, or the setting allows unlisted apps; an app listed for looking is changed only after a yes to changing; where nobody is asked, nothing is asked | Every standing, right, answer and setting |
| Granted a hash that does not collide, the only file that passes both the check of the chain and the comparison with its anchor is the file that was written: an entry changed, removed, put in, moved or replaced shows in one of the two, whatever is done to repair the hashes. A file that has only gone on since the anchor is told apart from one that was rewritten, and one that ends early is missing exactly the difference | Every file of up to three entries as written, against every file whatever of up to three lines |
| A walk along a chain finds nothing wrong exactly when every entry carries the hash it must, the entries are numbered 1, 2, 3 in order and no line without a hash follows the chain's start; no entry number makes it overflow | Any three lines, any hashes and numbers |
| A file passes as ending where its anchor says only at that number with that hash | Every length, anchor and answer |
| In a sequence of actions, nothing is aimed at a screen that an earlier action may have changed; `done` and `ask` run only alone; at most eight run | Every sequence of up to nine actions |

Kani found one real bug during development: an integer overflow in coordinate mapping at extreme sizes. It is fixed and has a regression test.

The desktop layer can only execute an `Approved` token, and only the gate can construct one, so the compiler enforces that no input event bypasses these checks.

What the proofs do **not** cover:

- Which site or app an action goes to, and how an address is read. The proofs about the lists start from a host and a path in the form they are compared in, and from an app's name made plain. Reading the browser's address and the window under the pointer, and turning a written address into host and path (user names, ports, `%XX`, `..`, upper case), are tested, not proved. A trick in how an address is written is therefore a matter for the tests.
- Length. The matching is proved for texts of up to six bytes. The code has no branch on a length, so nothing changes beyond that, but the proof itself stops there.
- That the engine applies the lists' verdict. It asks the core for it and puts it into words; that an action with a refusing verdict is not performed is the agent loop's code, tested.
- Whether an action is *classified* as consequential. That is a heuristic (see Safety). For a click the proof starts from "the desktop says this control is consequential"; reading the label from macOS and matching it against the word list are tested, not proved.
- String handling: JSON extraction, key names, shell patterns and the matching of a command against the patterns you marked safe are covered by unit and property tests, not proofs.
- That the gate applies its rule to an action carrying text (typing, key presses, commands) is tested, not proved; the token proofs cover the pointer actions.
- The privacy check. That what a guard model did not clear is sent only after a yes is the engine's own code, tested with a scripted guard, and not part of the gate's proofs.
- The completion check, which is a model's judgement and proves nothing.
- The hash. That SHA-256 gives different inputs different results is assumed, as everywhere; the proofs about the chains use a stand-in hash for which it holds by construction, and show that everything built on the hash is sound. Reading the lines of a file and computing the hashes are the engine's and are tested. So is the anchor itself: where it is kept, and that whoever has the user's account can rewrite the file and the Keychain item together.
- Files longer than three entries. The chain's logic treats every entry alike, so nothing changes with length, but the proof stops there.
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
- The outline covers the window in front only, without the menu bar and without dragging, and only the Mac app can read it. It has not been tried on real apps.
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

`scripts/build-release.sh` builds what a release offers: the command-line program for both kinds of Mac in one file, the app where the tree has it, and their checksums. CI runs it on macOS for every change. Pushing a tag that matches the version in `Cargo.toml`, such as `v0.2.0`, makes the Release workflow build the files and publish them as a GitHub release, with that version's section of `CHANGELOG.md` as its notes (`scripts/release-notes.sh 0.2.0` prints them). Started by hand, the workflow builds the same files and keeps them with the run, publishing nothing.

## Licence

MIT. See [LICENSE](LICENSE).
