# Roadmap

Where ClawDive is going, where it stands, and what is open. Last updated 19 December 2026.

## End state

A desktop agent for macOS that feels immediate and works with any model. It covers the ground of Skydive, Freefall and the computer-use features of Claude and OpenClaw, and differs from them in three ways: which model does which job is the user's choice, the user controls what leaves the Mac, and tasks and approvals travel over whatever channel suits the user.

- **Latency decides whether this works.** Each action should follow the last without a noticeable wait. This is the main criterion; the rest serves it.
- **Two ways in, both on a keyboard shortcut.** Dictate the task by voice, or type it into a small window that appears over whatever you are doing, like Spotlight.
- **Streaming audio and video** between the Mac and the model, in place of one screenshot per request.
- **Any model, and a different one for each job.** Hosted or local, including OpenRouter and Ollama. A small fast model decides and runs commands; a vision model drives the screen only when that is needed; a local one guards what leaves the Mac.
- **The cheapest route to the goal.** Driving the screen is the slow and expensive way to do most things. Where a command-line tool the user has installed can do the task, ClawDive uses it, and looks at the screen only when it must.
- **Two pointer modes.** A separate agent pointer that leaves the Mac's own pointer free while the agent works, and the current mode in which the agent drives the real pointer. The user picks.
- **Safe by construction.** Consequential actions need approval, and the rules that enforce that are machine-checked.
- **Cost in view.** Every task shows what it used and what it cost.
- **Private by default.** Nothing sensitive on the screen, such as a password, an API key or a private chat, leaves the Mac for a hosted model. A check that runs on the Mac decides before each screenshot is sent.
- **Approval from anywhere.** When an action needs a yes, the question reaches the user wherever they are, not only on the Mac's screen: the Mac may have no screen, or the user may be away from it.
- **Any channel in.** The command line, the Mac app, and other agents through MCP, with approvals on the screen, the phone or, where the user allows it, through the agent that asked. Built since: the app can be the MCP server itself (`[mcp] in_app`), so that an agent's task runs through the app, on its permissions and in view. Not yet run on a real Mac.

## Where it stands

ClawDive today is a Mac app and a command-line tool around one engine. A task is first tried with command-line and built-in tools, by a small model, and goes to the screen only if they cannot do it.

What has been confirmed, and how:

| Area | Status |
|---|---|
| Runs on a real Mac | Yes, on one MacBook Air with macOS 27. The app's test plan passed there on 20 December 2026: tasks from the task window, settings, the label under a click, private apps left out, secrets blacked out, a spoken task with a local voice model, the pause when the user takes the mouse, and no typing into a password field |
| Claude on the Anthropic API | Used for all hands-on runs (Claude Opus 5.5) |
| OpenRouter | Four models completed a short task against the live service, with the mock desktop |
| Ollama | One local model completed a short task against a live server, with the mock desktop |
| Safety gate, command rule, lists of sites and apps, the chain of the approval log and the task record, coordinate mapping, step budget, action sequences, writing a file | 28 Kani proofs |
| MCP server | Official MCP client SDK 2.4.0 ran tasks over both protocol generations, launched directly and over HTTP; OpenClaw 2026.9.2 connected both ways and listed the tools. One real run over HTTP: an OpenClaw 2026.12.4 agent in a Docker Desktop container started a three-step task on its Mac mini host, which completed |
| Other models | Fifteen open-weights models tried through ClawDive for clicking, commands and a planted instruction; see [docs/open-weights-models.md](docs/open-weights-models.md) |
| Not yet on a real Mac, from the night of 22 December 2026 | The audit window in the app (Audit Trail…), and the app serving other agents itself (`[mcp] in_app`): the engine's side is tested against a stand-in for the app, the app's side compiles in CI |
| Not yet on a real Mac | Everything built on the night of 20 December 2026: the built-in tools `fetch`, `download` and `applescript`, waits that end early, the check before a click, `clawdive calibrate` |
| Everything else | About 360 tests on Linux and macOS in CI |

The one full measurement so far, a ten-step task in Notes with Claude Opus 5.5:

| | Seconds | Share |
|---|---|---|
| Model replies (10 calls, 2.2 s average) | 21.8 | 64% |
| Pauses after actions (fixed 0.7 s each) | 6.3 | 18% |
| Screenshots | 3.4 | 10% |
| Actions | 2.5 | 7% |
| **Total** | **34.1** | |

It cost about $0.15 at list prices. A prompt problem, since fixed, made that task take ten steps where five would do, so treat the totals as an upper bound and the shares as the useful part.

## The command line before the screen

**Status: built, and used once on a MacBook with a real tool (`gh`).**

Sending a mail through Gmail's web page took ClawDive about ten model calls with a screenshot each, three approval prompts, and most of a minute. `gog gmail send` does it in one command. Where a command-line tool the user has installed can do the task, that is the faster, cheaper and more private route: no screenshot leaves the Mac at all. See "Command-line tools before the screen" in the README.

What exists:

- **The user's list.** `clawdive tools` finds the tools ClawDive knows on this Mac (seven so far: gog, gh, remindctl, things, himalaya, memo, shortcuts), asks which may be used, and for each whether its reading commands may run unasked. Nothing is used before that. Other programs can be added by hand.
- **A first call without a screenshot.** The task and the tool list go to the *commander*. Its first reply runs a command or hands over to the screen; there is no separate routing call.
- **The gate covers commands.** A command asks unless the user marked it safe; the rule is in the core and proved for every mode, flag and answer. Commands run without a shell, only from the list, with a time limit, an output limit and a small environment.
- **Handover.** The screen stage is told what was tried and why it has the task.
- **One model per job**, so far two: `[models.commander]` for this stage, `[model]` for the screen.

What one live run showed, with a small hosted model (Claude Haiku 5.5 through OpenRouter) as commander, a stand-in `gog` and the mock desktop:

| Task | Result | Time | Model calls |
|---|---|---|---|
| "Do I have unread mail from Sam?" | Searched by command, read the tool's help once, answered. No screenshot. | 5.4 s | 4 |
| "Open Notes and make a note" | Handed over to the screen on its first reply. | 1.4 s to decide | 1 |
| "Send Sam a mail" | One command, flagged as consequential, put to the user. | 3.7 s | 2 |

The first real run, on a MacBook with the real `gh` and the main model (Claude Opus 5.5) doing both jobs: "What issues were closed in the past 24 hours?" was answered correctly in three steps and 15.6 seconds of model time, for $0.07, with no screenshot. The first decision took 3.4 seconds. It spent one command asking GitHub for the time, which the model is now told at the start, and it used `gh search`, which was missing from the reading commands and has been added.

The same question again after those two fixes, with Claude Haiku 5.5 as commander and `gh` allowed to read unasked: two steps, 7.7 seconds in all (6.3 of them the model), $0.0014, no prompt and no screenshot. Against the first run that is a sixth of the time and a fiftieth of the cost. The list of issues was right; the cutoff time the small model stated in its summary was off by an hour, though it had applied the right one. A smaller model is faster and cheaper, and it makes slips like that.

A third run asked for a comment on an issue. The command was put to the user with its exact words, the user declined, nothing was posted, and the model reported that without trying another way: 2.4 seconds of model time in two calls. Run again and approved, the comment was posted, in 7.5 seconds of which 4 were the user's.

Across these runs the first decision took 1.2 to 2.6 seconds with the small model, not the half second hoped for. That is what a screen task now pays when tools are listed. Turning the commander's reasoning down, or a faster model, should shorten it; neither has been measured.

### Jobs and their models

| Job | Needs | State |
|---|---|---|
| Commander | text only, fast | built; `[models.commander]`, else the main model |
| Operator | vision | built; `[model]` |
| Privacy check | runs on the Mac | layers 1 and 2 built without a model (app list, text shapes); layer 3, a local model that reads for content, is built and not yet run on a real Mac. See "Keeping sensitive data on the Mac" |
| Voice | speech to text for dictated tasks, and speech back if replies are spoken | speech to text built: macOS's own recognition, kept on the device, or a transcription model under `[models.voice]`. Spoken replies are not built |

### Built in since: fetch, download, applescript

The first recorded benchmark run took 33 steps on the screen for something that is three requests: find the podcast's feed, find the transcript's address in it, save it. The command stage had no tool that reads a web page. It now has `fetch` and `download`, and `applescript` for apps that can be scripted, which is how Claude does much of its work on a Mac (see [docs/computer-use-landscape.md](docs/computer-use-landscape.md)).

Open on these:

- None has run on a user's Mac. The benchmark task has not been repeated with them.
- The Automation prompt macOS shows for a script that addresses an app has not been seen, and the app's bundle got its usage description for it untested.
- A search by `fetch` depends on a search engine answering a plain request. A proper search tool, with a provider the user chooses, would be surer.
- `applescript` always asks. Scripts that only read ("what is the address of the front tab") could be let through by a list of the user's own, as `safe` patterns do for tools.
- Every task now begins with a decision by the command model. With no `[models.commander]` set, that is the main model and costs a few seconds.
- An allowlist of sites (idea 1 below) would apply to `fetch` and `download` as to the browser.

### Still open

- Secrets in command output are blanked by shape before the output goes to the model (keys and tokens, private keys, passwords as name and value, one-time codes, card numbers, and the user's own patterns). It does not understand content: a password in a sentence or a private message passes. The local guard model described under "Keeping sensitive data on the Mac" now reads a tool's output too, where the user has set one up.
- The same blanking runs over text read in a screenshot, where the desktop can read it (the Mac app). See "Keeping sensitive data on the Mac".
- The Mac app asks the tools question in its settings window, which opens by itself the first time tools are found. Like the rest of that window it has not been seen on a Mac.
- How well a small model uses a tool it has only a usage summary for. In the live run it read the tool's help once and then guessed a subcommand that was not in the summary.
- Whether asking by default produces too many prompts in practice. The line-break rule did, and was loosened only after real use showed it.
- Tools that need their own sign-in, and where their credentials live when ClawDive is started by another agent. A tool gets only the environment variables named for it.
- The screenshot for the screen stage is taken when that stage starts, not in parallel with the first decision. Doing both at once would save about a third of a second on screen tasks.
- Whether to fire the screen model's first call in parallel with the commander's, trading a wasted call and a screenshot sent for nothing against the decision's delay.
- More tools in the catalogue, each with its reading commands checked against its documentation.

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
- Each action in a sequence is followed by the wait for the screen to settle (item 2). Whether that is enough between two actions on a real Mac is untested.
- `open_app` waits until the app is in front before the next action runs. Its first run on a real Mac, from the command-line server on a Mac mini on 24 December 2026, showed a fault: Chrome had not come to the front after the 4 seconds allowed, the action was reported as done all the same, and the keys that followed in the same call were aimed at Terminal (the gate asked, and named Terminal). Since then an app that is not in front is asked once more and given 10 more seconds, and one that still is not there fails the action, which ends the call and has the model look at the screen. Why Chrome stayed behind is not known: a slow start, or macOS not handing over the focus. The fix has not run on a real Mac.

### 2. Screen-settle detection

**Status: built. A simple task has run with it in the Mac app; what it saves there has not been measured.**

After an action the engine looks at the screen repeatedly and goes on once two looks in a row show the same thing, up to `settle_max_ms` (2.5 s by default). The last look is the screenshot the model gets, so a settled screen costs no extra capture. `settle = "fixed"` keeps the old fixed pause.

Looks are compared as a 64 by 40 grid of average brightness, which answers the two questions this item started with:

- What never stops but does not matter, such as a blinking text cursor, the pointer and the clock, changes a handful of cells. Up to 0.4% of the grid counts as a still screen.
- A small region that keeps changing, such as a spinner or an animated banner (up to 6% of the grid), is let go after three looks in a row. A screen that keeps changing all over, such as a video, is given up on at `settle_max_ms`.

Two captures that are the same bytes are the same screen and are not decoded. Otherwise a look at a 3024 by 1964 screenshot costs about 60 ms on top of the capture (measured on a Linux build with a generated image; a real screenshot will cost somewhat more).

**Still open.**

- No measurement on a real Mac. On the command line a capture launches `screencapture`, which took 0.25 to 0.34 s each in the hands-on runs, so two looks cost about what the fixed pause did and the gain is mostly the capture that is no longer repeated. In the app, which captures in-process, the gain should be larger. Neither is measured.
- The thresholds are judgment, not data. They need a run against real pages, in particular ones with video or animated advertising.
- A page that loads in stages can look still between two stages. The first look comes 120 ms after the action and the second 150 ms later; a page that has shown nothing new in that time is taken as settled.

### 3. Accessibility-label check on clicks

**Status: built, and seen working in the Mac app: the approval prompt named the button under the click.**

Before a click the engine asks the desktop what is under the pointer. A button, link or menu item whose label says that it sends, pays, deletes or publishes is asked about, whatever the model said, and the prompt names the control. The word list covers English and German and the common French, Italian and Spanish words; the user can add words and can turn the check off.

- The rule is in the core and is proved: for every click, mode, declaration and answer, a click on a control the desktop calls consequential runs only after a yes.
- The lookup is the desktop's. The command line reads it from the macOS accessibility interface directly; the app answers a new `inspect` request. A host says in a `hello` message that it can answer, so a host written before the request existed is not left waiting.
- The text of a button on a web page is often an element of its own inside the button, so the lookup walks up to five levels to the thing that can be pressed.

**Still open.**

- The macOS lookup compiles and is linked in CI but has not run against real apps. Whether browsers report web buttons the way the code expects is the main unknown. Its first run against Chrome, from the command-line server on a Mac mini on 24 December 2026, found nothing under a click on Gmail's Send button: the prompt read `click at (985, 714)` and was raised only because the model had marked the click. Chrome and the apps built on it describe a page's controls only once they are asked to, so the app in front is now asked once per process (`AXManualAccessibility`, and for Chromium browsers `AXEnhancedUserInterface` if that is refused), and a click's target is looked up again for a moment after. The next run on that Mac mini, with this in place, showed no change: the same bare click, and no question about a site on no list although the page's address is now read from the command line too. Why is not known. `clawdive doctor --look` was added to find out: it prints what the engine gets from the app in front, its page's address and what is under the pointer, with the errors macOS gives. Run four times on that Mac mini, it showed this. Chrome refuses both requests to describe its windows and describes them all the same, straight after a restart too, in a millisecond: the request does nothing for it, and a slow start is not the cause. The address is read from the window's document. A site on no list was not asked about because Chrome was listed for everything there, which is the rule. What did fail, in three runs of four, was the question put to the whole screen for the app that has the focus: twice it ran out of time, once it came back without a value, while the app answered at once. The lookup of what a click lands on went the same way, through the whole screen. It now asks the app in front where the whole screen gives no answer, and so does the question for the element that has the focus. Whether that was what went wrong on 24 December cannot be shown: it has not happened again.
- Custom-drawn controls have no label, icons say nothing, and the word list is a list. The check narrows the gap; it does not close it.
- Return and Space are covered since 22 December 2026: before either is pressed by itself, and before text that ends in Return, the desktop is asked for the element that has the focus and for the window's default button, and their labels are held to the same list. Tested with stand-ins; whether apps report their default button (`AXDefaultButton`) the way the code expects has not been seen on a real Mac. Still open there: a web form, which Return submits from a text field without any button having the focus. The first real run of the rule, on a Mac mini on 27 December 2026 in a self-test with a plain dialog of macOS whose default button was called Delete, did not find the button: Return was asked about only because the model had flagged it. There the keyboard's focus was the dialog's window itself, which names no window of its own, so its default button was never looked at; and the dialog belonged to a program that was neither the app in front nor the one with the focus by the system's account. The default button is now looked for in the focused element's window, the element itself where it is one, then in the front app's focused window, then in a dialog that floats above the apps' windows whoever owns it. The run after that change still found no button, and the reason was elsewhere: a task from another agent goes through a wrapper around the desktop, and that wrapper did not pass on the question of what Return presses, nor the page's address, the window's outline or the filling in of a credential. Every task over MCP had run without those four since each was added. They are passed on now. Whether the rule then fires on that dialog has not been seen yet.
- If the lookup takes longer than half a second (two seconds through the app), the click is judged without it.

## Two things no alternative does

Two other open-source projects cover the same ground, both MIT-licensed and both started in the same week as ClawDive. Two more, DeskDive and NOCA, were read later and have sections of their own below, each with a list of what to borrow.

| | [OpenDive](https://github.com/zicojiao/opendive) | [Freefall](https://github.com/walidboulanouar/freefall) | ClawDive |
|---|---|---|---|
| Size | about 6,000 lines of Swift | about 145,000 lines of Python, Swift and Rust | about 11,000 lines of Rust and Swift |
| Models | Gemini Live only | Any, hosted or local | Any, hosted or local |
| Interface | Mac app, voice, shortcut | Mac app with installer, voice, shortcut; Windows and Linux previews | Command line; a Mac app preview |
| Speed design | Persistent session, batches, settle detection | Continuous screen, commands run as they stream, a separate fast model for quick judgments | Batches, settle detection, command-line tools before the screen |
| Screens for sensitive content before sending | No | Blacks out password fields; can limit capture to one app | Blacks out the windows of private apps and, in the app, text that looks like a secret |
| Approval away from the Mac | No | No | Yes, through ntfy |
| Machine-checked safety rules | No | No | Yes |

This is from reading their documentation and source, not from running them. Freefall in particular already offers most of ClawDive's intended end state and is the one to try first for someone who simply wants such a tool today.

That leaves ClawDive two reasons to exist beyond its checked core, and neither project offers them: the next two items.

### DeskDive

[DeskDive](https://github.com/lymvista/DeskDive) (MIT or Apache-2.0) is a third, read in December 2026 at v0.4.1: about 93,000 lines of Rust in one program for Linux (X11 and Wayland), macOS and Windows, with release downloads for five targets. Again from reading source and documentation, not from running it; its benchmark figures are its own.

What it has that ClawDive does not:

- **Three operating systems today.** ClawDive is macOS only, with Windows on this roadmap.
- **The user's own input takes over.** A real mouse movement or key press pauses the agent at once and releases held keys. ClawDive has the corner gesture and Escape twice in the app.
- **No typing into password fields.** On macOS it refuses to type while Secure Input is on, or when the focused field is a secure text field or cannot be identified.
- **Five model roles**: speech, brain, decide, motor and verify. The motor role is a grounding model that turns "the Send button" into coordinates, so the main model need not be good at pixel positions; verify checks after an action that it had its effect. Voice sessions work, over Gemini Live and Qwen Omni.
- **A stall guard.** It pauses after three actions that changed neither the screen nor the focus.
- A resident background process with one writer at a time, a terminal console, a tray icon, an on-screen overlay, optional recording, and a command that registers it with Claude Code, Codex, OpenCode and Cursor.

What ClawDive has that it does not, as far as its source shows:

- **Approval away from the machine.** DeskDive's confirmation is a click on a card on the local screen, by design, and its own server for agents cannot answer it. On a Mac that nobody sits at there is no one to click. ClawDive asks on the phone as well, and keeps a log of every prompt.
- **The real label under a click.** DeskDive matches its word list against the model's own description of what it clicks; for a click given as coordinates it relies on the optional decide model looking at the screenshot, and allows the click where none is configured. ClawDive asks macOS what control is at that point.
- **Machine-checked rules.** DeskDive has about 1,300 tests and no proofs.
- **Privacy for what is sent.** DeskDive leaves its own overlay out of screenshots and nothing else; keys are in a file readable by the owner. ClawDive blanks private apps and secrets, and can keep keys in the Keychain.
- **Command-line tools before the screen**, with the user's list of what may run. DeskDive runs four fixed launchers (open an address, start an app, focus a window, paste).
- **A whole task over HTTP.** DeskDive's server for agents speaks over standard input and output and offers single steps (look, act); the calling agent has to be the vision model and sees every screenshot. ClawDive takes a whole task, also from an agent in a container.

Borrowed since, and built: the pause on the user's own input, no typing into password fields, and the stall guard (see Safety in the README). The pause and the password rule have been seen working in the Mac app: the agent stopped when the mouse was moved and went on afterwards, and with the focus in a web page's password field it typed nothing and asked the user to. The stall guard has not been seen at work on a real Mac. Differences from DeskDive's versions: ClawDive goes on by itself a few seconds after the user stops, where DeskDive waits to be resumed; on the command line it notices the mouse only; and it blocks typed text but not key presses in a password field.

Still to borrow from DeskDive, in the order that looks most useful:

1. **A grounding model as one more job.** Built (`[models.pointer]`, see [docs/pointer.md](docs/pointer.md)): the screen model names its target and a second model finds it on the same screenshot; tried on a drawn window with five models, not on a Mac, and not yet answered from the accessibility tree. The idea: a small model that turns "the Send button" into a point, so that the main model need not be good at pixel positions. It widens the choice of main model, local ones included, which is the point of one model per job. Where it meets what exists: the label check already asks macOS what is at a point; the reverse question, where a named control is, can often be answered by the accessibility tree without any model (see NOCA below).
2. **A check that an action had its effect.** DeskDive's verify role looks again after an action. ClawDive notices only the weaker case, several steps in a row that changed nothing (the stall guard). A check per action costs a model call each time, so it belongs behind a setting and on a cheap model.
3. **Key presses in a password field.** Built: a plain character key, with Shift or without, counts as typing there and is refused. Return, Tab, Escape, the arrows and shortcuts go through.
4. **Letting go of what is held when the user takes over.** Checked in the code: ClawDive pauses between actions, never inside one, and a drag is one action that presses, moves and releases. A drag that fails half-way now releases the button as well. Keys are pressed and released within one action too, so nothing is held across a pause.
5. **A command that registers ClawDive with coding agents.** One command that writes the MCP entry for Claude Code, Codex, Cursor and OpenCode, where today each is a line to copy from the README.
6. **Recording a task.** DeskDive can record what it did. This is the first stage of idea 4 below (replayable tasks) and is better built there.

One thing to decide when Windows comes up: DeskDive's capture and input for Windows and Linux exist and are licensed for reuse. Writing those again is the slowest way to get there.

### NOCA

[NOCA](https://github.com/NVIDIA/NOCA) (Apache-2.0) is NVIDIA's research toolkit for computer-use agents, read in December 2026 at v0.0.1: about 120,000 lines of Go and 130,000 of Python. From its documentation and source layout, not from running it, and without its paper.

It answers a different question. NOCA runs an agent against a machine that can be thrown away: the agent sits in a sandbox (NVIDIA OpenShell) with no provider keys, and reaches a separate target, a virtual machine or a computer over SSH, through three services installed there for the screen, the browser and the terminal, on Linux, macOS and Windows. It is driven from a command line and built for experiments and benchmark runs. ClawDive acts on the Mac its user is logged in to, where that containment does not apply: pointed at your own Mac, NOCA's sandbox protects the machine the agent runs on, not the one it acts on.

What it has that ClawDive does not:

- **The agent never holds the keys.** Model requests leave the sandbox through a router on the host, which adds the credentials.
- **A planner, executors and an assessor.** A task succeeds only when every requirement in the request is backed by recorded evidence; the model saying it is done does not count.
- **Tasks that survive.** State is in a database, so a task can be paused, resumed and recovered after a crash. Approvals given before a crash are dropped.
- **Actions bound to what the model saw.** Every action names the screen state it was decided on, and the target refuses it if the screen has changed since.
- **The accessibility tree as a way to read the screen**, with search and paging, on all three systems. Values of secure fields are left out.
- **Limits on work**: steps, model calls per step, and model calls per task.
- **Signed parts.** The services and the agent image are signed, and the signature is checked before they are installed.

What ClawDive has that it does not, as far as its documentation shows: protection for what is on the screen of a machine in real use (private apps, secrets, password fields); approval that asks only about consequential steps and reaches a phone, where NOCA asks about every change at its command line or about none; being a tool another agent calls with a whole task (NOCA uses MCP servers and offers none); a hotkey, voice and an app; command-line tools tried first on a cheap model; and proofs of the approval rules.

To borrow from NOCA, in this order:

1. **Refuse an action aimed at a screen that has since changed.** Built (`[agent] stale_check`): before a click or a drag the screen is looked at once more, and if the spot aimed at differs from the screenshot the model decided on, the model gets the new screen in place of the click. Only that spot counts, about a tenth of the screen each way, so a clock or a video elsewhere holds nothing up, and a spot that never holds still is let through the second time. It costs one look per click. Not run on a real Mac.
2. **A limit on cost per task.** Built: `[agent] max_cost`, in dollars, ends a task with a clear reason. It is off by default and is not yet in the app's settings window.
3. **A completion check for tasks nobody watches.** One call to a cheap model at the end, with the request, the list of steps and the last screenshot: is each thing asked for done? Off by default for tasks started at the Mac, where the user sees the result, and on for tasks over MCP, whose caller otherwise gets the model's own word. A first step is built: the model states with "done" whether the task was achieved, and a task it gives up on with turns to spare is sent back to it twice. That relied on the model's own word. Now built as well: the second look. A task nobody watches (one started over MCP, or a scheduled one) is checked when the model calls it done, by one more model call that gets the task, the steps with their results, the summary and the last screen, and answers done, not done or unclear. Not done sends the task back once; a second not done ends it as "Not confirmed", which the MCP caller gets in a `check` field. `[agent] completion_check` and `[models.checker]` set which tasks and which model. In a trial with twelve made-up cases three models judged all correctly and a 4B model let six of seven undone tasks through; see [docs/completion-check.md](docs/completion-check.md). Not run on a real Mac, and the trial had no screenshots in it. It has not been seen at work: the task that prompted it, finding and saving a transcript, was then completed in 33 steps without the agent ever reporting failure, so nothing was sent back (see [docs/benchmarks.md](docs/benchmarks.md)).
4. **The accessibility tree before the screenshot.** A third way to read the screen, between command-line tools and pixels: text, with no image tokens, and nothing sent of windows that were not asked about. It suits the rule that the screen is the last resort. Not every app exposes a useful tree, so it is an addition, not a replacement. Built (`[agent] outline`, on by default): the Mac app reads the window in front and the engine writes it out as an outline; the model for commands works from it and names what it acts on, and the task goes on with screenshots when the outline does not show what it needs. Private apps, blocked pages, hidden fields and secrets are kept out of it, and every action passes the same gate and checks as from a screenshot. Two models drove a described window by name against the stand-in desktop. Not run on a real Mac: how real apps describe themselves, and whether a whole task gets done this way, is unknown. Open: the menu bar, dragging, searching and paging a long window, and reading the outline from the terminal. See [docs/outline.md](docs/outline.md).
5. **Keys out of the process that reads the screen.** In the app, the engine reads untrusted screen content and holds the model key in the same process. A small separate process that adds the key to requests would mean a subverted engine has nothing to leak. This belongs with idea 5 below (credentials).
6. **Tasks that survive a restart of the server.** A task started over MCP is lost when the server restarts, with its approvals. Keeping task state on disk would let a caller ask what became of it. Resuming a half-done task on a real desktop is harder than on a virtual machine and is not part of this.
7. **Checked signatures on releases.** Today a release carries checksums. See Housekeeping.

Not worth taking: the sandbox and the virtual machines, which solve a problem ClawDive does not have, and the planner with parallel executors, which is built for benchmark scores and costs the latency ClawDive is trying to save.

### Keeping sensitive data on the Mac

**Goal.** A screenshot that shows a password, an API key, a private chat or similar is not sent to a hosted model as it is.

**Shape.** A privacy gate that every screenshot passes before it leaves, built in layers from the surest to the least sure:

1. **Leave whole apps out.** A list of apps, such as a password manager or a messenger, whose windows are never captured. The capture framework can do this itself, so nothing from those windows exists in the image. This is certain, cheap and needs no model.
2. **Find secrets by their shape.** Read the text in the screenshot on the Mac (Apple's Vision framework does this in a fraction of a second, once it has done it for the first time) and black out anything that matches a known form: API keys and tokens of well-known formats, private-key blocks, card numbers, and text next to a password label.
3. **Ask a small local model about the rest.** Give the recognised text, not the image, to a small model running on the Mac and ask whether it is private: a personal chat, medical or financial detail. If it says yes, hold the screenshot and ask the user, or send the task to a local model instead.

If any layer fails or times out, the screenshot is not sent.

**Status: layers 1 and 2 are built, and both have been seen working in the Mac app. Layer 1: the windows of a password manager were left out and the user was told. Layer 2: a line holding a token was blacked out before the screenshot left. Its first try failed, because the first read of text by a newly installed app takes about 45 seconds on the test Mac and the engine waited 10; the app now makes that read as it starts. Layer 3 is built and has not run on a real Mac.**

- Layer 1. `private_apps` under `[privacy]`, password managers by default. The engine gets the list of windows from the desktop and blacks out the private ones in the image before it is prepared for the model; the Mac app also leaves them out of the capture itself. The agent refuses to click into such a window, to type while such an app is in front, and to open one. A desktop that cannot list its windows gets no screenshot sent.
- Layer 2. `redact_screen`. The Mac app reads the text in its last capture with the Vision framework and the engine blacks out each line that matches one of the secret shapes used for command output. A desktop that says it can read but fails gets no screenshot sent. The command line cannot read text in an image and sends it unread, which `clawdive doctor` says.
- Layer 3. `[models.guard]` names a model on the Mac, and `[privacy.guard]` says how it is used. It reads the text of a screenshot split by the app whose window each line is in, the outline of the front window, and what a tool printed, before any of it goes to a model elsewhere. What it calls private is put to the user through the usual approval channels, or held back unasked; a no makes that app private for the rest of the task, so the task goes on in the others. Only new lines are read, and a source the user decided about is not read again. What the guard could not read is not cleared. `clawdive doctor` tries the guard on made-up text. Three small open-weights models got eighteen made-up cases right when run on a hosted service as stand-ins; see [docs/privacy-check.md](docs/privacy-check.md).
- The model is told what the black rectangles are, and the user sees a line saying what was kept back.

**Open questions.**

- Nothing of this has run on a real Mac: the window list, the capture without private apps and the text reading are compiled and linked in CI only. How long reading the text takes per screenshot is not measured.
- Notification banners with text from a private app belong to macOS and are not blanked.
- On the command line a private window is blacked out in full even where another window covers it, because `screencapture` cannot leave an app out and nothing can vouch that the covering window is opaque.
- The rule "no image reaches a model without having passed the gate" is kept by the one function that prepares screenshots, not yet by a type the compiler checks.
- **It cannot be a guarantee.** Layers 2 and 3 miss things. Only layer 1 is certain, so the list of excluded apps matters most.
- **Speed.** Layer 3 adds a local model call to a step. It should run only when the screen shows something new, and its verdict should be remembered per app and window.
- **The model still has to see enough to work.** Blacking out a region is compatible with that; a task inside an excluded app is not, and needs a local model for the whole task.
- **Where it lives.** Capture and text recognition are in the Swift app. The rule that no image reaches a model adapter without having passed the gate belongs in the Rust engine, enforced by a type as the approval gate is, so that it can be checked.
- The one local model tried so far could not have its reasoning turned off and took far too long per call (see Local models). Layer 3 needs a model that answers at once: in its trial, two of five models took 10 and 25 seconds a case on a hosted service.
- Layer 3 on a real Mac: how a real screen's text splits by window, how long a real local model takes per reading, and how often it asks about things that are not private. None of it is measured.
- Layer 3 is set in the config file only; the app's settings window does not have it. The pictures of a recording are not read by it.
- Layer 3 remembers a verdict per app for the task, not per window, and re-reads an app once 40 characters are new. Whether that is too often or too seldom needs real use.

### Approval away from the screen

**Status: built for ntfy, and the round trip works with a real phone.** `clawdive approval test` on a Mac mini sent a prompt through the public ntfy server; it arrived in the ntfy app on an iPhone, Allow was tapped, and the answer came back. Since 24 December 2026 prompts raised by a real task have been answered from that iPhone, with the task handed over by OpenClaw: the question, the notice of how it ended, and a prompt that ran out and was declined. One fault showed: a question published in the same second as the notice for the question before it reached the ntfy server and the app's list, and no alert came up for it. A question now waits up to 1.5 seconds after the last notification; whether that is the cause, and so whether it is the cure, has not been confirmed. The race between the phone and the screen has not been tried outside the test suite.

An approval prompt can go to the user's phone through ntfy, alone or alongside the prompt on the screen; with both, the first answer counts and the other prompt is withdrawn. It lives in the engine, so it works for the command line on a screenless Mac and behind the app. See "Approval on your phone" in the README.

- Each prompt carries a random one-time code, and only an answer with that code counts.
- No answer in time, an unreachable server, a wrong code and a malformed answer all decline.
- The answer goes to the same approval gate as an answer given on the screen; nothing about the gate changed.
- `detail = "minimal"` keeps the action's content out of the notification.
- Every prompt, on any channel, is written to an append-only log: when it was raised, the task and action, how it was settled, when, and whether the answer came from the screen or the phone. An approval that cannot be logged is declined. See "Approval log" in the README.

**Still open.**

- One phone: an iPhone. The Android app is untested.
- The public ntfy server allows 250 messages a day and 60 requests per five minutes from one network address. One approval costs one message and one long-lived connection, which fits easily, but a shared address (an office, a VPN) can run out through no fault of ClawDive. A blocked prompt is retried for up to about 90 seconds and then declines.
- The topic name is the only secret on a server without accounts. A leaked config file means a stranger can approve actions.
- A question from the model cannot be answered remotely; ntfy's buttons carry no typed text.
- **Starting tasks remotely** through ntfy is not built and should not be: the topic name would become a remote control for the Mac. Tasks from elsewhere come in through the MCP server instead (next section), where the caller is a program the user configured.
- Other channels (a Telegram bot, Signal, a phone app of our own) are not built. The code is written so that one can be added beside ntfy.
- The approval log is a plain file owned by the user. It is not signed or chained, so it does not prove anything against someone who can act as that user. The log also does not say who tapped the button: ntfy answers carry no identity, only the one-time code.
- The app acts on the engine's `cancel` event, but that has only been compiled and unit-tested, not tried.

## Tasks from another agent

**Status: built as an MCP server with two transports. The HTTP one has had one real run, from OpenClaw in Docker to the Mac mini hosting it.**

`clawdive mcp` offers three tools: `run_task`, `task_status` and `stop_task`. An agent on the Mac launches it and talks over standard input and output. An agent that cannot launch programs there (OpenClaw in a Docker container, where its own desktop control does not work either) connects over HTTP to `clawdive mcp --http`, which listens on the loopback address and requires a token on every request. See "Use from OpenClaw and other agents" in the README. OpenClaw has desktop control of its own, without confirmation per action; ClawDive behind it adds the gate, phone approvals and the log.

- A call never lasts as long as the task. `run_task` answers "still running" after a wait that fits inside a client's time limit, and the caller polls. Clients commonly give up after 60 seconds, and one approval can take longer than that.
- The caller chooses the task's text, a dry run and the wait. The model, the gate and the prompts stay with the user's config, and the server does not start with confirmation turned off.
- Each task is written to the approval log before it starts, with the name the client gave for itself.
- A stop wins: `stop_task`, a cancelled call and a closed connection all stop the task before its next action, and an approval that arrives after a stop no longer runs the action. That last rule now holds for the command line and the app as well.
- Both protocol generations are served: the handshake-based revisions up to 2025-11-25 and the stateless 2026-07-28 one.

**Still open.**

- Reaching the HTTP server from a container works on Docker Desktop, which forwards `host.docker.internal` to services that listen on the Mac's loopback address. Other container runtimes are untried and may need a different address, and then `allow_lan` with a firewall rule.
- The HTTP server has no encryption of its own, which is why it stays on the loopback address by default. For another machine on the network it needs TLS in front, or a tunnel.
- There is one token, with no expiry and no per-client identity. Whoever holds it is the caller.
- Over HTTP a vanished caller cannot be seen, so silence stands in for it: a task is stopped after 300 seconds without a call. A caller that starts a task and comes back much later finds it stopped. Whether that default suits how OpenClaw's agent actually polls is unknown.
- One task at a time on the screen is now enforced by a lock that the command line, the server and the app's engine share; a second task is turned away with a message. A task that only runs command-line tools takes the lock too, which is stricter than it has to be.
- Starting the HTTP server at login is built (`clawdive service install`, a launch agent) and has not run on a real Mac. The permissions are then `clawdive`'s own, and an unsigned build may lose them with every update. The better home for this server is the Mac app, which already holds the permissions, captures in-process, reads text and leaves private apps out of the capture itself; that needs the server's tasks to run through the app's side of the engine protocol.
- **Approvals through the agent** are built as an option, off by default (`[mcp] agent_may_approve`): one more tool passes the user's answer on, raced against the screen and the phone, logged as the agent's answer and announced on the owner's phone. It is untried with a real agent. Its weakness is by design and cannot be closed from this side: ClawDive sees a tool call, not a person. What would close it is the calling agent requiring its operator's confirmation for that one tool; whether OpenClaw can do that per tool, rather than per server, has not been worked out.
- The first task that needed approval, started by OpenClaw's agent, showed its prompt on the Mac mini and nowhere else: the caller was told only when its wait ran out, and the server's log said nothing. Both are fixed (a waiting call is answered as soon as a prompt has been open for a moment, and the log says what is waiting and how it ended), but what OpenClaw's model then does with that answer has not been seen.
- The prompt in that run cut the typed text short. Prompts now show typed text whole up to 2,000 characters and say what they leave out beyond that.
- macOS grants Screen Recording and Accessibility per app. Which app that is when OpenClaw's gateway launches the server has not been checked.
- A stop does not take down a prompt that is already open. The prompt stays until it is answered or times out; the action then does not run.
- When the client disconnects while a prompt is open, the server exits after five seconds and the log keeps the prompt as unsettled. A dialog left on the screen then does nothing.
- API keys can be kept in the macOS Keychain (`clawdive key set`) and are found there by the server, the app and the command line alike. The Keychain is reached through macOS's `security` tool, which protects a key at rest but hands it to any program running as the same user.
- The client's name in the log is whatever it says it is. Over standard input and output there is nothing to verify it against; the trust is in who configured the client to launch the server.
- One task at a time, and only the latest is remembered. A queue has not been needed.
- The protocol's own tasks extension (`io.modelcontextprotocol/tasks`) could replace the polling tools once clients support it. Not looked at closely.

## Ideas

Five ideas from the project's owner, not started. Each is written down as given, with a note on where it meets what exists.

### 1. Browser and URL navigation policy: allow, block, ask

An allowlist and a blocklist for URLs and browsers.

- **Allowlist:** URLs (and browsers) on the list are approved automatically; navigation happens without asking.
- **Blocklist:** URLs on the blocklist are refused outright, without asking.
- **Everything else:** navigation asks for allowance (ask by default).

Where it meets what exists: today nothing knows which address a page has. A single web address typed with Return is let through unasked (see Safety), which this policy would replace with a decision per address. It needs a dependable way to read the browser's current address and to see a navigation before it happens, which a click on a link is not.

**Status: built, not yet run on a real Mac.** `[sites]` has an allow list, a block list and a setting for the rest, which asks by default. It is applied to `fetch` and `download` with their redirects, to addresses the agent types, and, in the Mac app, to the page the browser in front shows: the app reads its address through the accessibility interface. A blocked page is blacked out in the screenshot and nothing is done on it; a page on neither list is asked about at the first action on it. Prompts have an Always Allow button. [docs/sites-and-apps.md](docs/sites-and-apps.md) has the details.

Still open from the idea:

- A navigation is not seen before it happens. A link is clicked, and the page is judged once it is there. For a blocked site that means the page loads in the browser though the model never sees it; for an unlisted one the model sees it once before the question. Seeing it earlier needs the link's target, which the label check could read where the browser gives it.
- Browsers on the list. Which browser may be used is a matter of the list of apps; a list of sites per browser is not built.
- Reading the address is untried on every browser. Safari and the Chromium browsers are expected to give it as the window's document, Firefox through its web area.
- The terminal has no check of the browser's page.

### 2. Application allowlist and prohibition list, with rights per use

An allowlist and a prohibition list for applications, with separate rights per app, not only yes or no.

- Example: Bear may be used for reading only, or for editing. The app is approved for specific uses; other uses are not.
- An application on the allowlist for the requested use runs without asking.
- One on the prohibition list is refused.
- Everything else asks.

Open, to refine later: how rights are modelled (per verb, per class of capability), and what a use means for an app such as Bear (opening a note is allowed; deleting one is not).

Where it meets what exists: `private_apps` is a prohibition list already, enforced on clicks, typing and opening. The command-line tools have the other half in small: a list of tools, and per tool the commands that run unasked. The label check gives a first handle on "use" for a click (a button labelled Delete). Nothing yet knows which app an action is in for the purpose of allowing it.

**Status: a first version is built, not yet run on a real Mac.** `[apps]` lists apps for everything (`full`), for looking around (`read`) and not at all (`never`), with a setting for the rest that asks by default. The app is found from the window under the pointer, or in front for the keyboard. Rights are modelled by class of action, two classes for now: looking (clicks, scrolling, keys that move about, find, copy, switching) and everything else (typing, pasting, saving, dragging, menus). A use beyond an app's right is asked about, once per task.

Still open from the idea:

- Rights finer than two classes. "Opening a note is allowed, deleting one is not" needs to know what a click does, and a click is counted as looking. The label check catches a button that says Delete; a per-app list of words, or of menu commands, would be the next step.
- `read` is not read-only: a click on a checkbox changes something.
- Rights per use from the task itself ("for this task Bear may be edited") are answers to the prompt, not something the task can carry.

### 3. A tamper-evident approval log

The approval log exists and is not tamper-proof. The goal is a log that can be trusted for auditing:

- Detect afterwards whether the log was modified or entries were removed.
- Controlled access to the log for auditing.
- Investigation first: hash chaining, signing each entry, storage the platform protects.

Where it meets what exists: the log is an append-only file owned by the user, and the roadmap already says it proves nothing against someone who can act as that user. A chain of hashes shows changes to the middle of the file but not a file cut off at its end or rewritten whole; that needs the latest hash kept somewhere the user's own programs cannot rewrite.

**Status: a first version is built.** Every entry is numbered and chained by a hash to the one before it; the last entry's number and hash are kept in the Keychain; a phone notification carries the entry it belongs to; and `clawdive approval verify` checks all three. The investigation is written up in [docs/approval-log-integrity.md](docs/approval-log-integrity.md), with what each part shows and what it cannot.

Still open from the idea:

- Signing each entry. It adds something only with a key no other program can use, which needs the app signed with a Developer ID.
- Storage the platform protects. The Keychain item can be replaced by any program running as the user. The system's own log, which the user's programs cannot delete from, is the cheapest next witness and has not been tried.
- Controlled access for an auditor: an export that carries the chain, and a way to read the log without the owner's account.
- None of this has run on a real Mac; the Keychain part runs only there.

### 4. Replayable tasks: record, derive, confirm, replay, schedule

Today ClawDive carries out a task. The goal is to create replayable tasks from a live recording:

1. **Record:** start a screen recording and do the work while it records.
2. **Frame analysis:** ClawDive finds the frames that differ from each other.
3. **Step derivation:** from those differences, derive a step-by-step description of the task.
4. **Confirmation:** the user reviews the derived steps and confirms them.
5. **Execution policy:** the user sets whether the task may run fully automatically, or whether particular steps still need approval on each run.
6. **Invocation:** start the task by choosing it from a list, typing its name, or describing it in words.
7. **Scheduler:** run tasks on a schedule, as a further feature on top.

The hard part, and the place for an early trial, is deriving steps from frame differences.

Where it meets what exists: comparing frames is built, for settling and for the stall guard. The trace of a run (each screenshot and what was done) is a second source for steps, and a far easier one than a recording of a person. A task that runs unattended with its approvals decided beforehand changes what the approval gate promises, and has to be designed with it, not around it.

**Status: all seven steps are built. The engine is tested; the app's part has not run on a real Mac.** See [docs/saved-tasks.md](docs/saved-tasks.md).

1. Record: in the Mac app. A picture a second, plus where the person clicks, which shortcuts they press and how many characters they type, never which.
2. Frame analysis: the frames at which the screen has changed and come to rest.
3. Step derivation: only the moments the person did something on are shown to a model, each with the screen before it and a ring on the click. Windows the person went through without doing anything are left out, as is a screen that changed by itself. In a first trial on a drawn recording two models wrote the right steps; with pictures alone they missed a copy and paste.
4. Confirmation: a review window. Nothing is saved before it.
5. Execution policy: per task the usual approval or none, per step "ask on every run". The gate was designed in: a marked step runs as a stretch of its own in the gate's strictest mode, so the question is the gate's, not the model's. A task without questions is confined to its own apps and sites and the user's lists.
6. Invocation: from a list in the menu, or by the task's exact name. Not by describing it: that would cost a model call before every task or be a guess, and a task that may run without questions should not start on a guess.
7. Scheduler: a saved task can have times of day and days of the week. The Mac app starts it after a countdown the user can stop, waits while the Mac is busy or locked, and lets a start go that comes too late. A start is handed out once, under a lock, and a new schedule looks forward only. Without the app, `clawdive task due --run` from a timer of the user's own.

Still open:

- For the scheduler: the app is not opened at login by itself, the Mac is not woken, and there is no service that runs scheduled tasks without the app.
- Derivation on a recording of a real screen. The trial was on a drawn one.
- What the person read without touching anything is not seen.
- Secrets in the pictures of a recording are not blacked out.
- Saving a task from a run the agent just did, from its own record.

### 5. Credentials: the macOS Keychain, or a manager of ClawDive's own

Tasks on the screen often need credentials. Two paths, macOS first:

- **Path A, preferred:** the macOS Keychain, for instance through a shared keychain group that the user grants access to explicitly.
- **Path B, fallback:** a credential manager of ClawDive's own.

When adding a task, the user stores the credentials and assigns them to that task, so that the agent can use them without a prompt on each run and without the user typing them again.

**Status: path A is built in a first form, not yet run on a real Mac.** See [docs/credentials.md](docs/credentials.md). Passwords are kept in the Keychain through the `security` tool, as API keys are; a shared keychain group is not used, since it needs a signed app. The model names a credential and never sees it: the engine types it, into a password field only, on the credential's site only, after the gate. A saved task can be given credentials, which it then fills in without a question; anything else is asked about each time, and not filled in at all where nobody is asked. A password filled in is blanked for the rest of the task wherever it is read.

Still open: one-time codes and passkeys; reading the user's existing passwords (which needs the entitlement); the store on Windows and Linux; and a real Mac.

Where it meets what exists: ClawDive now refuses to type into password fields, because a password it could type would have passed through the model. This idea is the other half of that rule, not a contradiction of it: the engine would fill the field itself from the store, for a task the user assigned the credential to, and the model would only ever say "fill in the credential for this site", never see it. The password would also have to be kept out of the screenshot that follows. The Keychain is already used for API keys, through the `security` tool; a shared keychain group needs a signed app with an entitlement, which the project does not have yet.

### 6. A structured record of everything a task did

**Goal.** Auditability beyond approvals: what a task did, in a form a person or a program can go through afterwards, and that cannot be changed unnoticed.

**Where it comes from.** AgentTrace (AlSayyad, Huang and Pal, [arXiv:2602.10133](https://arxiv.org/abs/2602.10133)) proposes one envelope for every event of an agent (an id, the time, trace and span ids, a surface, a body) and three surfaces: operational, cognitive and contextual. It writes JSONL and OpenTelemetry spans. It has no tamper-evidence, marks redaction as future work, and lets logging fail without stopping the agent.

**Status: built, not yet run on a real Mac.** The engine writes a record of every task, whichever way it was started: one file per task, events in that envelope on those three surfaces. What the paper leaves open is settled: every event is chained by a hash, a finished task is sealed into a chained index whose head is also in the Keychain, and `clawdive record verify` names what was changed. By default the record holds sizes and hashes of what models were sent, not the content; `detail = "full"` adds it. A task nobody watches does not run without its record. See [docs/task-record.md](docs/task-record.md).

**Open.**

- Export to OpenTelemetry. The ids fit. It means sending what tasks did to another program, so it should be opt-in and to a collector of the user's own.
- Removing old records by age, with an entry in the index that says so. Today nothing is deleted.
- An anchor outside the Mac, as the approval log has in phone notifications. A sealed task's head could go into the notification that says a task ended.
- The record in the Mac app, in place of its own plain record of the last task.
- Whether the default detail is the right one. It keeps content out and still holds the task as worded, the model's notes and the summary.

## Open

### Latency, beyond the three items above

- **Acting on a reply while it is still arriving: measured, not built, and a decision to take.** A reply with several actions arrives one action at a time. Measured on 22 December 2026 through OpenRouter, on a screenshot and a five-action reply, three runs each: with Claude Opus 5.5 the first action was complete 0.9 s before the reply ended (first action at 1.8 to 2.1 s, end at 2.6 to 3.0 s), with Claude Haiku 5.5 0.3 s before. Running each action as it arrives would hide up to that much per model call, and nothing for a reply with a single action. What speaks against it: a reply can end in a refusal by the provider's safety check, or be cut off at its length limit, after its first actions have arrived, and Anthropic's guidance is to run none of a turn's tool calls then. With the fallback that ClawDive asks for, the refused part is thrown away and another model answers instead: the actions already run would be ones no reply in the conversation contains. ClawDive's own gate would still have judged each action, so the exposure is small, but it is a rule broken for under a second. Options: leave it; build it as a setting that is off by default; or build it for models without such a check only. Everything the agent does with a reply is otherwise prefix-safe (the batch rules decide on each action from those before it), so the work is in the loop and the two model adapters, not in the rules.
- Every screenshot still in the conversation is uploaded again on each step (1.1 MB by step ten in the measured run). A persistent session, or the provider's own conversation storage where it exists, would avoid that.
- Faster models and lower reasoning effort are available now through configuration but have not been compared on real tasks. On a synthetic test, Claude Haiku 5.5 replied in about 1.5 s at roughly a thirtieth of the cost per step of Opus 5.5. Its accuracy on real screens is unmeasured.

### The app: shortcut, text window, voice

A first version exists (see the decision below) with the shortcut and the text window. Still open:

- It has had one hands-on session (a browser task that ended in a posted comment, with two approval dialogs). Stopping with Escape, a shortcut set in the config file, and a prompt withdrawn after an answer from the phone are untried.
- A settings window and a menu-bar icon exist, and have not been seen on a Mac: they compile and their logic is unit-tested, but layout, wording and behaviour are untried. The window asks the engine for the settings and hands changes back to it, so it never parses the config file itself.
- The shortcut is set by clicking it and pressing the keys, and shown the way a Mac writes it (⌃⌥C). Any key that produces a character on the keyboard in use can be recorded, punctuation included, as can the named keys (Space, Return, arrows, function keys and the like).
- An API key entered in the window goes into a plain file readable only by the user, as before. The Keychain is the right place.
- The window covers the settings most people change, since 23 December 2026 with the model that finds positions, the address other agents use, whether an agent may answer prompts, and the frame around the screen. The rest (screenshot size, `allow_lan`, extra request headers) is in the config file only.
- API keys are read from a plain file, `~/.config/clawdive/env`. They belong in the Keychain.
- The app is signed ad hoc, so macOS asks for its permissions again after every rebuild. A stable signing identity and a notarised release would fix that.
- There is no settings window; configuration is the same file the command line uses.

**Voice input** is built. The first try on a real Mac failed before a word was heard: macOS's own recognition works only while Siri or Dictation is switched on, and macOS does not offer to switch them on when an app asks for speech recognition. The app now says so and points to a voice model, which needs neither. With a model served by Ollama on the Mac it then worked, microphone included, but the window did not make its steps plain; it now shows them on a line of its own and ends the recording at a pause, which has not been tried with a real voice. How it works: a second shortcut opens the task window listening, the text appears for the user to check, and Return runs it. Still open there: how well macOS's on-device recognition does with app names and mixed languages; whether pressing Return is the right end of a spoken task or a pause should end it; a recording is at most two minutes; and there are no spoken replies.

### A separate agent pointer

Not started. Today the agent moves the Mac's real pointer, so the user cannot use the mouse while it works.

OpenDive shows the other way: mouse events are posted straight to the target app's process and window, the real pointer stays where it is, and a drawn arrow shows where the agent is acting. Both modes are wanted, because the separate pointer has limits:

- It relies on an undocumented event field and a private macOS function. OpenDive looks the function up at run time and turns the mode off if it is missing. An OS update can break it.
- It only reaches visible windows of the app in front.
- Apps that read the hardware pointer's position ignore such events and need the real-pointer mode.

It also needs an overlay window to draw the agent's arrow, which belongs in the Swift app.

### Decided: a Rust engine with a Swift app on top

The end state is a Swift app for everything the user sees and every call into macOS, on top of the Rust engine, which keeps the approval gate, the batching rules, the model adapters and the proofs.

- **Why not all Swift.** The approval gate and batching rules are proved with Kani, for which Swift has no counterpart, and the model adapters are tested against live services. A rewrite would give both up.
- **Why not Rattle.** Its README says it compiles only to x86-64 Linux, lists other targets as an open question, and describes itself as an unmaintained research preview not meant for deployment. It cannot build a Mac program today. Its purpose, verifying programs down to machine code, fits `clawdive-core` well; that is worth revisiting if Rattle gains an Apple Silicon macOS target.

**Built so far:** the interface between the two. `clawdive engine` runs the agent as a child process of a host app and exchanges JSON lines with it ([docs/engine-protocol.md](docs/engine-protocol.md)). The engine decides and gates; the host captures the screen, performs approved actions and talks to the user. It is tested with a scripted host, including that a declined action is never sent to the host.

**A first version of the Swift app** (`app/`): a menu-bar item, Control-Option-C for a Spotlight-style task window, a status line that is left out of screenshots, native approval dialogs, in-process screen capture and input, and Escape twice to stop. It compiles and passes its unit tests on a macOS runner in CI. It has had one hands-on session on a MacBook, in which tasks ran from the task window and the approval dialog appeared.

### Streaming audio and video

Not started, and it conflicts with "any model": only providers with a real-time interface can do it, so it would be one path among several, not a replacement.

- No real-time audio or video interface for Claude was found in the API reference consulted for this project.
- What OpenAI and Google currently offer has not been checked first-hand.
- A comment in OpenDive's source reports that sending frames as live video performed worse on Gemini Live than sending a screenshot after each batch. We have not verified this. If it holds, a persistent session with batching may deliver most of the benefit without video.

### Other models than Claude

Tried on 20 December 2026: see [docs/open-weights-models.md](docs/open-weights-models.md). Open after it:

- The benchmark tasks run with the three proposed models on a real Mac. Nothing so far shows whether they can carry a long task.
- Built: `clawdive calibrate` finds a model's coordinate system and can save it. Open: the same from the app, run by itself when the model is changed.
- Which of the open models run on a Mac, through Ollama.

### Local models

- The one local model tested (`qwen3-vl:2b`) wrote 1,000 to 6,600 tokens of reasoning per step, and none of four request settings turned that off through Ollama's OpenAI-compatible endpoint. At that volume a step takes minutes even on fast hardware.
- Ollama's own API has a switch for reasoning. Using it means a third model adapter.
- No local model has been tried on a real screen, so accuracy is unknown.

### Windows

Not started, and not next. The engine, the gate, the model adapters, the MCP server and the command-line stage have nothing Mac-specific in them. What is Mac-only is screen capture, input events, the approval dialog and the app; each needs a Windows counterpart, and the tool catalogue needs Windows tools.

### Not yet tried on a real Mac

- Drag and scroll.
- More than one display.
- Keyboard layouts other than the one on the test machine.
- Approval prompts in the terminal (`--confirm-ui terminal`).
- Whether the clipboard's previous text is restored after paste typing.

### Safety

- Clicks on consequential buttons are not caught unless the model flags them (item 3 above).
- Text containing a line break always asks for approval, because a line break submits when typed key by key. With paste typing it used not to submit, so the prompt was asked for something that then did not happen. A final line break in pasted text now presses Return, as it does when typed key by key, so the prompt and the effect agree.
- Prompt injection from on-screen content is mitigated by the prompt and the approval gate, not prevented.
- A line break in typed text asks, because it sends in chat apps. One exception was made after it had produced the most prompts in real use, two of three in a single mail task: a single web address followed by one line break is let through, as that is how an agent loads a page from the address bar. The exception costs nothing the gate had: the same address without the line break, followed by a press of Return, was never asked about. It does mean a bare link typed into a chat field is sent unasked. Knowing which field has the focus (the accessibility-label check above) would make the rule exact.

### Cost reporting

- Built-in prices for Claude models are a snapshot dated 3 November 2026 and will go stale.
- For OpenAI-compatible servers, tokens written to a prompt cache are not shown separately. The cost itself is still right where the server reports it, as OpenRouter does.

### Housekeeping

- The repository's description on GitHub is not set.
- Updates from within the app are built (`[app] updates`, Check for Updates in the menu, `clawdive update`): a look at GitHub's latest release on request or once a day, a download checked against the release's checksums, and an exchange of the app that keeps the old one. Not run on a real Mac. What it needs to be of real use is the next point: a release signed with a stable identity. Without one macOS wants the app's permissions granted again after every update, so ClawDive asks before installing and never installs one by itself. See [docs/updates.md](docs/updates.md).
- Releases: v0.2.0, published on 29 December 2026, is the first with the app in it, beside the command-line program for both kinds of Mac; v0.1.0 had the program alone. Its notes are the version's section of `CHANGELOG.md`. Nothing is signed with an Apple Developer ID or notarized. A stable signing identity lets macOS keep the permissions across updates: with a self-made certificate, a rebuilt app on macOS 27 kept its Screen Recording and Accessibility grants, where an ad-hoc signed one lost them at every build.
- The names `clawdive` and `clawdive-core` are free on crates.io but nothing is published there.
