# Saved tasks: record once, run again

A saved task is a task kept under a name, as a list of steps. You make one by doing the task once while ClawDive records, checking the steps it worked out, and saving them. After that the name starts it.

It is not a macro. The steps are sentences for the model, and a run is the agent carrying them out on the screen as it is that day. That is what lets a task recorded on Monday work on Friday, when the newest file has another name and the button has moved.

## Recording

In the Mac app: **Record a Task…** in the menu, do the task, **Stop Recording**.

While it records, ClawDive keeps:

- a picture of the main screen every second, without its own windows and without the windows of the apps you keep private;
- where you click, that you scrolled, and which shortcuts and special keys you press (`cmd+c`, `return`, `tab`);
- **how many** characters you type. Not which ones. A password typed during a recording is not in the recording.

It stops by itself after ten minutes. The recording is a folder in the Mac's temporary files and is deleted once the steps are worked out, or when you discard it.

## From recording to steps

Three things happen when you stop.

**1. The frames that differ are found.** Most of a recording is frames in which nothing happens, and frames caught in the middle of something. A frame counts when the screen has changed and come to rest.

**2. What you only looked at is set aside.** A frame is kept when something you did led to it: a click on something, typing, a key. Kept with it is the screen just before, with a red ring where you clicked. Left out are:

- **Windows you went through on the way.** Switching to a window, looking, and switching away is not doing something. If you clicked through three windows to find the right one, the three are dropped, and the model is told their names and nothing more.
- **A screen that changed by itself.** A page that went on loading, a "Draft saved" that appeared: the later, settled picture stands for it.
- Scrolling.

**3. A model writes the steps** from what is left: the pictures in order, and between them what you did. It is told to write what to do and not where to click, to say "the newest invoice" where you picked today's, to leave out the places you only passed through, never to write a password into a step, and to mark the steps that send, pay or delete.

Then you check them. Nothing is saved, and nothing runs, before you have.

### What the pictures are

The pictures in which you did something are sent to your screen model, as they were recorded. Private apps are not in them. Text that looks like a secret is **not** blacked out in them, unlike in the screenshots of a running task: keep such things out of view while you record. The app says how many pictures were sent.

### How well this works

Tried on a drawn recording of 26 frames (`scripts/model-trials/make_recording.py`): copy the newest invoice from a ledger and mail it to accounts, with a detour through two unrelated windows, one screen that changes by itself, and a final click on Send.

| | Pictures sent | Result |
|---|---|---|
| With what was done, Haiku 5.5 | 9 of 26 | The 7 steps, in 7 s. The two windows left out. "The newest invoice", not its number. Send marked. |
| With what was done, Sonnet 5.5 | 9 of 26 | The same, in 6 s. |
| Pictures alone, Haiku 5.5 | 12 of 26 | The steps, but "type the invoice's details" where it was copy and paste, and a step made of the screen that changed by itself. |
| Pictures alone, Sonnet 5.5 | 12 of 26 | The steps, with "write the details" for the paste. |

So the list of what your hands did is worth having: it is what tells a paste from typing and your action from the screen's own. A drawn recording is tidy in a way a real one is not. This has not been tried on a recording of a real screen.

### What it cannot know

- **What you read.** A number read in one window and typed into another is seen only as typing. The model is told which places you looked at and may write a step for one if a later step needs it; check for that.
- **Why.** "The newest" and "the top one" look the same in a recording.
- **Two things done in the same second**, with no frame at rest between them, are one moment.
- **A click that both switches to a window and presses something in it** counts as the way there, not as an action.

## Checking the steps

The review window shows the name, the steps, and how the task runs. Change what is wrong, remove what does not belong, add what is missing.

| Setting | What it does |
|---|---|
| **Ask**, per step | Every action of that step is put to you, on every run, whatever else is set. |
| **Approval: as I have it set** | The approval gate as configured: sending, deleting and the like are asked about. |
| **Approval: without questions** | Nothing is asked, except at the steps ticked Ask. The task is then kept to its own apps and sites and the ones on your lists. |
| **Apps and sites it uses** | Allowed for this task's runs, on top of your lists. What you blocked stays blocked. |
| **Credentials it may fill in** | Stored credentials, by name, that this task has filled in without a question. Any other is asked about each time. See [credentials.md](credentials.md). |

### How a marked step is enforced

A saved task runs in stretches: the steps up to a marked one, the marked one, the rest. Each stretch is a run of the agent with its own mode of the approval gate, and a marked step runs in the strictest one, in which every action needs a yes. So the question does not depend on the model saying which of its actions belongs to which step. It is the gate, and the gate's rule for that mode is among the proved ones.

The cost: each stretch starts with a fresh look at the screen and the whole list of steps, so a task with a marked step in the middle makes a few more model calls than one without.

### What "without questions" means

It is the gate switched off for that task, apart from the marked steps. Sending, deleting and paying in an unmarked step are then **not** asked about. What keeps such a run in bounds:

- your block lists and private apps, which hold as always;
- the confinement to the task's own apps and sites and your lists;
- the step and cost limits, which are for the whole task;
- the steps you marked.

Use it for a task you have watched run with the usual approval first.

## Running one

- From the menu: **Saved Tasks**.
- By its name as the task: in the task window, `clawdive run "Weekly report"`, or from another agent through the MCP server. Only the exact name starts it, without regard to case. A sentence that resembles a name is a task in words.
- `clawdive task run "Weekly report"`.

If a stretch ends without getting there, the task ends: the later steps build on it.

## From the command line

```bash
clawdive task list
```

```bash
clawdive task show "Weekly report"
```

```bash
clawdive task derive ~/recording --save --name "Weekly report"
```

```bash
clawdive task remove "Weekly report"
```

`derive` takes a folder of screenshots, with or without `recording.jsonl`. Tasks are files in `~/.config/clawdive/tasks`, one per task, and can be written and edited by hand:

```toml
name = "Weekly report"
about = "Sends the week's numbers to accounts."
approval = "usual"
sites = ["dashboard.example"]
apps = ["Safari", "Mail"]

[[steps]]
text = "Open dashboard.example/week in Safari and copy the total"

[[steps]]
text = "Write a mail to accounts@example.com with the total in it"

[[steps]]
text = "Send the mail"
ask = true
```

## Not built yet

- **A schedule.** Running a saved task at set times.
- **Starting one by describing it.** Only the name starts it. Matching a description would cost a model call before every task, or guess; and a task that may run without questions should not start on a guess.
- **Steps from a run.** A task the agent just carried out could be saved the same way, from its own record.
- **Secrets blacked out in the pictures of a recording.**

## What has been tested

The frame analysis, the choice of pictures, the store, the stretches and the modes are covered by the test suite, and one test goes from a recording through a stand-in model to a saved task and runs it by name through the engine. Derivation was tried live on the drawn recording above.

Recording itself, the review window and the menu exist only in the Mac app and have not run on a real Mac.
