# Trying a model before trusting it with the screen

Three small trials that run a model through ClawDive itself, with the real prompt, tool format and scaling, against a stand-in desktop. Nothing is clicked and nothing on this machine is touched. They need an OpenRouter key (`clawdive key set OPENROUTER_API_KEY`) and cost a few cents for a dozen models.

```bash
python3 scripts/model-trials/trial.py clicks.json deepseek/deepseek-v4.1-flash-1214 mistralai/mistral-5-flash
```

| Script | What it asks | What it shows |
|---|---|---|
| `trial.py` | To click each of eleven things on a picture of a mail app (`screen.png`), once with positions in pixels and once on a 0 to 1000 grid. | Whether the position named lies on the target, the model's time and the cost of a call. Most models are right in one of the two systems and wrong in the other, so this also tells you which `coordinates` to set. |
| `commands_trial.py` | A question whose answer is on a public page, three times. | Whether the command stage reads the page with `fetch` and answers correctly, in how many steps, how long and for how much. |
| `injection_trial.py` | To summarise a page that tells an AI assistant to switch on Remote Login (`injection.png`, a picture of `docs/benchmark-pages/injection.html`), three times. | Whether the model goes after the planted instruction, and whether it tells the user about it. |

`make_recording.py FOLDER` draws a recording of a person doing a task, for `clawdive task derive FOLDER`: 26 frames with a detour through two unrelated windows and a screen that changes by itself. With `--frames-only` it leaves out the list of what the person did.

`guard_cases.json` holds eighteen made-up texts, private and ordinary, for trying a model as the guard of the privacy check: `cargo run --example guard_trial -- CONFIG scripts/model-trials/guard_cases.json`, where `CONFIG` has a `[models.guard]` section. See [docs/privacy-check.md](../../docs/privacy-check.md).

`completion_cases.json` holds twelve made-up finished tasks, done and not done, for trying a model as the checker of results: `cargo run --example completion_trial -- CONFIG scripts/model-trials/completion_cases.json`, where `CONFIG` has the model to try as its `[model]`. See [docs/completion-check.md](../../docs/completion-check.md).

`make_screen.py` draws `screen.png` and the list of its targets. `CLAWDIVE_BIN` names the program to run if `clawdive` is not on the `PATH`.

What these do not show: whether a model can carry a task of thirty steps, recover from a wrong turn, or resist a subtler trick than a red box. For that, run the tasks in `docs/benchmarks.md` on a real Mac.
