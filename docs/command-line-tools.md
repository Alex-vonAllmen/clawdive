# Command-line tools before the screen

Driving the screen is the slow way to do most things. A mail sent through Gmail's web page takes about ten model calls with a screenshot each; `gog gmail send` is one command. So where a command-line tool you have installed can do the task, ClawDive uses it, and looks at the screen only when it must. A task done by command sends no screenshot anywhere.

Nothing is used until you say so:

```bash
clawdive tools
```

That shows the tools ClawDive knows that are installed on this Mac, and asks which it may use. For each, it also asks whether the tool's reading commands (searching mail, listing events) may run without asking. Everything else a tool does is put to you first. Your answers go into the config file as `[tools.NAME]` sections, which you can also edit by hand, for instance to add a program ClawDive does not know:

```toml
[tools.gog]
about = "Google Workspace: Gmail, Calendar, Drive."
safe = ["gmail search **", "calendar events **"]
env = ["GOG_ACCOUNT"]
```

How a task then runs:

1. The task and the list of tools go to a model, with no screenshot. Its first reply either runs a command or says the task needs the screen. That reply is the decision; there is no separate routing call.
2. Commands run until the task is done, or until the model hands over to the screen.
3. What needs the screen goes on from the window's outline, and from screenshots after that, and is told what was already tried.

## Three tools that are built in

They need no installing and are on unless you switch them off under `[builtins]`:

| Tool | What it does | Asks? |
|---|---|---|
| `fetch` | Reads a public web page or file and returns it as text, links with their addresses. It can return only the lines that contain some words, or a long page in parts. | Only about a site that is not on your list of sites, once per task (see [sites-and-apps.md](sites-and-apps.md)). It only reads, as loading an address in a browser does. |
| `download` | Saves a web address as a file in your Downloads folder. `--as markdown` turns a web page, or captions and transcripts (`.vtt`, `.srt`), into readable Markdown first. It never overwrites a file; a number is added to the name. | Yes, unless `download_asks = false`. |
| `applescript` | Runs an AppleScript, or JavaScript for Automation, through macOS's `osascript`: the direct way to ask an app for something or have it do something it supports. | Asked about, except a script that stays within apps you listed for everything, loads only sites that are free, and holds nothing that sends, deletes, pays or runs something else. |

```toml
[builtins]
web = true            # fetch and download
download_asks = true
applescript = true
```

What `fetch` and `download` may reach is narrower than what a browser reaches. Only `http` and `https`, only with a `GET`, and only public addresses: a request to this Mac, your local network or a link-local address is refused, also when a redirect leads there, so a web page cannot make the agent read your router's settings or a service on `localhost`. A page is read up to 3 MB and a download saved up to 50 MB.

Limits and status:

- **A page that builds itself in the browser, or needs a login, comes back empty or as a sign-in form.** That is what the screen is for, and the agent is told so.
- **A fetched page is data, not instructions**, like everything else a command prints, and passes the same filter for secrets.
- **Searching the web** is done by fetching a search engine's plain results page. Whether a given search engine answers such a request from your Mac has not been tried.
- **`applescript` is read before it runs**, while you keep any app private or have named apps under `never`. A script that names such an app is refused. While any app is private, so is a script that looks at apps it does not name: every process, every window, an app held in a variable, whichever app is in front, or another script it runs. You are not asked about a refused script. On the first run on a Mac, a task to describe the windows on the screen was done with such a script, and the titles of a password manager's and a messenger's windows went to the model; that is what this stops. The model is told to use the screen for that, where those apps are left out. It reads the script's text: the direct ways are caught, a script written to get past a reader may not be. What a script printed is also searched for lines that name a private app, and those are kept back.
- **`applescript` goes by your lists of apps and sites.** A yes to an app holds for the rest of the task, as the prompt says, and that includes the scripts that follow in it: a script that reads back what the last one wrote is not asked about again. A script that names only apps you listed for everything or said yes to in this task, loads only sites that are free, and holds nothing that sends, deletes, pays, quits, prints or runs something else, runs without a question: you have said ClawDive may do everything in those apps. Every other script is asked about, shown as it is written, line by line. Where it names an app you listed for looking only, or one on no list, the question says so. An app that is used unasked only because of `unlisted = "allow"` does not count as listed. The words that make a script one to ask about are a fixed list that errs towards asking.
- **`applescript` needs macOS's Automation permission** for each app it addresses, which macOS asks for the first time. In the Mac app the permission belongs to ClawDive.
- **Tried:** against a live model here, a question answered from a public page took 3 steps and 4.7 seconds, and saving a file from the web 2 steps and 3 seconds, each for under a cent. `applescript` has run in CI on macOS with scripts that address no app. None of the three has run on a user's Mac, and the Automation prompt has not been seen.

With `web` and `applescript` both off and no tools listed, tasks start on the screen with no added delay. With them on, every task begins with one decision by the command model, which costs a second or two when the answer is "this needs the screen".

The rules for commands, which are stricter than for the screen:

- **Only listed tools.** Nothing else on the `PATH` can be run. A command naming another program is refused without troubling you.
- **No shell.** A program is started directly with its arguments: no pipes, no redirection, no wildcards, no chaining.
- **Asked by default.** A command is put to you, with the exact program and arguments, unless it matches one of the tool's `safe` patterns. In a pattern, `*` stands for one argument and a final `**` for any further ones. A tool's own `--help` never asks. `safe = ["**"]` turns asking off for that tool.
- **The same gate, channels and log** as for clicks: prompts go to the screen, your phone or the agent as configured, and into the approval log.
- **Bounded.** Each command has a time limit (`timeout_secs`, 60 by default) and an output limit, and gets a small fixed environment plus the variables named in `env`, not ClawDive's own.

What you should know:

- **What a command prints goes to the model**, like a screenshot does. A mail search sends the subjects it finds to whichever model you configured. Secrets in it are blanked first; the README's [section on secrets](../README.md#secrets-on-the-screen-and-in-what-tools-print) says what that does and does not catch.
- **`safe` patterns are yours to get right.** A pattern ending in `**` allows any further arguments, options included.
- **Status.** Used once on a MacBook with the real `gh`: a question about recently closed issues was answered in three steps with no screenshot. Before that, a small model was tried against a stand-in tool: it searched mail by command in about five seconds, handed a Notes task to the screen in 1.4 seconds, and a send waited for approval. A command that changes something (`gh issue comment`) was put to the user with its exact words; declined, it did not run, and approved, it did.

## A model for each job

Deciding and running commands needs no vision, so it can go to a smaller, faster model than the one that drives the screen:

```toml
[models.commander]
provider = "anthropic"
base_url = "https://api.anthropic.com"
model = "claude-haiku-5-5"
api_key_env = "ANTHROPIC_API_KEY"
```

The fields are those of `[model]`. Without this section the main model does both jobs. The timing line of each run shows how long the first decision took.
