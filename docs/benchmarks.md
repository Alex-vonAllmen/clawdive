# Benchmark tasks

Real tasks, kept word for word, that ClawDive is run against again after changes to the agent. They are here because each one once went wrong in a way that taught something. A change that makes one of them worse is a regression, however good it looks elsewhere.

These are run by hand on a real Mac: they use the live web and real apps, so no two runs see quite the same screen, and a single run proves little. Record every run, failures included.

## How to run one

In the Mac app, give the task exactly as written below. Afterwards the menu's Show Last Task has the steps, the outcome, the cost and the time. From a terminal:

```bash
clawdive run "the task, exactly as written"
```

Before a run, note the commit (`clawdive --version`) and the models in use (`clawdive config`). Start from the state the task describes, and with nothing left over from an earlier run.

## What to record

| Field | Meaning |
|---|---|
| Date and commit | When, and which build |
| Models | The main model and, if set, the one for commands |
| Outcome | Achieved, not achieved (the agent's own word), stopped at a limit, or failed |
| Checked | Whether a person looked at the result and it met "Done means" below |
| Steps | Steps taken, of the limit |
| Sent back | How often an early "not achieved" was sent back |
| Cost and time | As reported at the end of the run |
| Notes | What went wrong or stood out |

## 1. The latest Odd Lots transcript

> Retrieve the transcript of the latest episode of Odd Lots and store it as markdown in the Downloads folder

**Why it is here.** It needs a search, picking the right result, finding a transcript that is not offered as a download, getting its text out of the page, and writing a file. The agent found the episode and gave up at the first download that did not work, twice, on two different sets of instructions.

**Start from.** A browser with other tabs open, which the task must leave alone. No transcript file in Downloads.

**Done means.**

- There is a new Markdown file in `~/Downloads`.
- It holds the transcript of the episode that is the latest on the day of the run, not an earlier one. Check the episode's title or date against the show's page.
- It is the transcript itself, in full, not a summary of it and not the page's navigation around it.
- The tabs and windows that were open before are still open and show what they showed.

**Runs.**

| Date | Commit | Models | Outcome | Checked | Steps | Sent back | Cost | Time | Notes |
|---|---|---|---|---|---|---|---|---|---|
| 2026-12-20 | before `255278b` | not recorded | gave up | n/a | not recorded | n/a | not recorded | not recorded | Searched, found the latest episode, could not download the transcript, stopped. The instructions then told the agent to say so when "stuck after a few attempts". Loaded the page into a tab that was already open. |
| 2026-12-20 | `255278b` | not recorded | gave up | n/a | not recorded | n/a | not recorded | not recorded | The instruction to give up was replaced by one to keep going. It still stopped early. |
| 2026-12-20 | `d09cebf` | not recorded | achieved | by the user; which of the four points were looked at is not recorded | a little over 30 of 40 | not recorded | not recorded | not recorded | First run with the engine sending an early "not achieved" back. Close to the step limit. |

**Open after these runs.** The numbers for all three; whether the new-tab instruction was followed; and why it took over 30 steps, which the record of the run would show.
