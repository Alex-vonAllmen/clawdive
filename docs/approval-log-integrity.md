# Can the approval log be trusted?

The approval log records every prompt: what was asked, when, on which channel, and how it was answered. It is what you would look at to find out what an agent was allowed to do on your Mac. That is only worth something if a change to it shows.

This page says what ClawDive now does about that, what each part can and cannot show, and what was looked at and not built.

## Who could change the log

The log is a file in your account. Three kinds of thing might want to change it.

| Who | Example | Stopped by |
|---|---|---|
| An accident | An editor that rewrites the file, a sync tool, a crash in the middle of a line | The chain |
| A program running as you that does not know how the log works | A tidy-up script, a careless agent with a shell | The chain |
| A program or person acting as you that does know | An agent told to cover its tracks, someone at your unlocked Mac | The chain and the Keychain slow them down. Only a record held somewhere they cannot reach shows them up: the phone |

Nothing on one machine is proof against the third. A program that runs as you can do to your files what you can. What can be done is to make the change show, and to keep some of the evidence where it cannot follow.

## What is built

### 1. A chain through the entries

Every entry carries a number, `seq`, and a hash, `chain`. The hash is the SHA-256 of the previous entry's hash and of this entry. The first entry follows on a row of zeros.

```json
{"answered_on":"phone","at":"2026-12-21T08:14:02Z","event":"approved","id":"5c1e…","seq":58,"waited_ms":4210,"chain":"9f2c41d0a3b1…"}
```

- **Shows:** an entry that was changed, taken out, put in or moved. Every entry after it no longer follows.
- **Does not show:** entries removed from the end, since what is left is still a sound chain. Nor a log written anew from the first entry on, with every hash worked out again.

A log from before this version has entries with no chain. The first chained entry follows on the hash of everything that was in the file until then, so a later change to those old lines shows too. What happened to them before that point cannot be told.

Two programs can write to the log, the app's engine and the server for other agents. Each takes a lock on the file for the length of one entry, so that two entries never follow on the same one.

### 2. The last entry, kept in the Keychain

After every entry, its number and hash are written to an item in your login Keychain, named `CLAWDIVE_APPROVAL_LOG_HEAD`.

- **Shows:** a log that ends before the Keychain says it does, which means entries were removed from the end. And a log of the right length whose last hash differs, which means it was written anew.
- **Does not show:** a change by something that also rewrites the Keychain item. ClawDive writes the item with the system's `security` tool, and any program running as you can run the same tool to replace it.

This raises the cost of covering a change from "edit a file" to "work out the chain again and know to update a Keychain item". It is not a lock.

It is skipped where the Keychain is not in use: with `CLAWDIVE_KEYCHAIN=off`, in a session over SSH where the Keychain is locked, and on other systems. `verify` then says that a log cut off at its end would not show.

### 3. The phone as a witness

Where approvals go to your phone, each notification ends with the entry's number and the start of its hash:

```text
Log entry 57:9f2c41d0a3b1
```

Your phone keeps its notifications, and nothing on the Mac can reach in and change them.

- **Shows:** whether the log on the Mac still has that entry with that hash. If someone wrote the log anew, an old notification no longer matches.
- **Does not show:** anything about prompts that were never sent to the phone, with `ask = "screen"`.

This is the only part that holds against someone who has your account and knows how the log works.

## Checking the log

```bash
clawdive approval verify
```

```text
chain: intact, 58 entries, the last is 58:9f2c41d0a3b1
Keychain: the log ends where it says, at entry 58
```

To check it against a notification on your phone, give the number and hash it shows:

```bash
clawdive approval verify --expect 57:9f2c41d0a3b1
```

```text
given: entry 57 is in the log with that hash
```

The command exits with 1 if the chain is broken, if entries are missing from the end, or if a given hash is not in the log. What it prints when something is wrong:

| It says | It means |
|---|---|
| `chain: BROKEN`, with the lines | An entry was changed, removed, added or moved at or before that line |
| `Keychain: MISSING` | The Keychain records a later entry than the log ends with: entries were removed from the end |
| `Keychain: MISMATCH` | The last entry has another hash than the Keychain recorded: the log was written anew |
| `given: MISMATCH` | The entry the phone was shown is not in the log with that hash |
| `Keychain: no record` | Nothing to hold the log's end against on this machine |

### What is proved about the check

The logic of the check is in the core, apart from the hash, and is checked with [Kani](https://model-checking.github.io/kani/) for every input in its range:

- Granted a hash that does not collide, the only file that passes both `chain: intact` and `Keychain: the log ends where it says` is the file that was written. An entry changed, removed, put in or moved, or a whole log written anew with fresh hashes, fails one of the two. This is shown for every log of up to three entries against every file whatever of up to three lines.
- A log that has only gone on since an anchor was written is told apart from one that was rewritten before it.
- A log that ends early is reported as missing exactly the entries it lacks.

What this rests on and does not show: that SHA-256 does not collide, which is assumed; the reading of lines and the computing of hashes, which are tested; and the anchor. The proof says what the Keychain's copy is worth if it is intact. It says nothing about someone who rewrites the file and the Keychain item together, which is what the phone's copy is for.

The task record uses the same chain and the same check, for each task's file and for the index.

## What was looked at and not built

**Signing each entry.** A signature says who wrote an entry; the chain already says that nothing was changed since. A signature only adds something if the key cannot be used by whoever wants to forge. A key in a file or in the Keychain can be used by any program running as you. A key in the Secure Enclave cannot be copied, but it can be used, unless its use is tied to one app's identity or to your fingerprint. Tying it to the app needs a keychain access group, which needs the app to be signed with an Apple Developer ID, which ClawDive is not. Tying it to your fingerprint means Touch ID for every entry. Worth doing once the app has a Developer ID. Not tried.

**The system's own log.** macOS keeps a log that belongs to the system, and a program running as you cannot delete from it. Writing each entry's number and hash there as well would give a second witness on the same Mac, out of your account's reach. Against it: the system keeps that log for days or weeks, not for good, and how long is not something ClawDive can set. Not built and not tried. It is the cheapest next step.

**A witness that is not yours.** The strongest form of the phone's part: send each hash to a place that only adds and never changes, such as a public transparency log or a mailbox you cannot delete from. It works without a phone and for every prompt. It means a network request per entry and a service to trust. Not built.

**A log the user cannot write.** A file owned by another account, written through a small privileged helper, would stop every program running as you. It needs an installer that asks for an administrator's password, which ClawDive has avoided so far.

## Who may read the log

The file is readable by you only (mode 600). It quotes the actions it asked about, typed text included, so it is as private as what you had the agent do.

There is no way yet to give someone a look at the log without giving them your account: no export for an auditor, no separate reader's access. `clawdive approval log` and `clawdive approval verify` are what there is. An export that carries the chain, so that the reader can check it for themselves, is the natural next step, and the chain makes it possible: the file can be copied as it is and verified anywhere.
