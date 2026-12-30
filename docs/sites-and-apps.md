# Which sites and apps ClawDive may use

Two sets of lists in the config file say where the agent may work: one for web sites, one for apps. Each has the same three outcomes.

| A site or an app that is | What happens |
|---|---|
| on your list | It is used. You are not asked. |
| blocked | It is not used. You are not asked, and the model is told it is final. |
| on no list | You are asked the first time a task uses it. The answer holds until the task ends. |

This page says how to write the lists, what ClawDive checks, and what it cannot see.

## The lists

```toml
[sites]
unlisted = "ask"
allow = ["wikipedia.org", "github.com/rust-lang"]
block = ["facebook.com"]

[apps]
unlisted = "ask"
full = ["Safari", "Notes"]
read = ["Bear"]
never = ["Messages"]
```

`unlisted` is what happens with everything else:

- `"ask"` asks you, once per task. This is the default.
- `"allow"` uses it. The lists then only say what is blocked.
- `"block"` does not use it. The agent is kept to what you listed, with no questions.

With `confirm = "never"` under `[agent]` nobody is asked about anything, so `"ask"` then behaves like `"allow"`. The blocked lists still hold. For a run without questions that stays on your lists, use `"block"`.

You can edit the lists three ways: in the file, in the app's settings (Sites & Apps), or from the command line.

```bash
clawdive sites allow wikipedia.org github.com/rust-lang
```

```bash
clawdive sites block facebook.com
```

```bash
clawdive sites check https://en.wikipedia.org/wiki/Rust
```

```bash
clawdive apps allow Safari Notes
```

```bash
clawdive apps allow Bear --right read
```

```bash
clawdive apps never Messages
```

`clawdive sites list` and `clawdive apps list` show them, and `remove` takes an entry off every list.

## Sites

An entry is a host. It stands for its subdomains too, and may go on with the start of a path.

| Entry | Covers |
|---|---|
| `wikipedia.org` | `wikipedia.org`, `en.wikipedia.org`, every path |
| `github.com/rust-lang` | `github.com/rust-lang` and everything below it, nothing else on GitHub |
| `*` | every site |

Where both lists match an address, the more specific entry decides: the longer host, then the longer path. A tie blocks. So you can block `google.com` and allow `docs.google.com`, or allow a site and block one part of it.

The address is put into one form before it is compared, so that it cannot be disguised: a user name in front of an `@` is dropped, `%2e%2e` is read as `..`, `..` and `.` are resolved, and upper and lower case are the same.

### What is checked

1. **`fetch` and `download`.** The address is checked before the command runs. Each redirect on the way is checked again: one to a blocked site is not followed, and one to a site you would be asked about is not followed either, since nobody can be asked in the middle of a request. The model is told the address and can fetch it itself, which puts the question to you.
2. **An address the agent types.** Text that starts with `https://` or `http://` is an address wherever it is typed. Text like `example.com/page` counts only when a browser is in front, since elsewhere it may be a file name.
3. **The page a browser shows.** ClawDive asks the browser in front for the address of its page, with each screenshot and before each action. This is what covers a link the agent clicked, a redirect, a search result.
   - On a page of a blocked site the browser's window is blacked out in the screenshot before it is sent, so the model does not see the page. Nothing is done on it. The keys that leave it still work: back, close the tab, new tab, the address bar.
   - On a page of a site that is on neither list, the next action is put to you. A no makes the page a blocked one for the rest of the task.

### What it cannot see

- **A page reached by a link is seen once before you are asked.** The question comes with the first action on the page, and the screenshot the model needs to choose that action has the page in it. To keep unlisted pages from the model altogether, set `unlisted = "block"`: such a page is then blacked out like a blocked one.
- **The command line reads the address too**, since 24 December 2026: `clawdive run`, `clawdive mcp` and the service ask the browser in front the same way. Before that only the Mac app did, and from a terminal the lists covered what the agent fetched and typed. On a real Mac, Chrome gives the address as its window's document; `clawdive doctor --look` shows what a browser answers.
- **Only browsers are asked**, and only the window in front. The list of browsers is in `PageAddress.swift`. A page in a browser that is not on it, or one that does not tell macOS where it is, is not checked.
- **Content that arrives through another site.** The lists go by the address in front. A blocked page read through a search engine's cache, a web archive, a translation service or a link shortener counts as that other site. The model is told not to do this, and it is an instruction, not a barrier.
- **Tools you listed yourself.** A command-line tool under `[tools]` that reaches the web is yours to judge; its commands are asked about unless you marked them safe. `applescript` is always asked about.
- **What a page loads.** Images, scripts and frames from other sites are the browser's business.

## Apps

In the Mac app, Settings → Sites & Apps lists the apps with their icons. **Add an App…** opens a file panel on the Applications folder; each app chosen gets a row with what ClawDive may do in it (Everything, Look only, Never) and a button that takes it off the list again.

In the config file an app is one line of `full`, `read` or `never`, written in one of two ways:

| Line | Matches |
|---|---|
| `"com.apple.Safari"` | The app with that bundle identifier, whatever it is called. This is what Settings writes, and what a prompt's Always Allow writes when the app's identifier is known. |
| `"Safari"` | Any app with that name, as the Dock shows it. Case and a trailing `.app` do not matter. |

The identifier is the better of the two. A name changes with the system's language (Messages is "Nachrichten" on a German Mac) and when an app is renamed, and any app can call itself "Safari". An identifier is what the app's own `Info.plist` says, so it is not proof of who made the app either: macOS checks code signatures, ClawDive does not.

`clawdive apps allow`, `never` and `remove` take either form. To see an app's identifier: `osascript -e 'id of app "Safari"'`.

Two rights:

| Right | Without asking | Asked about |
|---|---|---|
| `full` | Everything. | Only what the approval gate asks about anyway: Send, Delete, Pay and so on. |
| `read` | Clicking, scrolling, moving the pointer, the keys that move about, and the shortcuts that find, copy, reload and switch tabs and windows. | Typing, pasting, cutting, saving, undoing, Return, Space, dragging, and anything chosen from a menu or a pop-up. |

An app under `never` is not used at all: not opened, not clicked into, not typed into while it is in front.

A yes to typing in a `read` app holds for the rest of the task. A no also holds: the same use is then refused without a further question, while looking around stays allowed.

**Which browser a task uses.** Unless the task names one, the task is told which, and every task on the same Mac is told the same:

1. the browser in front when the task starts, which the task is most likely about;
2. a browser you listed under `full`: the one this Mac opens links in if it is among them, or else the first of them;
3. the browser this Mac opens links in, as set in System Settings.

The model may still use another where it can see that the page the task is about is already open there. Before 30 December 2026 the model picked for itself, and three tasks in a row on one Mac used Chrome, Chrome and Safari.

In a browser you listed under `full`, a site that is on neither list of sites is used without a question: "everything" in a browser includes going to pages. A site under `block` is still refused there, and `fetch` and `download`, which use no browser, still ask about a new site.

An app on none of the lists is asked about once, as a whole. A yes covers everything in it for the rest of the task, and Always Allow puts it on the list for everything; a no keeps the agent out of it for the task. Looking and changing are told apart only for an app you listed under `read`.

### Which app an action goes to

- **The pointer:** the app whose window is under it. A menu or a pop-up of the app in front counts as that app, and as more than looking. Windows that are not an app's own are looked through: the Dock, the menu bar, overlays.
- **The keyboard:** the app in front.
- **`open_app`:** the app named. The model gives a name; the desktop is asked which app that is, so that a line with an identifier applies here too. If no app is found under the name, the lists are applied to the name alone, and whatever then opens is checked by its window before anything is done in it.

### What `read` does not promise

A click is counted as looking, because there is no moving about an app without clicks. A click can still change something: a checkbox, a toggle, a button with no telling label. Buttons labelled Send, Delete, Pay and the like are asked about by the label check; the rest is not caught. `read` keeps the agent from typing and from the keyboard's ways of changing things. It does not make an app read-only.

A search inside a `read` app needs typing, so it asks once per task.

### Private apps

`private_apps` under `[privacy]` is the stricter list: such an app is never used and is also blacked out in every screenshot. `never` keeps the agent out of an app that it may still see. Its lines are written like those above, by name or by identifier.

Settings → Privacy shows these apps as rows with a switch each, and **Add an App…** as above. An app that is switched off stays in the list and is treated like any other app; the app remembers such rows itself, and the config file holds only the ones that are on.

### Where the desktop cannot tell

If ClawDive cannot find out which app an action goes to, and you have named an app under `read` or `never` or set `unlisted = "block"`, the action is not performed. With no such restriction there is nothing to enforce, the action runs, and you are told once that apps are not asked about.

## The prompt

A prompt about a site or an app names it:

```
click at (320, 200), in Safari, which is not on your list of apps, at shop.example, which is not on your list of sites
```

In the Mac app it has a third button, Always Allow, which puts the site or the app on your list. For an app it grants the right the action needed, so an app first met by a click is listed for looking around. In the terminal the prompt prints the command that does the same. On your phone there are Allow and Deny only: a list on your Mac is not changed from a notification.

## How it is built

- The matching is in `clawdive-core`, the crate with no I/O: `sites.rs` and `apps.rs`.
- The approval gate has two more facts, "this uses a site the lists do not cover" and the same for an app. Either makes a routine action one that needs a yes. This rule is among the properties checked by Kani for every mode, risk and answer.
- What is blocked never reaches the gate. It is refused before, the same way an action in a private app is.
- The answers of one task are kept in `lists.rs` and forgotten when the task ends.

## What has been tested

All of it runs in the test suite against a scripted model and a recording desktop: the lists, the answers, redirects, typed addresses, a blocked page blacked out in the image, rights per app, menus, drags.

None of it has run on a real Mac yet. Two parts can only be tried there: reading the browser's address through the accessibility interface, which differs from browser to browser, and the Always Allow button.
