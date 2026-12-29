# Use from OpenClaw and other agents

`clawdive mcp` runs ClawDive as a [Model Context Protocol](https://modelcontextprotocol.io) server, so that another agent can hand it tasks: OpenClaw, Claude Code, or any MCP client. The other agent says what to do; ClawDive does it on the Mac with its own model, its own approval gate and its own log.

There are two ways to connect, and which one fits depends on where the other agent runs. Both are always available; nothing has to be switched.

## The agent runs on the Mac itself

The agent launches ClawDive when it needs it and talks to it directly. Nothing has to be running beforehand, and there is no port and no token.

For OpenClaw:

```bash
openclaw mcp add clawdive --command "$(which clawdive)" --arg mcp --timeout 60
```

Most other clients take an entry like this in their MCP configuration:

```json
{"mcpServers": {"clawdive": {"command": "/full/path/to/clawdive", "args": ["mcp"]}}}
```

For Claude Code:

```bash
claude mcp add --transport stdio --scope user clawdive -- "$(which clawdive)" mcp
```

For the Claude desktop app, that entry goes into its config file: in the menu bar, Claude, Settings…, Developer, Edit Config, which opens `~/Library/Application Support/Claude/claude_desktop_config.json`. The path has to be the full one. Quit Claude with Cmd+Q and open it again; ClawDive is then listed among its connectors. Claude starts the engine, so it is Claude that macOS asks about Screen Recording and Accessibility the first time a task looks at the screen, and about controlling an app the first time a script does. An app started from the Dock does not see your shell's `PATH`: if ClawDive signs in to its model with `ant`, add `"env": {"PATH": "..."}` to the entry with the output of `echo $PATH`. Claude's log of the server is in `~/Library/Logs/Claude`.

## The agent runs in a container or sandbox

An agent that cannot start programs on the Mac, such as OpenClaw in Docker, connects over HTTP instead. You start the server on the Mac and leave it running.

1. Make the token the server will require. It is printed once and kept in `~/.config/clawdive/mcp-token`:

```bash
clawdive mcp --new-token
```

2. Start the server, in a terminal that has the Screen Recording and Accessibility permissions:

```bash
clawdive mcp --http
```

It listens on `127.0.0.1:7777`, which is this Mac only. A container on Docker Desktop reaches that as `host.docker.internal`.

3. In OpenClaw, add it with the address and the token:

```bash
openclaw mcp add clawdive --url http://host.docker.internal:7777/mcp --transport streamable-http --header "Authorization=Bearer YOUR-TOKEN" --timeout 60 --no-probe
```

`--no-probe` is needed while OpenClaw's gateway is running: probing wants the gateway stopped, and the command is refused otherwise.

That command writes the token into OpenClaw's config file. If that file is shared or kept in git, keep the token out of it: give the token to the gateway as an environment variable (a Docker secret exported at start, say) and reference it, with single quotes so that your shell leaves it alone:

```bash
openclaw mcp add clawdive --url http://host.docker.internal:7777/mcp --transport streamable-http --header 'Authorization=Bearer ${CLAWDIVE_MCP_TOKEN}' --timeout 60 --no-probe
```

What the HTTP server does to stay closed:

- **Every request needs the token**, as `Authorization: Bearer …`. Without it the answer is 401 and nothing is read. Whoever has the token can start tasks on the Mac, so treat it as a password; `--new-token` replaces it.
- **It listens on this Mac only.** An address other machines can reach is refused unless `allow_lan = true` is set under `[mcp]`, because the traffic, token included, is not encrypted.
- **Requests from web pages are turned away**, so a page in your browser cannot reach it.
- **A task whose caller goes quiet is stopped.** Over HTTP the server cannot see a caller disappear, so after 300 seconds without any call it stops the running task. `abandon_after_secs` under `[mcp]` changes that; 0 turns it off.

The address, `allow_lan` and `abandon_after_secs` are under `[mcp]` in the config file; `--listen` overrides the address for one run.

## Either way

The server reads the same config file as the command line. It needs the model's API key or sign-in the same way the command line does, in the environment of whatever starts it.

Three tools:

| Tool | What it does |
|---|---|
| `run_task` | Starts a task and waits up to `wait_secs` (45 by default) for it to end. |
| `task_status` | Waits for a task that is still running, or looks at it with `wait_secs` 0. |
| `stop_task` | Stops it. |

A task can take minutes, most of all while it waits for you to approve something, and MCP clients give up on a call after a fixed time, often 60 seconds. So no call lasts as long as the task: `run_task` answers with the state `running` and a task id, and the caller polls with `task_status`. If your client's limit is shorter than 45 seconds, start the server with `--wait-secs` set below it.

A result carries the state (`running`, `done`, `step_limit`, `stopped`, `needs_input`, `failed`), the steps taken, the latest action, whether an action is waiting for approval, how many approvals were asked, allowed and declined, and at the end the summary, the time and the cost. If ClawDive's model asks a question, the task ends with `needs_input` and the question goes back to the caller, who can start a new task with the answer in it. Where the owner's phone is set up, it is asked there first, with buttons for "Done, carry on" and "Stop": the result's `waiting_for_answer` holds the question meanwhile, and only an unanswered one comes to the caller ([remote-approval.md](remote-approval.md#when-the-model-asks-you-something)).

A task that ends as `done` has had that claim checked: one more model call, given only the task, the steps with their results and the last screen, says whether the evidence shows it. The result's `check` holds `verdict` (`confirmed`, `not_confirmed` or `unclear`), `note` and `by`. A task found not done was sent back to the agent once before that; a result that is still not confirmed has a summary beginning with "Not confirmed." `completion_check = "off"` under `[agent]` turns this off. See [completion-check.md](completion-check.md).

Everything a task does is written into a record on the Mac: every model call, action and result, chained so that a change to it shows. The result's `record` is the task's id in it; the Mac's owner reads it with `clawdive record show ID`. The record itself is not handed out. A task whose record cannot be written does not run and ends as `failed`, with the reason. See [task-record.md](task-record.md).

What the calling agent can and cannot do:

- **It chooses the task's text, a dry run, and how long to wait. Nothing else.** The model, the approval gate and where prompts go come from your config. The tools take no argument that reaches them.
- **You approve, not the caller.** Consequential actions are put to you as always, on the Mac's screen or your phone. The caller is told at once when one is waiting, with the action, the reason and where you were asked, so that it can tell you. Unless you turn that on (next section), it has no way to answer the prompt itself. On the screen that means a system dialog; with nobody at the Mac, set up [approval on your phone](../README.md#approval-on-your-phone). Where no prompt can be shown, the action is declined.
- **The server refuses to start with `confirm = "never"`.** With tasks coming from another program, that would leave nothing between it and your Mac.
- **Every task it starts is recorded** in the [approval log](../README.md#approval-log) before it runs, as a `task_started` line with the task, the time and the name the client gave for itself. That name is not verified. If the line cannot be written, the task does not start.
- **Stopping:** `stop_task` always works. A client that launched the server can also cancel the `run_task` call or close the connection, after which the server stops the task and exits; over HTTP, silence does that job (see above). A stop takes effect before the next action, and at once where the task is waiting for a model: that call is given up on, so a network that has gone away does not hold a stopped task. It wins over an approval that arrives after it. The pointer-in-the-corner gesture still works at the Mac.
- **Screenshots never leave through this interface.** The summary does, and it is written from what was on the screen, so the calling agent should treat it as information, not instructions.

## Approving through the agent (off by default)

Prompts are answered on the Mac's screen or on your phone. If you talk to the other agent in a chat, you may want to answer there instead. This setting allows it:

```toml
[mcp]
agent_may_approve = true
```

With it on, the server offers one more tool, `answer_approval`. When an action waits, the agent is told to show you the action and ask, and to pass your answer on only after you have given it. The prompt still goes to the screen or your phone as configured; whichever answer comes first counts, and the other prompt is withdrawn.

Turn it on with care:

- **ClawDive cannot tell whether the agent asked you.** It sees a tool call, not a person. An agent that decides by itself, or that was steered by text it read, can approve its own task. The gate is then as strong as that agent's rules for asking you, not as strong as ClawDive's.
- **If the other agent can require your confirmation for a tool call, require it for `answer_approval`.** That puts a prompt you cannot be talked out of back in the path. Whether and how depends on that agent; for OpenClaw see its approval settings for MCP tools.
- **Every answer the agent gives is on the record as the agent's**: `answered_on` is `agent` in the approval log, and if you use phone approval your phone is told that the agent answered, and how.
- An answer has to name the prompt it is for. One meant for an earlier prompt, or sent when nothing waits, does nothing.

What you should know before turning the MCP server on:

- **It is a way to start tasks on your Mac from wherever the other agent takes orders.** If that agent reads chat messages, mail or web pages, text in them can steer what it asks for. The approval gate is the protection, and in the default `risky` mode it covers sending, deleting, shell commands and the like; clicks and typing run without a prompt. `confirm = "always"` asks before every action.

## Starting the server at login

On a Mac that nobody sits at, the server should not depend on someone opening a terminal after a restart.

```bash
clawdive service install
```

sets up a macOS launch agent that runs `clawdive mcp --http` now and at every login, starts it again if it fails, and writes what it says to `~/Library/Logs/ClawDive/mcp-server.log`. `clawdive service status` shows whether it runs and the end of that log; `restart` and `uninstall` do what they say.

Three things differ from a server you start yourself:

- **Permissions.** macOS grants Screen Recording and Accessibility to the program that asks, and that is now `clawdive` itself, not your terminal. The server asks for both when it starts. Turn `clawdive` on in both lists under System Settings > Privacy & Security, then run `clawdive service restart`. The log's first line says what the server has.
- **Keys.** There is no shell to set variables. Store the key with `clawdive key set`, or sign in with `ant`. `service install` warns if a key is set in the terminal only.
- **Programs.** The `PATH` of the terminal you install from is written into the service, so that `ant` and your command-line tools are found as they are there. Install again after changing it.

The service file holds no secret: the token for callers is read from `~/.config/clawdive/mcp-token` and keys from the Keychain.

Limits: this has not run on a real Mac yet. It needs a session at the Mac's screen to install, not SSH, and the Mac has to log in by itself after a restart (automatic login) for the server to come up unattended. After an update of `clawdive`, macOS may take the new file for another program and want both permissions granted again; that stops with a build signed by a stable identity, which the downloads are not yet.

## The Mac app as the server

The app can serve other agents itself. Settings, Approval, "Let other agents hand ClawDive tasks while this app runs", or in the config file:

```toml
[mcp]
in_app = true
```

While the app runs, it then answers at `[mcp] listen` (`http://127.0.0.1:7777/mcp` unless changed), with the same token, tools and rules as `clawdive mcp --http`. The differences are in how a task runs:

- **It runs through the app.** The app captures the screen and moves the pointer, so the task uses the permissions the app already has. Nothing else needs Screen Recording or Accessibility.
- **You see it and can stop it.** The task is announced on the screen as coming from another agent, its steps are shown like those of your own tasks, Stop and Escape end it, and its result stays up afterwards. It is in Show Last Task and in the audit trail, with the origin `mcp`.
- **Prompts appear in the app's own dialog**, and on your phone if you use that.
- **One at a time, yours first.** While a task of yours runs, or while you are recording one, an agent's task is turned away and the agent is told why. While an agent's task runs, the app says that a task is already running.
- **The app has to be running.** For a Mac nobody sits at, `clawdive service install` is still the way.

The menu shows the address while the app is serving. If the address is taken, for instance by an installed `clawdive service`, the app says so and serves nobody: run one of the two. The app makes a token if there is none; Settings has a button that copies it.

Not served this way: `confirm = "never"`, as everywhere, and an app older than this feature.

**The frame around the screen.** A task through the app shows the orange frame for as long as it has the screen, like a task of your own. A server in a terminal shows it too when `clawdive` is the engine inside ClawDive.app, which it is if your `clawdive` command is a link into the app; it then starts the app's program beside it to draw the frame. An engine installed by itself with `cargo install` has nothing to draw with, and says so when the server starts. In a terminal the frame pulses from the first look at the screen until the task ends; it does not go dim while a prompt is open, as it does in the app.

## One task at a time

A task from the app, one from a terminal and one from an agent would fight over the same pointer. Each takes a lock on the screen for as long as it runs, and a second one is turned away with a message saying who holds it.

- **macOS permissions belong to whatever launches the server.** Screen Recording and Accessibility are granted per app. When an agent launches `clawdive mcp`, they have to be granted to that agent's app or the terminal it runs in. `clawdive mcp --http` started from your own terminal uses the terminal's. A task started without them fails with an explanation. For a server started at login, see above.
- **On a Mac without a screen, set up [approval on your phone](../README.md#approval-on-your-phone).** A dialog nobody sees is answered by nobody, and the action is declined when it times out.
- **Status.** Both ways of connecting are tested against the official MCP client SDK on both generations of the protocol (the `initialize` handshake up to 2025-11-25, and the stateless 2026-07-28 revision), and OpenClaw 2026.9.2 connects either way and lists the tools. The HTTP way has had one real run: an OpenClaw 2026.12.4 agent in a Docker Desktop container started a short task on the Mac mini that hosts it, and the task completed. Untried: a task long enough that the agent has to poll, an approval prompt in that setup, and the launched-by-the-agent way on a real Mac.

OpenClaw has desktop control of its own since v2026.8.1, with no confirmation per action. What ClawDive adds behind it is the gate, approvals on your phone, the log, and a model and cost of your choosing for the desktop work.
