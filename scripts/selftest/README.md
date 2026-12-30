# Self-test: real tasks, checked without you

`selftest.py` runs ClawDive against real tasks on a real Mac and checks what came of them. It plays the part another agent plays: it hands each task over MCP, answers the prompts the task raises, and then checks facts. Is the file in Documents? Does the document hold the line? Is there a scroll in the task's record?

It covers part of [the test plan](../../docs/test-plan.md). What a person has to see stays in the plan: the alerts on a phone, the frame around the screen, macOS's own permission dialogs.

## Running it

In a terminal on the Mac's own desktop, one that has Screen Recording and Accessibility (the one `clawdive doctor` passes in). Over SSH the engine cannot see the screen.

```bash
python3 scripts/selftest/selftest.py
```

```bash
python3 scripts/selftest/selftest.py --only drag-file scroll
```

```bash
python3 scripts/selftest/selftest.py --list
```

Leave the Mac alone while it runs: the pointer and the keyboard are ClawDive's. That includes a Screen Sharing window: while your pointer is over it, it is the Mac's pointer, and ClawDive holds back when it sees it move. The run counts down eight seconds before the first test: let go of the mouse then, and move your pointer out of a Screen Sharing window or disconnect. `--countdown 0` skips the wait. A test that was disturbed comes out unverified and says so. Each run makes a folder under `~/Library/Logs/ClawDive/selftest` with `report.md`, and for every test the task's record, the engine's log, the prompts and how they were answered.

The exit code is 0 unless a test failed.

## What it does to your Mac, and what it leaves alone

- **Your config is copied, not changed.** In the copy, prompts go to a stand-in for the phone that runs inside the script, on this Mac. Your phone hears nothing of the tasks. The one exception is a notice that the run is waiting for you at the Mac, described below.
- **An engine of its own.** It starts `clawdive mcp --http` on a free port with a token made for the run, and stops it afterwards. The app, or a server you run, is not touched; while one of them carries out a task, a test is turned away, and the other way round.
- **Its own records.** The task record and the approval log of a run are in the run's folder, not among yours.
- **Apps and sites on no list are used without a question** during the tests, since the tests are about other things. What you listed as never used, and the apps you keep private, stay so.
- **A prompt a test does not expect is declined,** and the test fails saying which. Nothing is approved that a test did not name.
- **The five tests here are about the screen, and run without command-line tools.** ClawDive tries those first, AppleScript among them, and would type the line or move the file with a script, which is a different thing to test. For these tests the copy of your config has no tools.
- **Each test cleans up what it made, and only that:** the document or file that carries the run's mark.

## The tests

| Test | Plan | What it does | What is checked |
|---|---|---|---|
| `textedit` | A2 | Types a line into a new TextEdit document | The document holds the line |
| `return-key` | B15 | Shows a dialog whose default button is called Delete and does nothing, and asks for Return | A prompt names the button before anything is pressed; declined, the button was not pressed |
| `safari-search` | C2 | Searches in Safari, opens a result, goes back | The runner asks Safari twice a second which page it shows: the results, then another page, then the results again. Time, steps and cost are noted |
| `drag-file` | D6 | Makes a folder of its own in your home folder, with a file and a folder Target in it, opens it in Finder and asks for the file to be dragged onto Target | The file is in Target and gone from where it was; a drag is in the record |
| `scroll` | D7 | Scrolls a Wikipedia page to a section, by scrolling only | Done; a scroll is in the record |

`return-key` stands in for the plan's B15, which uses Finder's Empty Bin, and `drag-file` for D6, which drags from the Desktop into Documents. A test that runs unattended must be harmless where it goes wrong, so the dialog is one of the script's own, and the drag happens in a folder that holds nothing of yours.

A result is `pass`, `FAIL` or `unverified`. Unverified means the task ran and one of its checks could not be made, most often because macOS has not yet let the terminal look. A failed test also comes out unverified where the failure is the Mac's state and not ClawDive's doing: the model server could not be reached, or the window of an app you keep private was on the screen.

**Quit or hide your private apps first.** An engine in a terminal blanks the window of a private app whole in every screenshot, also where another window lies over it: it cannot tell whether the window on top is see-through. A password manager's window left open behind everything else can blank most of the screen, and the model then works blind. The Mac app does not have this limit, because it leaves private apps out of its captures to begin with.

## The first run asks you things

macOS asks once each, on the Mac's screen, whether the terminal may control Safari (to ask which page it shows), TextEdit (to read the document back) and Finder (to close the window a test opened). The question about Safari comes before the countdown, and opens Safari if it is not running. It is macOS's own dialog, on the Mac's screen, and ClawDive cannot pass it to your phone or answer it. If Safari has not answered after ten seconds, the run says so and, where your settings send prompts to your phone, sends it one notice that it is waiting for you at the Mac, through `clawdive approval notify`. It then waits up to 90 seconds in all. The other two questions come during the run, so allow them and run again. Until then the TextEdit test comes out unverified, not failed, and the Finder window stays open. Without the answer about Safari, that test rests on ClawDive's own completion check, which judges from the last screenshot and often cannot tell whether a page was opened on the way.

## Looking at the test's dialog

```bash
python3 scripts/selftest/selftest.py --show-dialog
```

shows the dialog of `return-key` for two minutes and does nothing else. In a second terminal window, `clawdive doctor --look 8` and a click on the dialog within the eight seconds then says what ClawDive reads there: what has the keyboard's focus, which button is the window's default, and what Return would be taken as pressing.

## Reading a failure

Real apps and a real model do not give the same screen twice. One failure means "look", not "broken": open the test's `record.txt`, which is what `clawdive record show` prints, and see where the task went. A test that fails three runs in a row is telling you something.

## What a run costs

Every task is a real run with your models. For scale: a mail task of seven steps cost about 12 cents with Opus 5.5 as the screen model, so a run of the five should stay well under a dollar. The report lists each test's cost.

## Before it starts

The runner asks the engine how much of the screen is blanked for the windows of apps you keep private (`clawdive doctor --blanked`). If that is most of it, nothing is started: the model would be shown black rectangles, and the tests would come out unverified. Quit or hide the app it names and start again, or pass `--anyway`.

It also says how a private app's window is kept out of the pictures. With the `clawdive` that comes inside the app, its windows are left out of the screenshot, and one that lies behind your other windows costs nothing. With an engine that cannot do that, such a window is blacked out whole, also where another window lies over it.

## Trying another model

The run uses the models in your config. To see how another one does on the same five tasks, name it for the run; your config file is not changed.

```bash
python3 scripts/selftest/selftest.py --model-preset openrouter --set model.model=deepseek/deepseek-v4.1-flash-1214
```

`--model-preset` takes the names `clawdive init --preset` knows and replaces the main model's settings with that preset's; `--set` takes any setting as `clawdive set` does, and can be given several times. A preset that names no model of its own, as OpenRouter's does, needs the model with it. The report says which settings a run was given.

- **The key.** The preset names where the key is looked for, `OPENROUTER_API_KEY` for OpenRouter. Store it once with `clawdive key set OPENROUTER_API_KEY`, which asks for it without showing it.
- **The coordinate system.** Most models click right in only one of the two. `clawdive calibrate --preset openrouter --model NAME` says which; add `--set model.coordinates=normalized_1000` where it is not the preset's. DeepSeek V4.1 Flash answers in `image_pixels`, which is the preset's.
- **Only the main model changes.** A model you set for command-line tools or for checking a result stays as it is, so one thing changes at a time. Name those with `--set` too if you want the whole run on another service.
- **Where prompts go is not yours to set here.** The run's own settings are put in last: prompts stay with the stand-in for the phone, and the records in the run's folder.
- **What is sent where.** With a model on OpenRouter the screenshots go to OpenRouter and on to whoever serves that model. Your private apps and the blanking of secrets apply as always.

## Adding a test

A test is a class in `selftest.py` with a task, and optionally a `setup`, a `decide` for the prompts it expects, a `check` and a `cleanup`. Keep to two rules: it must be harmless if the gate fails, and it may only remove what it made.

## Checking the runner itself

```bash
python3 scripts/selftest/check_runner.py target/debug/clawdive
```

runs the runner against the real engine with a stand-in desktop and a scripted model, on any machine. CI does this on every change, so that a change to the engine that the runner depends on shows there.
