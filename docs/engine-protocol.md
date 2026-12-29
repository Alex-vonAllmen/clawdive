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

`build` is the version with the commit it was built from, such as `0.2.0 (fc8bfad71)`, for the host to show. `updates` is `[app] updates` from the config file: `"off"`, `"check"` or `"install"`. A host that offers updates looks for a newer release only when the user asks, or once a day where this is not `"off"`, and does both by running the engine's own commands, `clawdive update check --json` and `clawdive update install --json --app PATH` (see [updates.md](updates.md)); it does not ask anyone itself.

`screen_frame` is `[app] screen_frame`: whether the host is to mark the screen for as long as a task has it. The Mac app draws a glowing frame along the screen's edges from the first `capture`, `perform` or `tree` request of a task (or the first step that runs a script) until `finished`, steady and dim while a `confirm` or `ask` is open or the task is paused. A task that only runs commands shows none.

An engine that runs without a host, in a terminal, asks for the frame itself: if it is the engine inside `ClawDive.app`, it starts the app's program beside it with `--frame` at the first look at the screen or action on it, or the first script it runs, writes `working` on that program's standard input, and closes the input when the task is over. The program draws the frame and nothing else, and ends when its input closes. An engine installed by itself draws none, and `clawdive mcp` says so when it starts.

The message also carries `voice_shortcut`, in the same form or `null`, for a task that is spoken instead of typed, and `voice`, which says how speech becomes text:

```json
"voice": {"engine": "apple", "language": "de-CH", "on_device_only": true}
```

With `engine` `apple` the host uses the system's own speech recognition, in `language` (empty for the system's), and with `on_device_only` it must not let the recording leave the machine: where the system cannot recognise that language on the device, it refuses. With `engine` `model` the host records to a file and runs `clawdive transcribe FILE`, which prints the text. Either way the host then sends an ordinary `run`.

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

`"unwatched": true` says that nobody asked for the task just now: it started by itself, on a schedule for instance. The engine then has the result checked by one more model call before it reports the task as done, unless the user switched that off (`completion_check` under `[agent]`; see [completion-check.md](completion-check.md)). Leave it out for a task the user started.

### `stop`

Asks the running task to stop. The engine checks before each model call and before each action, and ten times a second while it waits for a model: an action already sent to the host completes, and a model call in progress is given up on. The task then ends with a `finished` event whose `outcome` is `stopped`, within a moment of the `stop` also where the model server has gone quiet.

```json
{"type": "stop"}
```

### `hello`

Optional. Says which of the engine's optional requests the host answers. A host that sends none is never sent an optional request.

```json
{"type": "hello", "can": ["inspect", "windows", "read_text"]}
```

Send it after `ready` and before the first `run`. Optional requests so far: `inspect`, `windows`, `read_text`, `focus`, `page`, `tree`, `app` and `agent_tasks` (the `begin` request below). With the default settings the engine needs `windows`: the user's private apps are blanked from that list, and a host that cannot give it is sent no task past its first screenshot (see `windows` below).

### `user_input`

Optional. Tells the engine that the user has used the mouse or keyboard themselves while a task runs. It has no fields and gets no answer.

```json
{"type": "user_input"}
```

Send it for the user's own input only, never for events the host posted for a `perform`, and not more often than about twice a second. Input that answers a `confirm` or `ask` need not be reported; the engine disregards what arrived while one was open. Before its next action the engine then waits until no such message has come for `resume_after_secs`, asks for a fresh capture, and lets the model decide again. A host whose engine can read the pointer itself need not send it.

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
- Where the user keeps apps private, the request carries them as the user listed them, each a name or a bundle identifier: `{"type": "capture", "id": 1, "without_apps": ["1Password", "com.apple.MobileSMS"]}`. A host that can leave those apps' windows out of the image should. The engine blacks them out either way, from the `windows` reply, so this field may be ignored.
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

#### A stored credential

One `perform` is different from the rest. When the agent fills in a part of a credential the user stored, the host is asked to type it:

```json
{"type": "perform", "id": 12, "action": {"action": "type", "text": "…", "method": "keys", "secret": true}}
```

`secret` says that `text` is a password or a user name from the user's store. The host types it key by key and does nothing else with it: it does not log it, show it, or put it on the clipboard. It is sent only after the approval gate has let the fill through, and no other message from the engine holds it: not `step`, not `result`, not `confirm`, which name the credential and never its contents.

### `windows` (optional)

Sent with every screenshot to a host whose `hello` lists `windows`, while the user keeps any app private. Asks for the windows on the screen.

```json
{"type": "windows", "id": 4}
```

Reply:

```json
{"type": "reply", "id": 4, "ok": true, "windows": [
  {"app": "Safari", "bundle": "com.apple.Safari", "x": 0, "y": 25, "w": 900, "h": 800, "layer": 0, "covers": true},
  {"app": "1Password", "bundle": "com.1password.1password", "x": 600, "y": 300, "w": 400, "h": 300, "layer": 0, "covers": true}
]}
```

- Front to back, every window on the screen, in the units of `screen`. `app` is the owning app's name as the user knows it.
- `bundle` is the owning app's bundle identifier. It may be left out. The user's lists can name an app by its identifier, and such a line matches no window that comes without one.
- `layer` is the window level; 0 is an ordinary app window. The engine takes the frontmost window of layer 0 as the app that keys go to.
- `covers` says that this window hides what is behind it. Say `true` only if the capture cannot show a private window through it, which a host can know only if it leaves private apps out of its captures (`without_apps`). With `false`, a private window behind this one is blacked out in full.
- A window without `app`, `x`, `y`, `w` or `h` makes the whole reply unusable.

The engine blacks out the visible part of each private app's windows before the image goes to the model, refuses actions aimed there, and refuses to type while a private app owns the frontmost ordinary window. If the request is not answered, or the host does not offer it, no screenshot is sent and the task ends as `failed`.

### `read_text` (optional)

Sent after a capture to a host whose `hello` lists `read_text`, unless the user turned `redact_screen` off. Asks for the text in the most recent capture, read on this machine.

```json
{"type": "read_text", "id": 5}
```

Reply:

```json
{"type": "reply", "id": 5, "ok": true, "lines": [
  {"text": "token: ghp_...", "x": 400, "y": 100, "w": 400, "h": 40}
]}
```

One entry per line of text, with its place in the units of `screen`. The engine blacks out each line that holds what looks like a secret. The text itself is not sent to the model. A host that lists `read_text` and then fails to answer has left the capture unchecked, and the engine does not send it. The engine waits up to 150 seconds for the reply, because the first read by a newly installed program can take most of a minute while macOS prepares its text recognition; a host does well to make that first read before the first task, on any small image.

A host must keep its most recent capture until the next one, because `read_text` refers to it: after an action the engine may ask for several captures in a row and read only the last.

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

### `focus` (optional)

Sent before text is typed and before Return or Space is pressed, to a host whose `hello` lists `focus`. Asks whether the keyboard's focus is in a password field, and what the keyboard would press.

```json
{"type": "focus", "id": 8}
```

Reply:

```json
{"type": "reply", "id": 8, "ok": true, "secure": true, "role": "AXTextField"}
```

A host may add what the keyboard would press, each with `role` and `label` as in `inspect`:

```json
{"type": "reply", "id": 8, "ok": true, "secure": false, "role": "AXTextField", "focused": {"role": "AXTextField", "label": "Name"}, "default_button": {"role": "AXButton", "label": "Delete"}}
```

`focused` is the element that has the focus, `default_button` the default button of its window, which Return presses wherever the focus is. The request is also sent before a press of Return or Space by itself. If either is a button or link whose label says that it sends, pays, deletes or publishes, the user is asked first, as for a click on it. A host that sends neither field is taken to know nothing, and the key is pressed.

`secure` is `true` for a field that hides what is typed into it. `role` is for the record only. Reply `{"ok": false}` when the focused element cannot be read; the text is then typed, as it was before this check existed. With `secure` the engine sends no `perform` for the text and tells the model to ask the user to fill the field in.

### `tree` (optional)

Sent before a task's first screenshot and after each turn, to a host whose `hello` lists `tree`, while `[agent] outline` is on. Asks for the window in front as a tree of its elements, from which the engine can work without sending a screenshot ([outline.md](outline.md)).

```json
{"type": "tree", "id": 10}
```

Reply:

```json
{"type": "reply", "id": 10, "ok": true, "app": "Mail", "bundle": "com.apple.mail", "window": "New Message", "cut": false, "elements": [
  {"depth": 0, "role": "AXButton", "label": "Send", "value": "", "x": 80, "y": 96, "w": 64, "h": 28, "enabled": true, "focused": false, "secure": false},
  {"depth": 0, "role": "AXTextField", "label": "Subject", "value": "Hello", "x": 180, "y": 198, "w": 1010, "h": 30, "focused": true}
]}
```

`bundle` is the app's bundle identifier, as in `windows`, and may be left out. The elements are in order, each followed by what it contains, with `depth` saying how deep. `role` is the system's own word. The place is in screen units from the top left, and may be left out where it is not known; such an element is shown to the model and cannot be acted on. `cut` says that the window holds more than was read. Give only what is in view, and bound the reading in elements and in time: a web page can have thousands.

Never send the `value` of a field that hides what is typed, and mark it `"secure": true`. The engine drops the value of such a field whatever was sent, and blanks what looks like a secret in every other label and value before a model sees it.

Reply `{"ok": false}` when there is nothing to read. The engine then works from screenshots.

### `page` (optional)

Sent with each screenshot and before each action on the screen, to a host whose `hello` lists `page`, while the user's list of sites could ask about or refuse a site. Asks for the address of the web page in the front window.

```json
{"type": "page", "id": 9}
```

Reply:

```json
{"type": "reply", "id": 9, "ok": true, "address": "https://www.example.com/cart"}
```

Leave `address` out when no browser is in front or the browser does not say where it is. Give `http` and `https` addresses only, and only for browsers: other apps show web content too, and their addresses are not sites the user went to.

The engine compares the address with `[sites]` in the config file. On a page of a blocked site it blanks the front window in the screenshot, tells the model so, and performs nothing there except what leaves the page. On a page of a site that is on neither list it puts the next action to the user in a `confirm` that names the site. The address is not sent to the model. Without an answer the page is not checked: a host that cannot tell leaves the user's list of sites to cover only what the agent fetches and types.

The engine also uses the `windows` list for the user's list of apps: the app an action goes to is the one whose window is under the pointer, or in front for the keyboard.

### `app` (optional)

Sent before an `open_app` is put to the gate, to a host whose `hello` lists `app`. Asks which app a name stands for, so that the user's lists, which can name an app by its bundle identifier, apply to an app the model opens by name.

```json
{"type": "app", "id": 11, "name": "Messages"}
```

Reply:

```json
{"type": "reply", "id": 11, "ok": true, "bundle": "com.apple.MobileSMS"}
```

Leave `bundle` out when no app is found under that name. The lists are then applied to the name alone. Answer from the same lookup that `perform` uses for `open_app`, so that the app the lists were applied to is the app that opens. `name` is text a model wrote: it may be a path, and it may name nothing.

### `confirm`

Ask the user whether an action may run.

```json
{"type": "confirm", "id": 3, "action": "press cmd+return", "reason": "this shortcut sends or submits in many apps", "note": "Send it"}
```

Reply `{"type": "reply", "id": 3, "approved": true}`. Anything other than `"approved": true`, including no reply before the timeout, declines the action. `note` is the model's own description of the step and may be `null`.

A request about an action on a web site or in an app that the user's lists do not cover carries what it is about, and `action` says the same in words:

```json
{"type": "confirm", "id": 4, "action": "click at (320, 200), in Safari, which is not on your list of apps, at shop.example, which is not on your list of sites", "reason": "your list of apps does not cover this use of the app", "site": "shop.example", "app": {"name": "Safari", "right": "read", "bundle": "com.apple.Safari"}}
```

`site` and `app` are each there only when they apply, and `bundle` only where the engine knows the app's identifier. A yes holds for the rest of the task; the engine remembers it. A host can offer the user to put the site or the app on the list for good, by running the engine's own commands, `clawdive sites allow -- SITE` and `clawdive apps allow --right RIGHT -- APP`, where `APP` is the identifier if there is one and the name otherwise. With the identifier, run `clawdive apps remove -- NAME` first: a line that has the app by name would go on deciding with its own right. Pass the name after `--`: an app's name can be text the model chose, and must not be read as an option.

A `confirm` is not always about an action on the desktop. Where the user has set up a guard model (`[models.guard]`), the engine asks in the same way before it sends a model something the guard did not clear:

```json
{"type": "confirm", "id": 5, "action": "send what Messages shows on the screen, which the privacy check calls private (a personal chat), to anthropic:claude-opus-5-5", "reason": "the privacy check on this Mac did not clear what would be sent", "note": null}
```

It may arrive right after a `capture` or a `read_text`, before any `perform`. A yes sends it; anything else keeps it on the Mac, and the engine then asks for later captures without that app (`without_apps`).

When the user has set up approval on their phone as well, the engine asks there at the same time and takes the first answer. If the phone answers first, the engine sends a `cancel` event for this request.

A prompt that nobody answers within `[approval] timeout_secs` (two minutes unless changed) is declined: the engine sends `cancel` for the request and records it as timed out.

The engine records every prompt and its outcome in the approval log (see the README). The host does not need to. If the log cannot be written, the engine declines the action without sending `confirm`.

### `begin` (optional, `agent_tasks`)

With `[mcp] in_app = true` the engine serves other agents itself (see [mcp.md](mcp.md)), and runs their tasks through the host: the same `capture`, `perform` and `confirm` requests, the same `step` events, and a `finished` at the end. Before such a task starts, the host is asked whether it may:

```json
{"type": "begin", "id": 9, "task": "Add milk to the shopping list", "origin": "agent"}
```

Reply `{"type": "reply", "id": 9, "ok": true}` and treat the task as running from then on: show it, and let the user stop it with `stop`. Reply `{"ok": false, "error": "A task is being recorded."}` to turn it away; the agent is told the reason and nothing runs. A host that does not list `agent_tasks` in its `hello` is never asked, and tasks from other agents are refused on its behalf.

While a task the host started with `run` is running, a task from another agent is refused by the engine without the host being asked. While an agent's task runs, a `run` from the host gets the usual notice that a task is already running.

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
| `finished` | `outcome`, `steps`, `text`, `check`, `record`, `usage`, `timings_ms` | The task ended. |
| `agents` | `serving`, `address` or `error` | Sent once after `ready` where `[mcp] in_app` is on: whether the engine serves other agents, at which address, or why not. A host should show the user that a port is open. |

Where the user has listed command-line tools, a task starts with them. Commands run in the engine, not in the host: the host sees their `step` and `result` events and any `confirm` request, and is asked to `capture` only if the task moves on to the screen.

`finished.outcome` is `done`, `step_limit`, `stopped` or `failed`. `text` is the model's summary, or the reason. `check` is `null` unless the result was checked; then it holds `verdict` (`confirmed`, `not_confirmed` or `unclear`), `note` and `by`. `record` is the task's id in the record the engine keeps of what each task did (see [task-record.md](task-record.md)), or `null` if none is kept; `clawdive record show ID` shows it. A `text` that begins with "Not confirmed." is a result the check did not confirm, and one that begins with "Not achieved:" is the agent's own word that it did not get there; neither should be shown as done. `usage` holds `calls`, token counts, `dollars` and a ready-made `summary`; `timings_ms` holds `total`, `model`, `slowest_call`, `capture`, `action`, `pauses`, `user`, `check` (the privacy check) and `decision` (the first reply of the command-line stage, part of `model`; zero when that stage did not run), and the same as one line in `summary`.

A host should ignore event types and fields it does not know, so that the engine can add more.
