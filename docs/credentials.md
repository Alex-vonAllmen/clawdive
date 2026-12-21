# Credentials: filled in by ClawDive, seen by no model

Many tasks worth handing over begin with a sign-in. ClawDive can do the sign-in with a password you stored, under one rule that everything here is built around:

**A model never sees a credential. Not as text, and not as pixels.**

## How a password gets from you to a field

1. **You store it once.** In the app's settings (Privacy), or:

   ```bash
   clawdive credential add github --site github.com --username alex
   ```

   The password is asked for without being shown. It goes into the macOS Keychain. The file next to your config, `credentials.toml`, lists the name, the site and the user name, and holds no password in any form.

2. **The model is told that it exists.** Its instructions list each credential's name and what it is for: `"github": for github.com`. Not the user name, and nothing of the password.

3. **The model asks for it by name.** It clicks into the field and sends `{"action": "fill", "credential": "github", "part": "password"}`. That action carries a name. It cannot carry a password, because the model does not have one.

4. **ClawDive checks, then you are asked.** See the next section. Only after the approval gate has let the action through is the password read from the Keychain.

5. **ClawDive types it.** Key by key, into the field with the focus. Never through the clipboard, where a clipboard manager would keep it. The model is told "Filled in the password of "github". You are not shown it."

## What is checked before anything is typed

| Check | Why |
|---|---|
| The page in front is on the credential's site (or its app is in front). | A page that asks for your GitHub password and is not GitHub does not get it. The site is compared the way the list of sites is: `github.com` covers `gist.github.com`, not `github.com.sign-in.example`. |
| The address of the page can be read at all. | Where ClawDive cannot tell which site is in front, it does not guess. This means a site credential works in the Mac app, with a browser it can read, and not from the terminal. |
| For the password: the focus is in a password field. | Such a field shows dots. The screenshot taken afterwards therefore does not show the password. Into a field that would show it, it is not typed. |
| Your lists of sites and apps allow the action. | As for any typing. |
| You say yes, or a saved task was given the credential. | Below. |
| Once more, right before typing: the focus is still in a password field, and the page is still the credential's. | An approval prompt can be open for minutes, and things move meanwhile. |

What fails a check is refused, and the model is told why. You are not asked about it.

## Who decides that it is filled in

- **In an ordinary task you are asked each time.** The prompt names the credential and nothing else: `fill in the password of the stored credential "github"`.
- **A saved task you gave the credential to** fills it in without a question. You give it in the review window, or in the task's file:

  ```toml
  credentials = ["github"]
  ```

- **Where nobody is asked**, with `confirm = "never"` or in a saved task that runs without questions, a credential the task was not given is not filled in at all. Switching the questions off does not hand out your passwords.

The first two are the approval gate's rule, and that rule is among the ones checked by Kani for every mode and answer. The third is applied before the gate and is tested.

## Where the password does not go

Each of these is checked by a test that looks for the password in everything the engine produced. What the Mac app and macOS do with the one request to type it has not run on a real Mac.

- **Requests to a model.** Not in the instructions, not in any turn of the conversation, not in a tool's result.
- **The approval prompt**, on the screen or on your phone, and the approval log.
- **The task record** in the app, the trace of a run (`--trace-dir`), and what the terminal prints.
- **The clipboard.**
- **Messages between the engine and the app**, except the one request to type it, which is marked as a secret.
- **A recording of a task.** A recording notes how many characters you type, not which.

And as a second net, for the rest of the task after a password was filled in:

- If it turns up in **what a tool prints**, it is replaced before the model reads the output.
- If it is read **on the screen**, in clear, the line is blacked out in the screenshot. This is done whether or not you have the blacking-out of secrets switched on. It needs the Mac app, which reads the text in a screenshot; the terminal cannot.

## What this does not prevent

Stated plainly, because "never" deserves its limits spelled out:

- **The site itself gets the password.** That is what signing in is. The check on the site is what makes it the right one.
- **A "show password" control** makes the field show the password. The second net blacks it out if the text is read correctly. Reading text off a picture misreads now and then, and is not done at all from the terminal. The model is told not to try this; that is an instruction.
- **A script you approve.** `applescript` could read the field back and return it in a form the second net does not recognise: encoded, reversed, in pieces. A script is put to you every time with its full text. Do not approve one that reads a password field.
- **A password shorter than four characters** is not looked for by the second net, since it would blank ordinary words.
- **Other programs on your Mac.** The Keychain item is read through macOS's own `security` tool, as API keys are, so a program running as you can ask for it too. It protects the password at rest.
- **The user name is not a secret.** It shows on the screen once filled in, and the model sees it there.

## Not built

- **One-time codes** and passkeys. A sign-in that asks for a code still needs you.
- **Your existing passwords.** ClawDive does not read the entries of Safari, iCloud Keychain or a password manager; you store what it may use. Reading macOS's own password store needs a signed app with an entitlement the project does not have.
- **Credentials on Windows or Linux.** The list and the rules are not Mac-specific; the place the password is kept is.

## What has been tested

The rules, the checks, the refusals and the absence of the password from everything listed above are covered by the test suite, against a scripted model and a recording desktop, and once through the engine and a stand-in for the app.

None of it has run on a real Mac: not the Keychain item, not the typing into a real password field, not the reading of a real browser's address that the site check rests on.
