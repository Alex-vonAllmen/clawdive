# Changes

## Not yet released

**Lists of sites and apps.** `[sites]` and `[apps]` say where the agent may work: what is on a list is used unasked, what is blocked is refused without a question, and the rest is asked about once per task. Apps have a right each, everything or looking around. In the Mac app the page a browser shows is held to the list of sites however the browser got there, and a blocked page is blacked out before the screenshot is sent. Prompts name the site and the app and can put them on the list. `clawdive sites` and `clawdive apps` edit the lists. With nothing listed, a task now asks about each app and site it uses; `unlisted = "allow"` restores the old behaviour. See [docs/sites-and-apps.md](docs/sites-and-apps.md).

**Saved tasks.** Record yourself doing a task, check the steps ClawDive works out, and save them under a name that starts the task from then on. What you only looked at on the way is left out of the steps. Per step you can have every action asked about; per task you choose the usual approval or none, and a task without questions is kept to its own apps and sites. `clawdive task` lists, derives, saves and runs them. A saved task can start by itself at set times: the app counts down first, waits while the Mac is busy or locked, and skips a start that comes too late. See [docs/saved-tasks.md](docs/saved-tasks.md).

**Credentials no model sees.** Store a sign-in with `clawdive credential add` or in Settings. The model asks for it by name; ClawDive types it itself, into a password field only and on the credential's site only, after asking you or for a saved task you gave it to. The password is in no request to a model, no prompt, no log and no recording. See [docs/credentials.md](docs/credentials.md).

**A change to the approval log shows.** Entries are numbered and chained by a hash, the last one is also kept in the Keychain, and a phone notification names the entry it belongs to. `clawdive approval verify` checks all three. See [docs/approval-log-integrity.md](docs/approval-log-integrity.md).

**The window's outline before any screenshot.** A task that needs the screen is first tried from the window in front as macOS describes it, in words: buttons, fields and text, which the model acts on by name. No picture is sent for a task done that way, and a model that cannot see pictures can do it. Private apps, blocked pages, hidden fields and secrets are kept out of the outline. The task goes on with screenshots when the outline does not show what it needs. `outline = false` under `[agent]` turns it off; only the Mac app can read an outline. See [docs/outline.md](docs/outline.md).

**A model on the Mac reads what is about to be sent.** With `[models.guard]` set to a small local model, the text of a screenshot (app by app), the outline of a window and what a tool printed are read on the Mac before they go to a model elsewhere. What the guard calls private, such as a personal chat or a bank statement, is put to you first, or held back unasked with `when_private = "hold"`. A no keeps that app out for the rest of the task. What the guard could not read is not cleared. The guard has to run on this Mac. `clawdive doctor` tries it on made-up text. See [docs/privacy-check.md](docs/privacy-check.md).

**"Done" is checked where nobody watches.** A task another agent starts through MCP, and a scheduled one, has its result looked at by one more model call before it is reported as done: given the task, the steps with their results and the last screen, it says whether the evidence shows the task was carried out. A task found not done goes back to the agent once; if the check still says so, the result is reported as "Not confirmed", and the MCP result carries a `check` field. `completion_check` under `[agent]` is `"unwatched"`, `"always"` or `"off"`, and `[models.checker]` names another model for it. See [docs/completion-check.md](docs/completion-check.md).

**A record of everything a task did.** Every model call, action and result of every task is written down as it happens, one file per task, in one shape for every event (after the AgentTrace proposal, arXiv:2602.10133). Events are chained by a hash, finished tasks are sealed into an index whose end is also kept in the Keychain, and `clawdive record verify` names what was changed. By default the record holds sizes and hashes of what models were sent, not the content; `detail = "full"` under `[record]` adds it. A task nobody watches does not run without its record. `clawdive record list` and `show` read it. See [docs/task-record.md](docs/task-record.md).

**Version and updates in the app.** Settings shows the version in use. Check for Updates… in the menu asks GitHub for the latest release and offers to install a newer one; "Look for a newer version" in Settings (`updates` under `[app]`) has the app look once a day, and either tell you or install it. It is off unless you switch it on. A download is checked against the release's checksums and the app in use is kept beside the new one. An update that is signed differently from the app in use is never installed unasked, because macOS would want the app's permissions granted again. `clawdive update check` and `update install` do the same from a terminal. See [docs/updates.md](docs/updates.md).

**Apps are picked, not typed.** Settings lists the apps ClawDive may use and the apps kept out of screenshots as rows with the app's icon: a choice of Everything, Look only or Never for the first, a switch for the second, and Add an App… to pick one from the Applications folder. An app added this way is known by its bundle identifier, so it is recognised in every language and after it is renamed; `[apps]` and `private_apps` take a name or an identifier per line, and lines with names work as before. A prompt's Always Allow lists the app by identifier too. `open_app` is held to the lists by asking the desktop which app a name stands for. See [docs/sites-and-apps.md](docs/sites-and-apps.md).

**A second model can find positions.** With `[models.pointer]`, the screen model names what it wants to click, "the Send button", and the pointer says where that is on the same screenshot. The screen model then need not be good at positions, which widens the choice to fast, cheap and local ones. The pointer is sent the screenshot and the description, nothing else, and one elsewhere is not used while the screen model runs on the Mac. Its answer passes the same gate and checks as any position. See [docs/pointer.md](docs/pointer.md).

**Two fixes from the first run on a Mac.** An address is no longer typed into a browser tab you had open: the first try in a task is held back and the model told to press cmd+t first, because the instruction alone was not followed and a page that was open was replaced. And links in a page that `fetch` read are kept whole. The filter for secrets had blanked a token inside a link, which left a link that looked right and opened the wrong thing; text outside addresses is blanked as before.

**A script no longer gets around private apps.** Found in the first test of private apps on a Mac: asked to describe the windows on the screen, the model listed them with an AppleScript through System Events, and the window titles of Passwords and Messages went to the model, with one approval that did not say so. A script is now read before it runs. One that names a private or never-used app is refused, and while any app is private so is one that looks at apps it does not name. Lines that a script prints about a private app are kept back as well. See [docs/command-line-tools.md](docs/command-line-tools.md).

**Scripts go by your lists.** An AppleScript is held to the lists of apps and sites as an action by hand is. Within apps you listed for everything, with nothing that sends, deletes, pays or runs something else, it runs without a question; before, every script asked, even one that opened a page in a browser you had allowed for everything. For an app listed for looking only, or on no list, the question says so, and a blocked site in a script is refused. A script of several lines is shown in the prompt as it is written, not on one line with its line breaks spelt out. And a task that was refused by your lists is no longer sent back twice to try another way.

**A prompt on the phone says what you are agreeing to.** It now gives, in this order: the action, what a yes brings about ("If you allow: …", with how far the yes goes for an app or a site), why it is asked, the model's own sentence, which task it belongs to and who started it (typed at the Mac, started by its schedule, from a terminal, or handed over by another agent), which step of a saved task and of the run, and for how long it can be answered. `detail = "minimal"` still sends nothing of the action or the task.

**The phone is told how a question ended.** Whoever answered, and when nobody did, a second notification says so. It carries the question's sequence id, so ntfy's Android and web apps put it in the question's place and the buttons go. ntfy's iPhone app does not update notifications: there it arrives below the question, whose buttons do nothing any more.

**An app that does not come to the front fails the action.** `open_app` used to wait 4 seconds and report success either way, so keys sent next could land in the app that was still in front. It now asks the app forward a second time, waits up to 10 seconds more, and fails with the name of the app that is in front, which ends the call and has the model look again.

**Tasks from other agents get every check.** A task that came in over MCP ran through a wrapper around the desktop which did not pass four things on: what Return would press, the address of the page in front, the window's outline, and stored credentials. So in every such task, from `clawdive mcp` and from the Mac app alike, the rule for Return never applied, the lists of sites covered only typed and fetched addresses, the outline stage was skipped, and a credential could not be filled in. All four are passed on now, and a test fails when the wrapper and the desktop's interface differ. Found by the self-test on a real Mac.

**Return on a dialog's default button is found.** The rule that asks before Return presses a button that sends or deletes looked for the default button in the window of the element that has the focus. In a plain dialog of macOS the focus is the window itself, and the rule found nothing. It now takes that window as it is, and also looks at the front app's focused window and at a dialog that floats above the apps' windows, whoever owns it. Found by the self-test on a real Mac.

**A self-test that runs real tasks.** `scripts/selftest/selftest.py` hands ClawDive tasks over MCP on a Mac, answers their prompts through a stand-in for the phone that runs inside the script, and checks the results against facts: the file is in Documents, the document holds the line, a scroll is in the record. It works on a copy of the config with an engine and records of its own, declines every prompt a test does not expect, and writes a report. Five tasks to begin with, all of them about the screen: they run without command-line tools, which ClawDive would otherwise try first. `doctor --look` also says what Return would press: what has the keyboard's focus, and the default button of its window.

**What a click lands on is asked of the app too.** The lookup went through macOS's element for the whole screen, which on a real Mac was seen to run out of time and to come back empty while the app in front answered at once. Where it gives no answer, the app in front is now asked, for what is at a place and for what has the focus. `doctor --look` says what each of the two answered.

**A question of the model's can be answered on the phone.** Where nobody at the Mac is asked, in a task another agent started or with `ask = "remote"`, the phone gets the question with two buttons, "Done, carry on" and "Stop", and the task waits for them as it waits for an approval. Before, the phone was only told, and a task from an agent ended at once. An unanswered question goes where it went before. The calling agent is told that a question is with the owner (`waiting_for_answer`).

**The button is the reason given.** A click the model flagged, on a button whose label says it sends or deletes, is asked about because of the button, not because of the flag.

**`clawdive doctor --look`.** Waits a few seconds, then says what ClawDive can read of the app in front: whether it took the request to describe its windows, what address its page has, and what is under the pointer, each with the error macOS gave where there was one. For finding out why a button's name or a page is not seen. Nothing is clicked.

**Buttons in Chrome have names, and the command line reads the page's address.** Chrome and apps built on it are asked once to describe their windows, so that a click on "Send" on a web page is known as that and asked about by its label. `clawdive run`, `clawdive mcp` and the service now read the address of the page in front as the Mac app does, so the site lists also cover a page that was already open or reached by a link.

**Phone prompts, after the first real run.** A question waits up to 1.5 seconds after the notification before it, because one sent in the same second as the last answer's notice raised no alert on an iPhone. The Return key reads "then press Return" in the title and in the notice of how a question ended, as it does in the text. Who started a task has a line of its own. A task stopped by the agent that started it, or by that agent's silence, is no longer announced as stopped by the user.

**An answer counts once and in time, and the time has a ceiling.** The first reply with a question's code settles it and the question hears nothing after. A reply counts only if the ntfy server took it in while the question stood, by the server's own clock, which keeps out one that was delivered late or replayed. `timeout_secs` is now 3600 at most, and 120 where a config file does not set it (it was 300); a file that names 300 keeps it. All time limits are in `docs/remote-approval.md`.

**The log says who answered, as far as that can be known.** Each answer is logged with `answered_by`: for the phone, the id and time ntfy gave the reply and a name you give the phone (`device`, also in Settings); for an agent, the name it gives for itself and the address its request came from. A task started by another agent is logged with the same. ntfy tells a subscriber nothing about the device that replied, so the phone's name is your word, and the docs say so. Each prompt's line also says how its task was started.

**"Empty Bin" is asked about like "Empty Trash".** On a Mac set to British English the Trash is the Bin, and the list of button words knew only the American names. A click on "Empty Bin" or "Move to Bin", and a press of Return on a dialog whose highlighted button is one of them, went unasked. Found in a test on a real Mac, where the model happened to ask by itself.

**A tool that is not listed is refused with the names of those that are.** A task from another agent tried `open`, then `osascript`, before it used the built-in `applescript`: two model calls for nothing.

**The chain of the approval log and the task record is proved.** Three more Kani proofs, 27 in all. The main one: granted a hash that does not collide, the only file that passes both the check of the chain and the comparison with its anchor is the file that was written. Whatever is done to a log, an entry changed, removed, put in, moved, or the whole rewritten with fresh hashes, shows in one of the two checks. For this the chain's logic moved from the engine into the core, written for any hash, and is checked there with a hash whose value is the whole history it was computed from. Breaking the logic on purpose in eight ways failed a proof each time. What stays an assumption is SHA-256 itself.

**A crafted entry number no longer overflows the check.** An entry numbered with the largest number a log can hold made `approval verify` and `record verify` add one to it: a crash in a debug build, a wrapped number in a release build. Found while moving the code; the walk now treats that number as having no successor.

**The rules for sites and apps are proved.** Seven more Kani proofs, 24 in all. What an entry covers: `example.com` covers itself and its subdomains and never `notexample.com` or `example.com.evil.test`, and `/rust-lang` never `/rust-language`, for every text of up to six bytes. Which entry decides: the more specific one, with a tie going to the block list. And what comes of it: a blocked site or a never-used app is refused whatever the settings and answers are, a no during a task is final, and an app listed for looking is changed only after a yes. For this the matching moved onto bytes and the deciding from the engine into the core; the engine now only puts the core's verdict into words. Each proof was checked by breaking its rule on purpose: all nine breaks were caught. Not proved: how a written address is turned into host and path.

**A frame around the screen while a task has it.** The Mac app draws a glowing orange frame along the edges of the screen from the moment a task first looks at it or acts on it until the task ends. It pulses while the task works and is steady and dim while it waits for you, at a prompt or because you took the mouse. A task that only runs commands shows none. The frame is four thin windows that let every click through and are never in a screenshot. `[app] screen_frame = false`, or the switch in Settings, turns it off. Not seen on a real Mac.

**More in the settings window.** The model that finds positions on the screen (`[models.pointer]`: service, model, coordinate system), the address other agents reach ClawDive at, and whether the agent that started a task may answer its approval prompts. `clawdive set --pointer-preset` is the command behind the first.

**Return and Space are asked about when they press a button that sends or deletes.** Only clicks were held to the label of what they land on. A dialog asking "Delete 14 items?" has Delete as its highlighted button, and Return presses it; so does Space on a button that has the keyboard's focus. Before either key is pressed, and before text that ends in Return, ClawDive now asks macOS for the focused element and the window's default button and puts the same question as for a click: `press return, which presses the button "Delete"`. The rule is in the proved core, with a proof of its own (17 in all). Not seen on a real Mac.

**A recorded task no longer lists a site that was only in front.** A task made from a recording was allowed the sites of every picture shown to the model, the first included. A page that happened to be open when the recording began ended up among the task's sites, as `ft.com` did in a task about something else. Only the apps and sites the person worked in count now: those a click or typing led to, or that were clicked on.

**The Mac app can serve other agents.** With "Let other agents hand ClawDive tasks" in Settings (`[mcp] in_app`), the app answers the Model Context Protocol itself while it runs. A task from OpenClaw or another agent then runs through the app: with the permissions the app has, announced and shown on the screen, asked about in the app's dialog, and stopped with Stop. Until now that took a second program, `clawdive mcp --http`, with permissions of its own and nothing on the screen. Off by default. The menu shows the address while a port is open. Not yet run on a real Mac.

**The audit trail in the app.** The menu has Audit Trail…: a window that lists the recorded tasks, shows everything one task did, and checks that the record of tasks and the approval log are as they were written. Until now that took a terminal.

**A task that was not achieved is listed that way.** `clawdive record list`, and the list in the audit window, said "done" for a task that ended with "Not achieved". They say `not_achieved`.

**A script that sends says so.** A prompt for a script that holds a word such as send, delete, pay, quit or submit ends with a line that names the word. In a test, a script that wrote and sent a mail was put to the user like any other script, and approved.

**A browser listed for everything is used for everything.** In a browser you put on your list of apps for everything, a site that is on neither list of sites is no longer asked about: going to pages is what a browser is for. A site under "Never used" is refused there as anywhere, and the fetch and download tools ask about a new site as before. A browser that is used unasked only because apps on no list are does not count.

**The lists hold from the next task on.** The app's engine read the lists of sites and apps once, when it started. A site blocked with `clawdive sites block` while the app was running was asked about, not refused, until the app restarted. The settings are now read again before every task.

**A task that ends after a no is not "Done".** When you decline an action, or your lists refuse it, and the task ends without anything further being done, it is reported as not achieved, with the red mark in the app, whatever the model called it. It does not go on to try the same on the screen. A saved task stops at a step whose action you declined. In a prompt for a script, what your lists say about it now stands on a line of its own after the script. A prompt for typed text that ends with Return says "then press Return" in place of showing `\n`. A task is also not sent back to try another way after you were asked a question in it, or after a site on your blocked list was refused.

**One-time codes in German, French and Italian.** The filter for secrets knew codes only as English words them. "Ihr Bestätigungscode lautet …", "code de vérification …" and "codice di verifica …" are blanked now, in tool output and on the screen.

**Fewer prompts.** An app that is on none of your lists is asked about once per task, and the answer covers everything in it; before, opening an app and then typing in it were two questions, and Always Allow on the first listed the app for looking only. And one line of text with Return at its end is no longer asked about, as an address already was not: a file name in a save dialog and a search are typed and confirmed the same way, and a press of Return was never asked about. Text with a line break inside it still asks.

**Less waiting between steps.** A wait the model asks for after an action ends once the screen has held still for a moment, if that action had already changed what the screen shows; before, such a wait ran its full time because nothing further changed. A key press or typed text that another action of the same call follows is checked for a still screen sooner. The task log now ends with where the time went: the model, screenshots, actions, pauses and waiting for you.

**The README leads with privacy.** What leaves the Mac at each stage, where each model runs, and every privacy setting are in one section. The long setup texts moved to [docs/mcp.md](docs/mcp.md), [docs/voice.md](docs/voice.md) and [docs/command-line-tools.md](docs/command-line-tools.md).

None of the eleven features has run on a real Mac yet.

## 0.2.0

The first version with the Mac app in it.

**The Mac app.** A menu-bar app with a task window on a shortcut, in place of the terminal: typed and spoken tasks, a settings window, a status panel that shows each step and the model's reason for it, a record of every task (menu: Show Last Task), and a restart by itself when a newer build is put in its place.

**Faster.**

- Three tools are built into the stage before the screen. `fetch` reads a public web page as text, `download` saves one into Downloads, and `applescript` runs a script. A lookup that took dozens of screen steps can be a few commands.
- A wait the model asks for ends as soon as the screen has changed and come to rest.
- The screen is watched after each action and the agent goes on when it is still, in place of a fixed pause.
- Several actions per model call.

**Safer.**

- The button or link under a click is looked up, and a click on Send, Pay, Delete and the like is asked about by its name.
- Apps you keep private are left out of screenshots, and text that looks like a secret is blacked out, on the Mac, before anything is sent.
- Nothing is typed into a password field, one key at a time included.
- The agent pauses when you use the mouse or keyboard yourself.
- A click is not made if the spot it aims at changed while the model was deciding.
- A task ends at a cost limit as well as a step limit, and is ended when it is stuck.
- `fetch` and `download` reach public web addresses only, never this Mac or the local network.

**More persistent.** The agent is told to keep trying other ways, and a task it gives up on with turns to spare is sent back to it twice. A task that still fails is reported as not achieved, not as done.

**Models.**

- A spoken task can be written down by a voice model, also one that runs on the Mac through Ollama.
- `clawdive calibrate` finds out which coordinate system a model answers in. Most models are right in only one.
- Keys can be kept in the macOS Keychain (`clawdive key set`).

**Running without a terminal.** `clawdive service install` starts the server for other agents at login. One task runs at a time.

**For trying things out.** Fourteen benchmark tasks in `docs/benchmarks.md`, and scripts that try a model on a pictured screen in `scripts/model-trials`.

Not in this version, and not hidden: nothing is signed with an Apple Developer ID, so macOS asks before the first start; the built-in tools, the early end of waits, the check before a click and `calibrate` were built after the last session on a real Mac and have not run on one.

## 0.1.0

The command-line program: tasks on the screen with any model, the approval gate with its proofs, approval on a phone, the server for other agents, and command-line tools before the screen.
