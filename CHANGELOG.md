# Changes

## Not yet released

From three long tasks on a real Mac on 30 December 2026, none of which got to its end.

**A task can follow up on the one before it.** A task you start is told how your last three tasks were worded and how they ended, and what the most recent one did, step by step, so that "the previous task" or "carry on" means something. Only your own tasks of the last 12 hours that the same model took part in, never to a task another agent starts. `earlier_tasks` under `[agent]`, 0 for none. See [docs/task-record.md](docs/task-record.md).

**One browser, the same every time.** A task is told which browser to use: the one in front, else one you listed for everything (the one that opens links, if it is among them), else the one this Mac opens links in. The model had picked for itself, differently from task to task. See [docs/sites-and-apps.md](docs/sites-and-apps.md).

**A prompt for a click says what the click lands on.** Whatever the click is asked about for, the button or link under it is named where macOS tells it. A prompt that read only `click at (304, 871)` was the Save button of a form, and was declined by mistake.

**Pasted lines are text.** Text of several lines is no longer asked about for its line breaks where it is pasted into an app that takes them as text: a query in an editor, a separator in a document. It is still asked about in a terminal and in an editor that has one, where each line is run, where the text is typed key by key, and where nothing says which app is in front.

**The app switcher is not worked with keys.** cmd+tab sent by a program left the switcher standing over the screen. It is refused, and the model told to bring an app forward by name.

**What was copied is saved as a file, in one step.** A task on the screen had no way to write a file: to keep the text of five pages as five files, the model pasted into TextEdit and set out to save from there, or typed a script into a terminal. The new action `save` writes the text on the clipboard to a file. The text goes from the clipboard to the file on the Mac and is not sent to a model, which is told only how many lines were written, and when two files in a row got the same text, since then the copy most likely did not take. The first file into a folder is asked about and the yes covers further new files there for the task; replacing a file that was there before is asked about each time, with its size and when it was last changed. Files go into Downloads, Documents or Desktop or a folder inside one, never to a hidden name, through a link that leads out, or as a kind of file that is run when opened. The rule is in the proved core, with a proof of its own (28 in all).

**A question nobody answered is not a refusal.** A prompt that ran out of time was told to the model as "the user declined", and the task after it began by saying it could not go on without getting around that decision. The model, the task's record and what a later task is told of it now say that nobody answered in time, and that the action may be asked for again.

**Fewer turns lost.** With six turns left a task is told so, and to put what it is sure of into one turn. After the user used the Mac during a task, the model carries on from what it sees, and does not ask whether to. The user's answer to a question macOS itself puts when the clipboard is read does not count as taking the Mac over. And the model that decides on command-line tools knows that the screen can save what it copies, so it hands over for that and does not ask how to save.

**The app works a task with the model the settings name then.** The engine inside the app kept the main model it was started with, so a model changed from a terminal was in the settings and not in use until the app was restarted. It is now built anew for the next task when the settings name another one. And the top of a task's log names the model of each job where they differ: a task worked from a window's outline is done by the model for commands, and its log named the main model alone, which was never called.

**An app icon.** ClawDive showed as a blank sheet in Spotlight and the Finder: it never had an icon. It has one now, three claw marks in the orange of the screen frame, drawn by `scripts/make-icon.py`.

**A password manager left open no longer blacks out the screen.** The `clawdive` command, the self-test and an MCP client such as Claude Desktop took their screenshots with `screencapture`, and so had to black out the whole rectangle of a private app's window, also where the browser lay over it. Where the engine is the one inside ClawDive.app, the app's own program now takes the screenshot as the app does, without those windows, and only the part of such a window that shows is blacked out. If that program cannot record the screen or fails, the engine goes on as before. `clawdive doctor --blanked` says which way is in use.

**The self-test does not start blind.** Three runs on a real Mac came out unverified because the Passwords window covered the screen and was blanked. The runner now asks first, with the new `clawdive doctor --blanked`, and names the app to quit or hide; `--anyway` runs all the same. And a model is told that saving a file is for files the task asks for: one that could not see the screen saved a scratch file to check its own typing.

**The self-test with another model.** `--model-preset` and `--set` run the five tasks with a model or a setting named for that run, in the copy of the config the run makes; the report says which. For seeing how a model other than the one you use does on a real Mac.

**What was asked for, got the way it was asked.** The model is told not to hand in something made another way when the way the task names is not where it looked: a task that was to export five rules wrote five files of its own from other data, and called it done.

## 0.2.0

The first version with the Mac app in it. 0.1.0 was a command-line program; this is that program with an app around it, a good deal more that keeps a task within what you allowed, and a week of runs on two real Macs behind it.

### Before you update

- A config file written by 0.1.0 loads as it is.
- With nothing on your lists, a task now asks about each app and each site it uses, once per task. `unlisted = "allow"` under `[sites]` and `[apps]` restores the old behaviour.
- An approval prompt waits 120 seconds where the config file does not say (it was 300), and an hour at most. A file from 0.1.0 names 300 and keeps it.
- A task that another agent or a schedule starts has its result checked by one more model call before it is called done. `completion_check = "off"` under `[agent]` turns that off.
- A task that ends after you said no, with nothing further done, is reported as not achieved, whatever the model called it.
- Nothing is signed with an Apple Developer ID. A download made with a browser is held back by macOS until you allow it, and the app's permissions have to be granted once.

### The Mac app

- A menu-bar app with a task window on a shortcut: typed and spoken tasks, a settings window, a panel that shows each step and the model's reason for it, and the last task's record.
- A glowing orange frame around the screen for as long as a task has it. It pulses while the task works and is steady and dim while it waits for you. A task run from a terminal shows it too, where `clawdive` is the engine inside the app.
- Settings for everything that used to need the config file: models, the lists of apps and sites with the apps picked from the Applications folder, private apps, stored credentials, approval on the phone, and whether other agents may hand over tasks.
- Audit Trail… in the menu lists the recorded tasks, shows everything one did, and checks that the record and the approval log are as they were written.
- Check for Updates… asks GitHub for the latest release. The app can look once a day and tell you or install it; it is off unless you switch it on, a download is checked against the release's checksums, and an update signed differently from the app in use is never installed unasked. See [docs/updates.md](docs/updates.md).

### Privacy

- Three ways to do a task, the least revealing first: command-line tools, then the window in front as macOS describes it in words, then screenshots. A task done from the outline sends no picture. See [docs/outline.md](docs/outline.md).
- Apps you keep private are left out of screenshots and outlines, and a script cannot get around that: an AppleScript is read before it runs, and one that names a private app, or looks at apps it does not name while any app is private, is refused.
- Text that looks like a secret is blacked out on the Mac before anything is sent, on the screen and in what tools print. One-time codes are known in English, German, French and Italian.
- A small model on your own Mac can read what is about to be sent and hold back what it calls private, such as a personal chat or a bank statement. See [docs/privacy-check.md](docs/privacy-check.md).
- Stored credentials are typed by ClawDive itself, into a password field only and on the credential's site only. The password is in no request to a model, no prompt, no log and no recording. See [docs/credentials.md](docs/credentials.md).
- Where private windows take up most of the screen, the task says so and asks you to hide or quit the app. The model is told not to move windows or switch desktops to see past them.
- The README now leads with privacy: what leaves the Mac at each stage, where each model runs, and every privacy setting in one place.

### What you are asked about

- Lists of sites and apps say where the agent may work: what is listed is used unasked, what is blocked is refused without a question, the rest is asked about once per task. Apps have a right each, everything or looking only. In a browser you listed for everything, a site on no list is not asked about. See [docs/sites-and-apps.md](docs/sites-and-apps.md).
- The button or link under a click is looked up, also in Chrome and apps built on it, and a click on Send, Pay, Delete and the like is asked about by its name. "Empty Bin" counts like "Empty Trash".
- Return and Space are asked about when they would press such a button: `press return, which presses the button "Delete"`.
- Scripts go by the same lists as actions by hand. A script that sends, deletes, pays or quits says so in its prompt. A yes to an app holds for the rest of the task, the scripts that follow in it included.
- Fewer prompts where nothing is at stake: an app is asked about once per task, not per action, and one line of text with Return at its end is not asked about.
- A click is not made if the spot it aims at changed while the model was deciding, an address is not typed over a page you had open, and nothing is typed into a password field.
- An app that does not come to the front fails the action, so keys do not land in the app that was still there.
- The agent pauses when you use the mouse or keyboard yourself. A task ends at a cost limit as well as a step limit.

### Approval on your phone

- A prompt says what you are agreeing to: the action, what a yes brings about and how far it goes, why it is asked, which task it belongs to and who started it, and for how long you can answer.
- A second notification says how a question ended, whoever answered and when nobody did.
- An answer counts once, and only if it came in while the question stood. The log says who answered as far as that can be known, with a name you give the phone.
- A question of the model's can be answered on the phone with "Done, carry on" or "Stop", where nobody at the Mac is asked.
- `clawdive approval notify TEXT` sends the phone a plain notice, for a script of your own that needs you at the Mac.
- A change to the approval log shows: entries are chained, the last is also kept in the Keychain, and `clawdive approval verify` checks both. See [docs/approval-log-integrity.md](docs/approval-log-integrity.md) and [docs/remote-approval.md](docs/remote-approval.md).

### Other agents

- The Mac app can serve other agents itself (`[mcp] in_app`, off by default): a task from OpenClaw or another agent then runs through the app, with the permissions the app has, shown on the screen, asked about in the app's dialog and stopped with Stop.
- A stop reaches a task while it waits for its model. Escape in the app and `stop_task` from an agent end it within a moment, also where the model server has gone quiet. A request that ran into its time limit is not sent again.
- "Done" is checked where nobody watches, and the result says what the check found. See [docs/completion-check.md](docs/completion-check.md).
- A task from another agent gets every check a task of your own gets. Until late in this version four of them were not passed on to such tasks; a test now fails when that happens again.
- `clawdive service install` starts the server at login. One task runs at a time, whoever starts it.
- [docs/mcp.md](docs/mcp.md) has the setup for OpenClaw, Claude Code and Claude's desktop app.

### Saved tasks

- Record yourself doing a task, check the steps ClawDive works out, and save them under a name that starts the task from then on. What you only looked at is left out.
- Per step you can have every action asked about; per task you choose the usual approval or none, and a task without questions is kept to its own apps and sites.
- A saved task can start by itself at set times. The app counts down first, waits while the Mac is busy or locked, and skips a start that comes too late. See [docs/saved-tasks.md](docs/saved-tasks.md).

### A record of everything

- Every model call, action and result of every task is written down as it happens, one file per task, chained so that a change shows. `clawdive record list`, `show` and `verify` read and check it. By default it holds sizes and hashes of what models were sent, not the content. See [docs/task-record.md](docs/task-record.md).
- A task nobody watches does not run without its record.

### Faster

- Three tools are built into the stage before the screen: `fetch` reads a public web page as text, `download` saves one, and `applescript` runs a script. A lookup that took dozens of screen steps can be a few commands. `fetch` and `download` reach public addresses only, never this Mac or the local network.
- The screen is watched after each action and the task goes on when it is still, in place of a fixed pause. A wait the model asks for ends once the screen has changed and come to rest.
- Several actions per model call.
- The task log ends with where the time went: the model, screenshots, actions, pauses and waiting for you.

### Models

- A second model can find positions: the screen model names what it wants to click and the pointer model says where that is. See [docs/pointer.md](docs/pointer.md).
- `clawdive calibrate` finds out which coordinate system a model answers in.
- A spoken task can be written down by a voice model, also one that runs on the Mac through Ollama.
- Keys can be kept in the macOS Keychain (`clawdive key set`).

### Finding out what happened

- `clawdive doctor --look` says what ClawDive can read of the app in front: its page's address, what is under the pointer, what has the keyboard's focus and what Return would press.
- `scripts/selftest/selftest.py` runs five real tasks on a Mac, answers their prompts through a stand-in for the phone, and checks the results against facts: the document holds the line, the file is in the folder, Safari showed the page. See [scripts/selftest/README.md](scripts/selftest/README.md).
- Fourteen benchmark tasks in [docs/benchmarks.md](docs/benchmarks.md).

### Proved

27 proofs with Kani, up from 14. New: what an entry of the site and app lists covers and which entry decides, for every text of up to six bytes; that a blocked site or a never-used app is refused whatever the settings and answers are; the rule for Return and Space; and that the only log which passes both the check of its chain and the comparison with its anchor is the log that was written, granted a hash that does not collide.

### What has been seen working, and what has not

This version ran on a MacBook and a Mac mini, by hand and through another agent. [docs/test-plan.md](docs/test-plan.md) lists 52 tests with where each stands: 24 seen working by hand, 3 checked by the self-test, which passed all five of its tasks on the Mac mini, 4 seen in part, 21 not run yet.

Not seen on a real Mac, among others:

- stopping a task while it waits for its model, which is tested against a model server that never answers;
- the phone's two buttons for a question, and two prompts in a row each raising an alert;
- saved tasks, their recording and their start at set times;
- installing an update, since there has been no newer release to install;
- the model on the Mac that reads what is about to be sent, and the model that finds positions.

And as before: main display only, no spoken answers, replies are not streamed, and an engine run from a terminal blanks a private app's window whole where the app leaves it out of the picture.

## 0.1.0

The command-line program: tasks on the screen with any model, the approval gate with its proofs, approval on a phone, the server for other agents, and command-line tools before the screen.
