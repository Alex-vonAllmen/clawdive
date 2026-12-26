# Approving from away: what you are asked, for how long, and what is kept

An action that needs your yes can be put to you on the Mac's screen, on your phone through [ntfy](https://ntfy.sh), or, where you allow it, through the agent that started the task. This page says what such a prompt tells you, how long and how often an answer counts, and what the approval log keeps about who answered. Setting it up is in the [README](../README.md#approval-on-your-phone).

## What a prompt on the phone says

In this order:

```text
ClawDive asks: click at (690, 445), on the button "Send"

click at (690, 445), on the button "Send"

If you allow: the button or link is pressed. What it sends, pays for, deletes or publishes is done, and ClawDive cannot take it back.
Asked because the button or link this presses sends, pays, deletes or publishes.
The model says: Send the weekly numbers to the team

Task: "Weekly report", a saved task of 4 steps, started by its schedule, with nobody at the Mac asking for it now.
It is at step 3: Send the mail to the team
Step 7 of at most 40 in this run.

You can answer for 2 min, until 08:16. Each button works once. No answer declines.
Log entry 58:9f2c41d0a3b1
```

| Part | What it is |
|---|---|
| The first line and the title | The action, as the dialog on the Mac words it. |
| If you allow | What your yes brings about. For an app or a site on no list it says how far the yes goes: for the rest of the task. |
| Asked because | The rule that made this a question. |
| The model says | The model's own sentence on what the step is for. It is the model's word. |
| Task | The task, and who started it: typed at the Mac, started by its schedule, started from a terminal, or handed over by another agent, with the name that agent gives for itself. |
| It is at step | For a saved task: which of its steps is being done. |
| Step … of at most | Where the run stands. |
| You can answer for | How long the question stands. |
| Log entry | Where the approval log stood when you were asked. Your phone keeps it, and the Mac cannot rewrite your phone. See [approval-log-integrity.md](approval-log-integrity.md). |

With `detail = "minimal"` under `[approval.ntfy]`, nothing of the action or the task goes through the ntfy server: the prompt names the kind of action ("typing text"), the kind of consequence, the reason, and who started the task. You then decide with less to go on.

## After the answer

When a question is settled, however it was, a second notification says so: "Allowed from your phone", "Declined on the Mac", "Allowed by the agent that started the task, not by you", or "Expired and declined: nobody answered in 2 min". It names the action, and carries the log entry of the answer.

ntfy can put such a notification in the place of the one it belongs to. Its Android app and its web app do. **Its iPhone app does not** (ntfy's documentation lists updating notifications for Android and the web only): there the outcome arrives as a notification of its own, and the question stays in the list with its two buttons. They do nothing any more.

An answer from the phone itself does not ring a second time. One given in your place by an agent does.

## An answer counts once, and only in time

- **One code for one question.** The two buttons post `allow <code>` or `deny <code>`. The code is 32 random hex digits, made for that question and never used again. A reply with another code is not an answer to anything.
- **The first answer settles it.** From then on the question hears nothing. A second tap, the same reply sent again by someone who read the topic, and an answer on another channel all go nowhere. On the Mac the dialog is taken down.
- **Only while the question stands.** The Mac's clock ends the wait after `timeout_secs`. Beside that, a reply counts only if the ntfy server took it in between two seconds before the question and two seconds after its end, by the server's own clock. A reply that was held back and delivered late, or replayed later, is outside that span.
- **A yes is for one action.** It lets that action through. Two things reach further and say so in the prompt: a yes about an app or a site on no list holds for the rest of that task, and ends with it.
- **Anything else declines.** No answer, a lost connection, a prompt that could not be sent with no other channel to ask on, and an answer that could not be written to the log.

What this does not protect against: whoever can read your topic can answer in your place while a question stands. The topic is a password. An ntfy server with accounts and an access token (`token_env`) narrows who can.

## When the model asks you something

A model that cannot go on by itself asks: which of two people is meant, or to do something at the Mac that it must not do, such as answering a permission dialog of macOS. Buttons on a phone cannot carry a typed answer, so what the phone offers depends on who else is asked.

| Who is asked | What the phone gets |
|---|---|
| `ask = "both"`, and you are at the Mac or a terminal | The question, as a notice. You answer at the Mac, in words |
| `ask = "remote"`, or a task another agent started | The question with two buttons, and the task waits for them |

The two buttons:

- **Done, carry on.** The task goes on. The model is told that you pressed this on your phone and said nothing more, so that it does not read an answer into it.
- **Stop.** The task ends, as stopped by you on your phone.

The wait is the one for approvals (`timeout_secs`), and each button works once, by the same rules as below. With no answer in time, the question goes where it went before: to the agent that started the task, which ends the task so that it can be started again with the answer in it, or to the Mac. While the question stands, an agent that started the task is told that it is with you, and in what words.

With `detail = "minimal"` the question's words stay on the Mac. The phone is told that there is one, and gets no buttons.

A stop sent by the agent meanwhile takes effect when the question ends, not before.

## Every time limit

| What | How long | Where it is set |
|---|---|---|
| A prompt can be answered, on every channel at once | 120 s; 1 to 3600 | `timeout_secs` under `[approval]`, or Settings, Approval |
| Slack around that span for a reply's stamp on the ntfy server | 2 s before, 2 s after | fixed |
| A question waits after the notification before it, so that the phone alerts for each | 1.5 s at most | fixed |
| Listening again after the connection to ntfy drops | every 10 s, until the prompt ends | fixed |
| ntfy keeps a message, the question included | 12 hours on the public server | the ntfy server's own setting |
| The Mac app has to show a prompt and send back the answer | 600 s at most, and never longer than `timeout_secs` | fixed |
| The Mac app has to capture the screen or perform an action | 60 s | fixed |
| The Mac app has to say whether an agent's task may begin | 10 s | fixed |
| One call of another agent waits for a task | 45 s; up to 600 | `wait_secs` of the call, or `--wait-secs` |
| A task from an agent is stopped when its caller has gone quiet (HTTP) | 300 s; 0 for never | `abandon_after_secs` under `[mcp]` |
| A stopped task has to wind down before the caller is answered | 10 s | fixed |

A prompt that stands for an hour is answered about a screen as it was an hour ago, which is why there is an upper limit. For a task nobody is near, a short limit and a saved task whose steps need no question serve better than a long one.

## What the log keeps about who answered

Every prompt writes two lines to the approval log, and the second says where the answer came from:

```json
{"event":"requested","id":"5f0c…","at":"2026-12-24T07:14:02Z","task":"weekly report","origin":"schedule","action":"click at (690, 445), on the button \"Send\"","reason":"…","asked_on":["phone","screen"],"timeout_secs":300}
{"event":"approved","id":"5f0c…","at":"2026-12-24T07:14:08Z","answered_on":"phone","answered_by":{"device":"Sam's iPhone","ntfy_message":"xE73Iyuabi","ntfy_time":"2026-12-24T07:14:08Z"},"waited_ms":6412}
```

`origin` is how the task was started: `app`, `schedule`, `terminal` or `agent`. `clawdive approval log` shows who answered at the end of each line.

| Answered on | What is kept | What it is worth |
|---|---|---|
| `screen` | Nothing more. | The answer was given at this Mac. |
| `phone` | The id ntfy gave the reply and the second its server took it in, and the name you gave the phone (`device` under `[approval.ntfy]`). | The id and the time are the server's and can be looked up there for as long as it keeps the message. The name is your word for the phone, not a finding: **ntfy tells a subscriber neither the address nor the device a reply came from.** Two phones on one topic cannot be told apart. |
| `agent` | The name and version the agent gives for itself, and the address its request came from: a port of this Mac, another machine's address with `allow_lan`, or that it was launched on this Mac. | The address is what the Mac saw. The name is the agent's own claim, and one token is shared by every caller. |

A task that another agent starts is logged before it runs, with the same two things.

What would give more: a device of its own for each phone needs a topic of its own for each, so that the topic says which phone answered; an agent of its own needs a token of its own. Neither is built.
