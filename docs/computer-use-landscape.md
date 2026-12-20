# How Claude, ChatGPT and OpenClaw do computer use, and where they fall short

Gathered on 20 December 2026 to decide what ClawDive should build. Read it with two cautions.

- **Not everything here was read at the source.** Anthropic's documentation and the OpenClaw and Peekaboo repositories were opened and read. No OpenAI page and no news site could be opened from where this was written, so everything about OpenAI, and Skydive in particular, comes from search-result summaries of those pages. Such claims are marked *(summary)*. Treat them as leads to check, not as facts.
- **"Not confirmed"** means it was looked for and no source was found.

Sources are marked [P] for a vendor's own documentation, release notes, repository or issue tracker, and [S] for news, reviews and blogs.

## Anthropic: Claude

Three different things carry the name: a tool in the API, a feature of the Claude desktop app (Cowork) and Claude Code, and the Claude in Chrome extension.

### The API tool

Source: [computer use tool documentation](https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool.md) [P], read in full.

| Version | Status | Models on the Claude API |
|---|---|---|
| `computer_toolset_20260801` | Generally available since 19 August 2026 ([changelog](https://claude.com/changelog/computer-use-generally-available) [P]) | Fable and Mythos 5 to 5.2, Opus 4.8 to 5.5, Sonnet 5 and 5.5, Haiku 5.5 |
| `computer_20251124` | beta | Fable and Mythos 5 and 5.1, Opus 4.5 to 5, Sonnet 4.6 and 5 |
| `computer_20250124` | beta | Older models, several retired |

- **Actions.** Seventeen tools called by name: screenshot, zoom, the click variants, drag, move, mouse down and up, cursor position, scroll, type, key (with a repeat count), hold key, wait.
- **Zoom.** A region of the screen is captured at full resolution and returned at screenshot size. On by default in the current version.
- **Several actions per turn.** The harness runs them in order and stops at the first failure. Anthropic gives no figure for the saving; a "20 to 40% fewer round trips" headline exists ([daily.dev](https://daily.dev/posts/anthropic-ships-claude-computer-use-with-20-40-fewer-round-trips-per-task-anmvreire) [S]) but was not found in Anthropic's pages.
- **Screenshots.** Coordinates are in screenshot pixels and the harness does the scaling. Limits are 2,576 pixels on the long edge for the current version. Anthropic's pages disagree on what happens to a larger image: the documentation says it is rejected, the [best-practices post](https://claude.com/blog/best-practices-for-computer-and-browser-use-with-claude) [P] says it is silently scaled down and names that as the main cause of missed clicks.
- **Cost.** About 4,500 input tokens for the tool definition on every request, and roughly 1,000 to 1,800 per screenshot.
- **Limits the documentation names itself.** It may be too slow next to a person. Coordinates are sometimes wrong or invented. Scrolling may not take effect. It sometimes assumes an action worked without checking. Dropdowns and scrollbars are hard with the mouse, and the keyboard is advised.
- **Safety.** A dedicated virtual machine, no sensitive logins and a list of allowed domains are recommended. Classifiers scan screenshots for injected instructions.

Nothing in the API documentation concerns macOS beyond Retina scaling. Its reference setup is a Linux desktop in a container.

### The desktop app, Cowork and Claude Code

Sources: [Cowork help article](https://support.claude.com/en/articles/14128542-let-claude-use-your-computer-in-cowork.md) [P], [Claude Code computer use](https://code.claude.com/docs/en/computer-use.md) [P], [Claude Code Desktop](https://code.claude.com/docs/en/desktop.md) [P], the last read in part.

- **Seeing.** Screenshots of approved apps, scaled down. No reading of the accessibility tree is documented.
- **Acting.** Clicks, typing, scrolling, drags and shortcuts through the Accessibility permission. On macOS 15 and later it can work in background windows without taking the pointer or the keyboard. One session at a time holds a lock.
- **Order of tools.** This is the documented answer to when it clicks and when it does something else. In Cowork: connectors, then the browser, then the screen. In Claude Code: an MCP server, then the shell for anything that is a shell command, then Claude in Chrome, then computer use, which the documentation calls "the broadest and slowest".
- **Approval.** Each app is approved for a session, expiring after two hours idle. Categories of app get fixed tiers: browsers and trading platforms may only be looked at, terminals and editors only clicked, most other apps used in full. There is a list of apps to deny. Claude is told not to trade, not to enter passwords or card numbers, and not to send without checking.
- **Stated limits.** The help article says the protections are early and imperfect and that there is no sandbox between Claude and the user's apps. The desktop has to be awake and unlocked. An action in one app can spill into another that was not approved.
- **Reported by others.** About half an hour of control nearly used up a five-hour allowance ([PCWorld](https://www.pcworld.com/article/3097542/claude-controlled-my-mac-for-half-an-hour-it-was-a-wild-worrisome-ride.html) [S], *summary*). Completion rates of 50 to 75% in reviews from spring 2026 ([aitoolbriefing](https://aitoolbriefing.com/reviews/claude-computer-use-review-2026/), [findskill.ai](https://findskill.ai/blog/claude-computer-use-honest-review/) [S], *summaries*). Permissions had to be granted again after updates, because they were tied to a path with the version in it ([issue 84948](https://github.com/anthropics/claude-code/issues/84948) [P], *summary*).

### AppleScript

The observation that Claude often scripts the Mac through `osascript` instead of clicking is not explained by any feature Anthropic documents. No page that could be opened mentions AppleScript, JXA, `open`, `defaults` or Shortcuts as part of computer use.

The likely explanation is the order of tools above: Claude Code reaches for the shell before the screen, and `osascript` is a shell command. That is an inference, not a documented rule.

What is documented is the trouble with permissions. Scripting another app needs the Automation grant, which macOS gives to the app responsible for the process, not to `osascript`. Claude Desktop's terminal could not get it, failing with error -1743 and no prompt, because the app bundle lacked the usage description for Apple Events; fixed in August 2026 ([issue 78582](https://github.com/anthropics/claude-code/issues/78582) [P], read).

In Claude Code a script is approved as an ordinary shell command. The per-app tiers of computer use do not apply to it.

### Claude in Chrome

Permissions per site, confirmation before publishing, buying or sharing personal data. Anthropic's own figures for injected instructions succeeding: 23.6% without defences and 11.2% with them in the 2025 preview, about 1% reported later with Opus 4.5 ([prompt injection defenses](https://www.anthropic.com/research/prompt-injection-defenses) [P], *summary*). No figure for 2026 was found.

## OpenAI: ChatGPT

Everything in this section is from summaries.

### History and the API tool

- Operator, January 2025, became ChatGPT's agent mode in July 2025.
- The Codex app got computer use on macOS in April 2026, with its own cursor so that it can work in the background ([Codex documentation](https://developers.openai.com/codex/app/computer-use) [P], *summary*).
- The `computer` tool in the Responses API returns a list of actions per call in its current form; the harness answers with one screenshot. The one page that was read is the [Agents SDK tools page](https://raw.githubusercontent.com/openai/openai-agents-python/main/docs/tools.md) [P]: a call can carry pending safety checks, and if the developer sets no callback for them the SDK goes on without asking anyone.

### Skydive

Launched 14 December 2026. Main pages, none of them opened: [OpenAI's announcement](https://community.openai.com/t/meet-skydive-use-your-computer-at-the-speed-of-thought/1431315) [P], [9to5Mac](https://9to5mac.com/2026/12/14/openai-launches-skydive-a-new-way-to-control-your-mac-by-voice-with-chatgpt/), [The Decoder](https://the-decoder.com/openai-launches-skydive-to-let-chatgpt-control-computers-via-live-video/), [Computerworld](https://www.computerworld.com/article/4261810/chatgpts-new-skydive-computer-control-agent-raises-cost-and-privacy-concerns.html) [S].

- **Seeing.** A continuous video stream of the whole desktop, not single screenshots, plus the microphone for voice. The frame rate is not confirmed.
- **Acting.** Its own cursor on the screen, which also points at things and draws. It needs Screen Recording and Accessibility, and macOS 26 or later. Whether it reads the accessibility tree is not confirmed. No scripting route is reported.
- **Control.** Moving the mouse takes control back. OpenAI reportedly warns that some actions may still happen after that ([adigitalboom](https://adigitalboom.com/tech/chatgpt-skydive/) [S]). It pauses a few seconds before sending a message or deleting files for good. No approval per app and no way to keep an app out of view are reported.
- **Privacy.** OpenAI says it does not keep the video or audio and does not train on it. When a safety check flags something it may keep a transcript, a text summary of the screen and a record of actions for 30 days ([pryv.ai](https://www.pryv.ai/guides/chatgpt-skydive-privacy) [S]).
- **Speed, by OpenAI's own figures.** Reaction from a change on the screen to a click 17 to 26 times faster than its earlier computer use. Whole tasks on OSWorld 2.1 in about 2 minutes against 11, with similar accuracy. None independently checked.
- **Cost and reach.** Pro users outside the EEA, the UK and Switzerland, and Business Premium. It draws on the same allowance as ChatGPT and Codex: reported as 5 to 25 hours a week if all of it went to Skydive ([TechTimes](https://www.techtimes.com/articles/332594/20261215/chatgpt-voice-agent-mac-launches-skydive-fastest-mode-costs-10-times-default-rate.htm) [S]).
- **Criticism.**
  - No more accurate than before, and when it is wrong it is wrong faster and harder to stop in time ([theaibridges](https://theaibridges.substack.com/p/chatgpt-skydive-tested-on-mac) [S]).
  - It pauses before sending and deleting, but not before submitting a form or approving a purchase (an analyst quoted by Computerworld).
  - Anything visible can instruct it, and the whole desktop is visible.
  - No documented switch or action log for administrators.
- **Not public.** The model it runs on, the frame rate, the list of actions that trigger a pause, what it refuses, and any independent measurement.

## OpenClaw

Sources are its repository, read: [peekaboo.md](https://raw.githubusercontent.com/openclaw/openclaw/main/docs/platforms/mac/peekaboo.md), [computer-use.md](https://raw.githubusercontent.com/openclaw/openclaw/main/docs/nodes/computer-use.md), [permissions.md](https://raw.githubusercontent.com/openclaw/openclaw/main/docs/platforms/mac/permissions.md), [sandboxing.md](https://raw.githubusercontent.com/openclaw/openclaw/main/docs/gateway/sandboxing.md), [the Peekaboo README](https://raw.githubusercontent.com/openclaw/Peekaboo/main/README.md). All [P].

- **Four separate routes** to the desktop, kept apart on purpose: the Peekaboo bridge (the Mac app holds the permissions and the `peekaboo` command borrows them), a `computer` tool for any vision model, OpenAI's computer-use plugin in Codex mode, and the `cua-driver` MCP server.
- **Seeing.** Peekaboo returns a screenshot and, for an app, a map of its interface with an ID per element, from the accessibility tree. In the `computer` tool every screenshot has a frame ID; an action must name the frame it was decided on, and a changed display blocks it.
- **Acting.** Click, type, press, scroll, drag, set a value, and control of apps, windows, menus, the Dock and dialogs.
- **Approval.** Once the capability is approved it stays available "with no per-action confirmation" and no expiry. Peekaboo cannot see OpenClaw's own approval panels.
- **In a container.** The `computer` tool needs a provider on the gateway's own desktop, or a paired Mac that offers the screen and input commands. A gateway in a Linux container has no Mac screen, no macOS permissions and no way to the bridge's socket, so native computer use cannot run there. The documented way round is to run the OpenClaw app on the Mac as a paired node; whether that works with a gateway in Docker is not covered.
- **Failure reports** from its issue tracker (*summaries*): the Screen Recording check failing when started from Node on macOS 26; permissions lost when the app runs from a quarantined location; the `computer` tool silently missing with a text-only model while still listed.
- **Wider security reports** from early 2026 (*summaries*): a cross-site WebSocket hijacking flaw rated 8.8, malicious skills in its marketplace, and tens of thousands of gateways reachable from the internet ([Kaspersky](https://www.kaspersky.com/blog/openclaw-vulnerabilities-exposed/55263/), [The Register](https://www.theregister.com/2026/02/05/openclaw_skills_marketplace_leaky_security/) [S]).

## What this means for ClawDive

This part is judgement. Each point names what it rests on.

| What the others show | Where ClawDive stands | To do |
|---|---|---|
| A ladder of tools, the screen last. Anthropic documents the order and calls the screen the slowest. | Command-line tools come first. | Add the rungs in between: scripting an app, then its accessibility tree, then pixels. |
| Claude reaches AppleScript only through the shell, outside its per-app rules. | No scripting at all until now. | A script tool of its own, behind the approval gate. Built as `applescript`; see the README. |
| Scripting fails without the Apple Events usage description in the app bundle (Claude's error -1743). | The app's bundle did not have it. | Added to the build script with the tool. Untried on a real Mac. |
| Grants lost on every update when tied to a changing path or signature (Claude, OpenClaw). | Solved for local builds with a stable certificate. | A real Developer ID for releases. |
| Peekaboo and cua-driver read the accessibility tree and act on element IDs; reviewers fault pixel-only clicking. | The tree is read for one point, under a click. | The accessibility tree as a way to read the screen (roadmap). |
| OpenClaw refuses an action that names a stale frame. | Later actions in one turn are held back after a change. | Refuse the first one too if the screen moved while the model decided (roadmap). |
| Skydive: actions may continue after the user takes the mouse; "wrong faster". | The agent pauses when the user moves the mouse or types. | Check that a pause in mid-drag lets go of the button. |
| Skydive pauses for send and delete, not for submit or pay. OpenClaw asks nothing per action. | Send, submit, pay, delete and settings are asked about, by the model's flag and by the label under the click. | Keep. This is where ClawDive is ahead. |
| Skydive streams the whole desktop with nothing left out. | Private apps are left out of the capture and secrets blacked out, on the Mac. | Keep. A list of allowed apps per task (roadmap idea 2) would go further, as Claude's per-app approval does. |
| OpenClaw's gateway in a container cannot reach the Mac's screen. | ClawDive is the small native part with the permissions; the agent in the container sends it whole tasks over MCP. | Keep. This is the reason the two fit together. |
| Reviewers report allowances burnt in half an hour. | Cost per task is shown, with a limit per task. | A limit per day. |

## Looked for and not found

- Any Anthropic documentation of AppleScript, JXA, `defaults` or Shortcuts in computer use.
- Current figures for injected instructions succeeding against Claude on the desktop.
- OpenAI's own Skydive pages, its model, frame rate and refusal list, and any independent benchmark.
- OpenClaw documentation for computer use with a gateway in Docker, and any measured speed or success rate.
