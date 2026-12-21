# Working from the window's outline, before any screenshot

A task that needs the screen does not have to begin with a picture of it. macOS describes every window to assistive software as a tree of elements: this is a button called Send, this is a field called Subject and it holds "Hello", this is a line of text. ClawDive writes that tree out as an outline and lets the model work from it.

```
The window in front: Mail, "New Message"
[e1] button "Send"
[e2] button "Attach"
text "To:"
[e3] field "To" = "sam@example.com"
[e4] field "Subject" (has the keyboard's focus)
[e5] text area "Message"
Options:
  [e6] checkbox "Request a read receipt" = "0"
```

The model acts on things by their names: `{"action": "click", "ref": "e4"}`. ClawDive knows where `e4` is on the screen and clicks there. Typing, keys, opening an app and filling in a credential work as they do from screenshots.

## Where it sits

A task goes through up to three stages, each a last resort for the one before:

1. **Commands.** Tools, with no look at the screen at all.
2. **The outline.** The window in front, in words. No picture is sent.
3. **Screenshots.** A picture of the screen, with private apps and secrets blanked.

The outline stage is used when the desktop can read a window's tree (the Mac app can; the terminal cannot) and the window in front describes something usable. It is on by default; `outline = false` under `[agent]` turns it off.

## What it is good for

- **Less leaves the Mac.** A screenshot shows everything on the display: every window, the menu bar, a notification that happens to appear. The outline is the one window in front, and only what it says about itself.
- **No vision needed.** The model for commands does this stage, if you configured one, so a small, fast, text-only model can drive an app. Otherwise the main model does.
- **No guessing at positions.** A click goes to the middle of the element named. Models that are poor at naming pixel positions are not poor at this.
- **Cheap turns.** In a first trial a turn cost about 3,000 input tokens and $0.0005 on Claude Haiku 5.5.

## When it gives the task to screenshots

- **The model asks for it** (`use_screen`), because what the task needs is not in the outline: a picture, a chart, a canvas, a control the app draws without describing it.
- **The window describes too little** to work with. Some apps say almost nothing about themselves.
- **Actions have no effect.** Two turns in a row that changed nothing on the screen mean the outline and the screen do not agree.
- **The model cannot find its way**: three times in a row it named something that is not in the outline, or gave a position of its own.

The stage that follows is told what was done and why it was handed over, so that nothing is done twice.

## What is kept out of it

Whatever a screenshot would not have shown is not in the outline either:

- **An app you keep private** is not written out at all.
- **A page of a site your lists keep the agent off** is not written out.
- **A field that hides what is typed** never shows its value. The app does not read it, and the engine does not accept it if sent.
- **What looks like a secret** in a field or a line of text is blanked, by the same rules as in a tool's output, your own patterns included.
- **A password ClawDive filled in** is blanked wherever it is read afterwards.

And everything an action passes on its way from a screenshot, it passes from the outline: the approval gate, the label of the button under the click as macOS reports it, your lists of sites and apps, the check that the spot has not changed meanwhile, the rules for password fields and credentials. The outline stage is the same loop with words in place of a picture, not a second implementation of the rules.

The screen is still captured during this stage, on the Mac, to tell whether an action changed anything. Those pictures are not sent.

## What it does not do

- **Menus.** An app's menu bar is not in the outline. Commands are reached by keyboard shortcut.
- **Dragging.**
- **What is out of view.** Only elements inside the window's frame are read, as a screenshot would show. The model scrolls for more.
- **Long windows.** At most 400 lines; a window with more says so.
- **Text is words, not layout.** Where meaning lies in where things are, a table drawn without table elements, a diagram, the outline loses it.

## How well this works

Tried with two models, Claude Haiku 5.5 and DeepSeek V4.1 Flash, on a described mail window served by the stand-in desktop: both read the outline, clicked the right fields by name, typed, and moved on with Tab. Because the stand-in window does not change when typed into, both then noticed that the outline did not show their text and handed over to screenshots, which is the behaviour asked for.

What that does not show: how real apps describe themselves. Browsers, native apps and Electron apps differ widely, and a web page can have thousands of elements. Reading the tree on a real Mac, and a whole task done from it, have not been tried.
