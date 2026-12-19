# Engine protocol

How a host application drives ClawDive. Protocol version 1.

`clawdive engine` runs the agent with no screen, keyboard or dialogs of its own. A host starts it as a child process and the two exchange messages: one JSON object per line, UTF-8, on the child's standard input (host to engine) and standard output (engine to host). The engine accepts the same configuration flags as `clawdive run`.

## Who does what

| | Engine (Rust) | Host (the app) |
|---|---|---|
| Talks to the model | yes | no |
| Decides which actions run, and in what order | yes | no |
| Decides which actions need the user's approval | yes | no |
| Shows the approval prompt and collects the answer | no | yes |
| Captures the screen | no | yes |
| Moves the pointer, presses keys, opens apps | no | yes |
| Shows progress | no | yes |

**The rule a host must keep:** act on the desktop only in response to a `perform` request, and do exactly what it says. The engine sends `perform` only for an action that has passed the approval gate, so a host that keeps this rule cannot run an unapproved action. Approval itself is the engine's decision; the host only relays the user's yes or no.

## Start-up

The engine's first line is one of:

```json
{"type": "ready", "protocol": 1, "version": "0.1.0", "model": "anthropic:claude-opus-5-5", "max_steps": 40, "shortcut": {"action": "key", "keys": "ctrl+alt+c", "modifiers": ["alt", "ctrl"], "key": {"char": "c"}}}
```

`shortcut` is the keyboard shortcut the user chose for the host's task window (`[app] shortcut` in the config file), in the same parsed form as a `key` action in a `perform` request. A host that has a task window should register it; one that has none can ignore it.

```json
{"type": "fatal", "error": "no model server configured. ..."}
```

After `fatal` the engine exits with status 1. A host should check `protocol` and refuse a version it does not know.

The engine exits with status 0 when the host closes the engine's standard input.

## Host to engine

### `run`

Starts a task. One task runs at a time; a `run` sent while another is running is answered with an `info` event and ignored.

```json
{"type": "run", "task": "open Notes and create a note titled Groceries"}
```

### `stop`

Asks the running task to stop. The engine checks before each model call and before each action, so an action already sent to the host completes, and a model call in progress finishes first. The task then ends with a `finished` event whose `outcome` is `stopped`. To stop at once, end the engine process.

```json
{"type": "stop"}
```

### `hello`

Optional. Says which of the engine's optional requests the host answers. A host that sends none is never sent an optional request.

```json
{"type": "hello", "can": ["inspect"]}
```

Send it after `ready` and before the first `run`. Optional requests so far: `inspect`.

### `reply`

Answers a request from the engine. `id` is the request's `id`. The other fields depend on the request and are listed with each request below.

## Engine to host: requests

Each request has an `id`. The host answers every request with a `reply` carrying that `id`. Capture and perform requests time out after 60 seconds; ask after 10 minutes. A confirm request is withdrawn with `cancel` when nobody answers in time (see `confirm` below).

### `capture`

Take a screenshot of the display the agent works on.

```json
{"type": "capture", "id": 1}
```

Reply:

```json
{"type": "reply", "id": 1, "ok": true, "image": "<base64 PNG or JPEG>", "screen": {"w": 1512, "h": 982}}
```

- `image` may be any size; the engine scales it for the model.
- After a `perform`, the engine asks for captures in a row, about 150 ms apart, until two of them show the same screen (at most `settle_max_ms`, 2.5 s by default). A capture should therefore be cheap and have no visible effect: no sound, and no window of the host's that appears or disappears for it. With `settle = "fixed"` in the config there is one capture per step.
- `screen` is the size of that display in the units the host uses for input events (points on macOS). The engine uses it to turn the model's coordinates into positions for `perform`.
- On failure: `{"type": "reply", "id": 1, "ok": false, "error": "..."}`. The task then fails.

### `perform`

Carry out one approved action.

```json
{"type": "perform", "id": 2, "action": {"action": "click", "x": 641, "y": 401, "button": "left", "count": 1}}
```

Reply `{"type": "reply", "id": 2, "ok": true}`, or `"ok": false` with an `error` that is passed to the model. The reply should be sent once the action has been carried out.

Positions are in the units of `screen` from the last capture, with the origin at the top left. The actions:

| `action` | Fields |
|---|---|
| `click` | `x`, `y`, `button` (`left`, `right`, `middle`), `count` (1 to 3) |
| `move` | `x`, `y` |
| `drag` | `x`, `y` (press here), `to_x`, `to_y` (release here) |
| `scroll` | `x`, `y`, `dx`, `dy` in lines; positive `dy` scrolls down, positive `dx` right |
| `type` | `text`, `method` (`paste` or `keys`) |
| `key` | `keys` (as the model wrote it), `modifiers`, `key` |
| `open_app` | `app`, the application's name |

For `key`, `modifiers` is a list drawn from `cmd`, `shift`, `alt`, `ctrl`, `fn`, and `key` is one of:

```json
{"char": "a"}
```

```json
{"named": "return", "mac_key_code": 36}
```

Named keys are `return`, `tab`, `space`, `escape`, `delete`, `forward_delete`, `up`, `down`, `left`, `right`, `home`, `end`, `page_up`, `page_down` and `f1` to `f12`. `mac_key_code` is the macOS virtual key code, which is the same on every keyboard. A `char` key depends on the keyboard layout and is for the host to map.

With `method` `paste`, the host should put `text` on the clipboard, paste it and restore what was there. With `keys`, it should type the text key by key.

`open_app` should reply once the app is in front, so that the next action reaches it.

### `inspect` (optional)

Sent only to a host whose `hello` lists `inspect`. Asks what control is at a screen position, before a click there. Positions are in the units of `screen`.

```json
{"type": "inspect", "id": 7, "x": 641, "y": 401}
```

Reply:

```json
{"type": "reply", "id": 7, "ok": true, "role": "AXButton", "label": "Send"}
```

- `role` is the kind of control in the platform's words (`AXButton`, `AXLink`, `AXMenuItem` on macOS); `label` is its title or accessible description.
- Where the element under the pointer is the text or image inside a button or link, answer with the button or link: look up to a few levels above it for something that can be pressed, and give that element's role with the text found.
- Reply `{"ok": false}` when nothing can be read there. The engine waits two seconds and then goes on without an answer.

The engine uses the answer for one thing: a click on a button, link or menu item whose label says that it sends, pays, deletes or publishes is put to the user in a `confirm`, with the control named in `action`. The answer is not sent to the model. A host must not act on an `inspect`; it only reads.

### `confirm`

Ask the user whether an action may run.

```json
{"type": "confirm", "id": 3, "action": "press cmd+return", "reason": "this shortcut sends or submits in many apps", "note": "Send it"}
```

Reply `{"type": "reply", "id": 3, "approved": true}`. Anything other than `"approved": true`, including no reply before the timeout, declines the action. `note` is the model's own description of the step and may be `null`.

When the user has set up approval on their phone as well, the engine asks there at the same time and takes the first answer. If the phone answers first, the engine sends a `cancel` event for this request.

A prompt that nobody answers within `[approval] timeout_secs` (five minutes unless changed) is declined: the engine sends `cancel` for the request and records it as timed out.

The engine records every prompt and its outcome in the approval log (see the README). The host does not need to. If the log cannot be written, the engine declines the action without sending `confirm`.

### `ask`

Put the model's question to the user.

```json
{"type": "ask", "id": 4, "question": "Which folder should I use?"}
```

Reply `{"type": "reply", "id": 4, "answer": "Downloads"}`, or `"answer": null` if the user gave none.

## Engine to host: events

Events have no `id` and need no reply.

| `type` | Fields | Meaning |
|---|---|---|
| `step` | `number`, `max`, `action`, `note` | An action is about to run. `number` counts model calls; several actions can share one. |
| `result` | `ok`, `text` | How the last action went. |
| `skipped` | `action`, `reason` | An action the model sent that was not run. |
| `call` | `model_ms`, `request_bytes`, `tokens`, `cost` | What the model call behind the current step used. `tokens` and `cost` may be `null`. |
| `model_text` | `text` | Text the model wrote outside an action. |
| `info` | `text` | A notice for the user, such as a warning about the model server's setup. |
| `cancel` | `id` | The `confirm` request with this `id` no longer needs an answer, because the user answered on their phone or the time ran out. Take the prompt down. A reply sent anyway is ignored. |
| `finished` | `outcome`, `steps`, `text`, `usage`, `timings_ms` | The task ended. |

Where the user has listed command-line tools, a task starts with them. Commands run in the engine, not in the host: the host sees their `step` and `result` events and any `confirm` request, and is asked to `capture` only if the task moves on to the screen.

`finished.outcome` is `done`, `step_limit`, `stopped` or `failed`. `text` is the model's summary, or the reason. `usage` holds `calls`, token counts, `dollars` and a ready-made `summary`; `timings_ms` holds `total`, `model`, `slowest_call`, `capture`, `action`, `pauses`, `user` and `decision` (the first reply of the command-line stage, part of `model`; zero when that stage did not run).

A host should ignore event types and fields it does not know, so that the engine can add more.
