# Updates

ClawDive does not look for a newer version of itself unless you ask it to, or switch that on.

## Looking

- **In the app:** Check for Updates… in the menu. If there is a newer release, a window shows its version and what it says about itself, with Install, Open the Release's Page and Later.
- **In a terminal:**

```bash
clawdive update check
```

- **By itself, if you switch it on:** Settings, General, "Look for a newer version", or in the config file:

```toml
[app]
updates = "off"       # or "check", or "install"
```

| Setting | What the app does |
|---|---|
| `"off"`, the default | Nothing, until you choose Check for Updates |
| `"check"` | Looks once a day. Tells you once when a newer release is there, and the menu item becomes "Update to …" |
| `"install"` | Looks once a day and installs a newer release when no task is running and none of its windows is open, if macOS will keep the app's permissions across the update (see below). Otherwise it tells you, as with `"check"` |

Looking is one request to GitHub for the description of the project's latest release (`api.github.com/repos/Alex-vonAllmen/clawdive/releases/latest`). It carries the name and version of the program asking, as every request does (`clawdive/0.2.0`), and nothing about you, your Mac or what you use ClawDive for. GitHub sees the address it comes from.

## Installing

```bash
clawdive update install --app /Applications/ClawDive.app
```

or Install in the app, which runs the same thing on itself.

1. **The app is downloaded** from the release (`ClawDive-macos.zip`), together with the release's list of checksums. Files are taken only from the project's own releases on GitHub.
2. **The download is checked against that list.** One that does not match is thrown away. This shows the download arrived whole. It is not a signature: the list and the app come from the same place, and what vouches for both is the encrypted connection to GitHub.
3. **The new app has to say it is the version the release names.**
4. **Who signed it is compared with who signed the app in use.** See the next section.
5. **The app in use is moved aside** to `ClawDive.previous.app` in the same folder, and the new one takes its place. If the new one cannot be moved into place, the old one is put back.
6. **The running app notices** that the copy on disk has changed and restarts with it once nothing is in its way, as it does after any build that replaces it. A running task is not cut off.

To go back, quit ClawDive, delete `ClawDive.app` and rename `ClawDive.previous.app` to `ClawDive.app`.

## Permissions and who signed the app

macOS ties the Screen Recording and Accessibility permissions to who signed an app. If an update is signed by the same identity as the app in use, the permissions stay. If it is signed by someone else, or carries no identity at all, macOS treats it as a new app and both have to be granted again.

So an update that would lose the permissions is **not installed unless you say so**:

- From the menu, you are told what it means and can choose Install Anyway.
- With `updates = "install"`, it is not installed by itself. You are told, once per release.
- In a terminal, `--accept-new-signature` lets it through.

**As things stand, that is every update.** The project's releases are built by its CI and carry the ad-hoc signature macOS needs to run a program at all, not an identity. An app you built yourself with `scripts/build-app.sh` and a certificate of your own (the README describes one named `ClawDive Dev`) is signed by you, and a release is not. Until releases are signed with a stable identity, installing one over your app means granting the two permissions again, and the automatic setting will tell you about a release without installing it.

If you build ClawDive from source, a release is also not newer than what you have just because its number is higher than your last build's commit: the comparison goes by version number only.

## What is not there

- **Signed releases**, and a check of the signature before installing. This is the real fix for the section above.
- **Updating the command-line program** that was installed without the app. `update check` works there; to install, fetch the release as the README's quick start shows.
- **Release notes in the app beyond plain text**, and a choice of release other than the latest.

None of this has run on a real Mac yet. The download, the checksum and the exchange of the two apps are tested against a stand-in release server; the comparison of signatures is tested on its rules, not against real signed apps.
