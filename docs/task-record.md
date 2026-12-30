# The task record: what each task did, written down as it happens

The [approval log](approval-log-integrity.md) says what you were asked and what you answered. It does not say what else a task did. The task record does: every model call, every action and its result, what was read and what was kept back, for every task, however it was started.

```bash
clawdive record list
```

```bash
clawdive record show
```

```
20:18:45.448  did    task started from terminal: "Press cmd+n, then type the word hello" (model anthropic/claude-haiku-5.5 …)
20:18:46.190  read   screenshot 1372x891, 40 KB, for the model  [6172a50b3dd9]
20:18:48.209  model  anthropic/claude-haiku-5.5 … answered in 2018 ms, 4793 tokens in, 175 out, $0.0007, 54 KB of pictures sent
20:18:48.209  did    step 1: press cmd+n  (Press cmd+n as requested.)
20:18:48.209  did      ok: Done.
20:18:49.545  did    step 1: type "hello"  (Type the word hello.)
20:18:49.545  did      ok: Done.
20:18:50.403  read   screenshot 1372x891, 40 KB, for the model  [f9a110566f8e]
…
20:18:59.018  did    task ended: done after 4 step(s), 4 model call(s). …
```

That is a real run against a stand-in desktop. `clawdive record show ID` shows another task, by the start of its id; `--json` prints the events as they are stored.

## The shape of it

The shape follows AgentTrace (AlSayyad, Huang and Pal, [arXiv:2602.10133](https://arxiv.org/abs/2602.10133)), a proposal for structured logs of what agents do. Every event has the same envelope:

```json
{"id":"58b491ce-1305-4313-986d-d05648ca8f41","at":"2026-12-21T20:17:51.528Z","surface":"operational",
 "trace":"5d47057573449f1e3e806d50f79544c5","span":"7feaeeec5dee95ff","event":"action","level":"info",
 "body":{"step":1,"action":"press cmd+s","note":"Save it"},"seq":3,"chain":"bad41fec…"}
```

| Field | What it is |
|---|---|
| `id` | The event's own id, a random UUID |
| `at` | When, in UTC, to the millisecond |
| `surface` | `operational`, `cognitive` or `contextual`; see below |
| `trace` | The task. All events of a task share it |
| `span` | A step of the task: a model call and what followed from it |
| `event` | What happened |
| `level` | `info`, or `warn` for what failed, was declined or was not cleared |
| `body` | The details, by kind of event |
| `seq`, `chain` | The event's number in the file, and the hash that ties it to the one before |

`trace` and `span` have the sizes OpenTelemetry uses, 16 and 8 bytes, so the record can be turned into spans by whoever wants that. ClawDive does not send it anywhere.

The three surfaces, and what is in each:

| Surface | Events | What they say |
|---|---|---|
| operational: what the agent did | `task_started`, `action`, `result`, `skipped`, `approval`, `question`, `info`, `task_finished` | The task as worded, where it came from, the models in use; every action with the model's note; what came of it; what you were asked and answered; what was kept back; how the task ended, with the count of calls and the cost |
| cognitive: what a model was asked and answered | `model_call`, `model_text`, `completion_check` | Which model, how long it took, tokens and cost, how many pictures went with it; the verdict of the check of a finished task |
| contextual: what was read from outside | `screenshot`, `outline`, `command`, `privacy_check` | That a screenshot was taken, its size and hash, what was blanked in it and whether it was sent; a window's outline by size and hash; that a tool printed so much, with a hash; what the privacy check read and did not clear |

## What is in it, and what is not

```toml
[record]
enabled = true
detail = "actions"        # or "full"
required = "unwatched"    # or "always", or "never"
path = ""                 # the folder; empty for ~/Library/Logs/ClawDive/record
```

With `detail = "actions"`, the default, the record says what was done and not what was seen:

- **An action is there as a line**: `press cmd+s`, `click at (690, 445), on the button "Send"`, `run gh issue list`. Typed text is cut at 120 characters and a command line at 160.
- **A result** is cut at 300 characters.
- **A screenshot is there by its hash, size and what was blanked in it.** The picture is not kept. A trace of the same run (`--trace-dir`) holds the picture, and its hash matches.
- **An outline and a tool's output** are there by size and hash, not by content.
- **A model call** is there with the model, the time, tokens and cost. What it was told and what it answered are not, beyond the actions it asked for, which are events of their own.
- **The task as you worded it and the closing summary** are there in full. So are the model's notes on its actions.

`detail = "full"` adds the content: what each model was newly told and what it answered, a tool's output as the model got it, an outline's text, typed text in a prompt up to 2,000 characters. Whatever was blanked or kept back before it reached a model is blanked or missing here too: the record holds what the model was given, not what was on the screen.

**A password from the credential store is in neither.** No model gets it and no event holds it; that a credential was filled in, by name, is recorded. Tests look for the password in the record at both details.

The files are readable and writable by your account only.

## A change shows

- **Every event is chained to the one before it**, as in the approval log: `chain` is a hash of the event and of the chain before it. Change an event, take one out or put one in, and every hash after it is wrong.
- **Each task's file is sealed when the task ends.** An entry in `index.jsonl` records how many events the file has and the hash of the last. Cut events off the end of a finished task's file, and the seal no longer fits.
- **The index is chained too, and its last entry is also kept in the Keychain.** Take a task out of the index, or cut the index short, and that shows.
- **A file that the index does not list** is reported as one that no task wrote.

```bash
clawdive record verify
```

says how many tasks and events there are and that the record is as it was written, or lists what was changed and exits with an error.

What it does not show:

- **A task that was cut short** (a crash, a power cut) has no seal. Its chain is still checked, and `verify` lists it as never sealed: nothing vouches for the end of its record.
- **Someone with your account who knows all this** can rewrite the files and the Keychain item together. The record is tamper-evident, not tamper-proof. The approval log has one more anchor, the notifications on your phone; the task record has none outside the Mac.
- **It is the engine's own account of itself.** It records what ClawDive did and was told by the desktop. It is not an independent observer of the Mac.

## A task that must have a record does not run without one

AgentTrace has logging failures never block execution. For a record meant to hold an agent to account, that is the wrong way round, so it is a setting here:

- `required = "unwatched"`, the default: a task another agent starts through MCP, and a scheduled one, does not start when its record cannot be started, and stops when the record can no longer be written. The caller gets the reason.
- `"always"`: the same for every task.
- `"never"`: a record that cannot be written is done without, and a line says so.

A task you start yourself at the Mac runs without its record by default, and tells you so: you are there to see what it does.

## A task can follow up on the one before it

A task you start is told about the tasks you gave before it, from this record. "You missed a step in the previous task" or "carry on" then means something, and a follow-up starts from where the last one was: the same browser, the page it found, the folder it wrote to.

What it is told:

- For each of your last three tasks: how you worded it, and how it ended, with the model's own summary.
- For the most recent one also what it did, step by step: each action with the model's note, what failed, and what you said no to. Sixty steps at most.

What it is not told, and who is not told:

- **Only your own tasks.** A task you typed or spoke at the Mac or ran in a terminal. Never one another agent started.
- **Only to your own tasks.** A task another agent starts is told nothing of yours: what it learned would go back to that agent in its result.
- **Only tasks the same model took part in.** What a task did with a model on this Mac is not handed to a model elsewhere because a later task uses one. So everything told was already sent to that model, or written by it.
- **Only the last 12 hours,** and only tasks that ended. Yesterday's task is not "the previous task".
- **Not for a saved task,** whose steps are its own.
- Text that looks like a secret is blanked, as in what a tool prints.

It is told as a record of what happened, not as instructions: the model is to do what the new task asks. The app and the terminal say when a task was told about earlier ones. Nothing more is kept for this than the record already holds at its default detail.

`earlier_tasks` under `[agent]` is how many tasks are told, 3 unless you change it and 10 at most. `earlier_tasks = 0` tells nothing.

Not run on a real Mac yet. It was built after a follow-up task on 30 December 2026 began by asking where the alerts were, opened another browser than the task before it had used, and ran out of steps finding its way back.

## Where it is, and how it grows

One file per task in `~/Library/Logs/ClawDive/record`, named by start time and id, plus `index.jsonl`. `CLAWDIVE_RECORD` names another folder, or `off`.

A step writes five to ten events of a few hundred bytes each at the usual detail, so a task of forty steps is on the order of 100 KB. Nothing deletes old records yet. A task's file can be removed by hand; `verify` will then report that task's record as missing, which is the point of it.

An agent that starts a task through MCP gets the task's id back as `record`, and the app's engine reports it in `finished`. The record itself stays on the Mac: no tool hands it out.

## What is not built

- **Export to OpenTelemetry.** The ids fit. Sending spans to a collector means sending what tasks did to another program, which should be a decision of yours and to a collector of yours; nothing does it today.
- **Removing old records** by age, with an entry in the index that says so.
- **An anchor outside the Mac**, as the approval log has in phone notifications.
- **The record in the Mac app, beyond a first window.** The menu's Audit Trail… lists the recorded tasks, shows one task's events and runs both checks, with what `clawdive record` and `clawdive approval verify` print. It has no search, no filter by day or app, and no export.
- **Pictures in the record.** Use `--trace-dir` for a run you want the screenshots of.

None of this has run on a real Mac yet: the Keychain anchor in particular is tested with a stand-in.
