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
| 2026-12-20 | `d09cebf` | not in the record; priced at Anthropic list prices | achieved | by the user; which of the four points were looked at is not recorded | 33 of 40 | 0 | $0.62 | 3 min 28 s | Given in other words: "Find the latest Odd Lots podcast episode and store the transcript as Markdown file in my downloads folder". 33 model calls. Two approval prompts, 11 s of waiting between them. Details below. |

**What the record of the third run shows.** It is the only one of the three that was written down; the app did not keep records before it.

- It was not sent back. The agent never reported the task as not achieved, so the push-back added in that build did not come into play. What changed its behaviour, if anything did, was the wording of its instructions. One run does not show which.
- The way it went: the command-line stage found no tool for the job and handed over (2 steps, 3 s). On the screen: a search, PodScripts (nothing newer than 30 October), Podscribe (the transcript behind a login), then Metacast, which shows the transcript the publisher puts in the podcast feed. It copied the page into TextEdit, replaced the page's header with a Markdown title, cut the footer and saved to Downloads.
- About ten of the 33 steps were dead ends or repairs: a guessed address it cancelled, a selection by clicking that it gave up, the raw transcript file opened and left again, and the page reopened after closing a tab.
- Twice it typed text ending in a line break to submit it, a search and an address. Pasted text does not submit that way, so each cost another step, and the search an approval prompt for something that then did not happen. Fixed since: a final line break in pasted text now presses Return.
- It opened a new tab for its work, as told, in Safari. Whether Safari was the browser already in use was not recorded.
- By its own account the file's lines are not separated by blank lines, so a Markdown viewer runs them together, and speakers are "Speaker 1" to "Speaker 4".

**What would make this task fast.** The transcript is a file linked from the podcast's feed. Fetching the feed and that file and writing the result takes a few commands and no screen. The command-line stage had only `shortcuts` and `gh` to work with, neither of which reads a web page. A tool for that stage that fetches a page or a file, read-only, is the change this task argues for.

**Open after these runs.** A run with the task in its exact words; a person's check of the file against the four points; and the models in use, which the record does not name.
