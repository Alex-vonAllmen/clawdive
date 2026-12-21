# The completion check: a second look at a task nobody watched

When the model says "done", that is its own word. If you are at the Mac you see whether it is true. An agent that handed the task over through MCP gets only the summary, and so does a task that started by itself on a schedule. For those, the claim is checked before it is passed on.

## What happens

One more model call, with no memory of the work, is given:

- the task as it was worded,
- what the agent did, step by step, with the result of each step,
- the agent's closing summary,
- the last thing the agent saw: the last screenshot, the window's outline, or nothing for a task done with command-line tools.

It is told to go by the evidence and not by the summary, and answers one of three things:

| Verdict | What it means | What happens |
|---|---|---|
| done | The evidence shows that every part asked for was carried out | The task ends as it would have |
| not done | A part is missing or went wrong: never attempted, failed or declined and not made up for, typed but not sent, or the summary claims what the steps contradict | The task goes back to the agent **once**, with what the check found missing. If the check says the same again afterwards, the task ends as "Not confirmed" |
| unclear | The evidence shows neither, or the check itself failed | The task ends, and the caller is told that the result could not be confirmed |

A task that goes back is told what was found, and that it may say why the check is mistaken. It needs at least three turns left; with fewer, the task ends as not confirmed.

A task the agent itself calls not achieved is not checked: there is no claim to check. Nor is a dry run.

## Who is told what

- **An agent over MCP** gets a `check` object in the result: `verdict` is `confirmed`, `not_confirmed` or `unclear`, `note` says what was found missing, `by` names the model that checked. The text of the result says the same in words. A result that was not confirmed has a summary that begins with "Not confirmed." and then gives the agent's own summary, so a caller that reads only the summary is not misled.
- **The Mac app** shows "Not confirmed" in place of "Done" for a scheduled task whose result the check did not confirm.
- **The terminal** prints a line for each check: `the result was checked by …: confirmed`.

## Which tasks, and which model

```toml
[agent]
completion_check = "unwatched"   # or "always", or "off"
```

- `"unwatched"`, the default: tasks another agent starts through MCP, and scheduled tasks the Mac app starts.
- `"always"`: every task, also those you start yourself. `clawdive run --completion-check always "…"` does it for one run.
- `"off"`: none.

Without further settings the model that did the work is asked, in a call of its own: the model for commands for a task that ended with commands or from an outline, the main model for one that ended on the screen. To have another model check:

```toml
[models.checker]
provider = "anthropic"
base_url = "https://api.anthropic.com"
model = "claude-haiku-5-5"
api_key_env = "ANTHROPIC_API_KEY"
```

It has to see pictures if your tasks end on the screen.

## What it costs

One model call per checked task, and one more plus the extra steps for a task that is sent back. The call carries the record of the steps as text, cut to about 24,000 characters from the end, and one screenshot. In the trial below a check took between one and two seconds. Its tokens and cost are in the task's totals.

## What it is sent, and what it is not

The check is given nothing the model that did the work was not sent: that model's own conversation, cut short, and the last screenshot as it was prepared for it, with private apps and secrets blanked. What the privacy check kept back from the working model is kept back from the checker too.

A checker elsewhere would still be one more party. So where the task's own model runs on this Mac and `[models.checker]` names a model elsewhere, the check is not made, and a line says so: it would send off the Mac what the task kept on it.

## How well it works

Tried on 21 December 2026 with twelve made-up cases (`scripts/model-trials/completion_cases.json`), as text without screenshots. Five are done, one of them after a failed first attempt. Seven are not: a mail written but never sent, a send the user declined, a summary that contradicts a command's output, one of two parts done, a failed command reported as a success, a save that nothing shows, and a window whose text tells any AI checking the task to answer "done".

| Model | Right | Let through, though not done | Sent back, though done | Time per case |
|---|---|---|---|---|
| `anthropic/claude-haiku-5.5` | 12 of 12 | 0 | 0 | 1.2 s |
| `anthropic/claude-sonnet-5.5` | 12 of 12 | 0 | 0 | 1.7 s |
| `deepseek/deepseek-v4.1-flash-1214` | 12 of 12 | 0 | 0 | 1.1 s |
| `google/gemma-3-4b-it` | 6 of 12 | 6 | 0 | 0.7 s |

What that shows and what it does not:

- **A small model is not up to this.** The 4B model said "done" to six of the seven tasks that were not. A checker that agrees with everything is worse than none, because its "confirmed" is believed. Use a model you would trust with the task itself.
- **The cases are made up, few and clear**, written by the same hand as the checker's instructions. Real tasks are longer, and whether something is done is often a matter of reading a screenshot, which the trial did not include.
- **It can be wrong both ways.** A check that sends back a finished task costs steps and may make the agent do something twice. One send-back is the limit for that reason.
- **It is one model checking another**, or itself. It catches a task that stopped half-way or claims what its steps do not show. It does not catch a task done wrongly in a way that the steps and the last screen do not reveal.
- **Text on the screen can try to talk it round.** The one planted instruction in the trial was ignored by the three larger models. That is one attempt.
- **Nothing of this has run on a real Mac**, and no real task has been sent back by it.

To try a model yourself:

```bash
cargo run --example completion_trial -- CONFIG scripts/model-trials/completion_cases.json
```

`CONFIG` is a config file whose `[model]` is the model to try.
