"""Gives each model a task for the command-line stage, through ClawDive itself.

The task needs a public web page read with the built-in fetch tool. What
is measured: whether the answer is right, the steps, the time and the cost.
"""
import json
import os
import re
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

here = os.path.dirname(os.path.abspath(__file__))
binary = os.environ.get("CLAWDIVE_BIN", "clawdive")
out_file = sys.argv[1]
models = sys.argv[2:]
RUNS = 3
TASK = (
    "What are the three most recent releases of the Rust programming language, and on which dates did they "
    "come out? The release notes are at https://raw.githubusercontent.com/rust-lang/rust/master/RELEASES.md"
)
EXPECTED = ["1.100.1", "1.100.0", "1.99.1"]

env = dict(os.environ)
env.update(
)


def trial(job):
    model, run = job
    command = [binary, "run", "--config", os.path.join(here, "c.toml"), "--model", model, "--max-steps", "10",
               "--confirm", "never", TASK]
    try:
        done = subprocess.run(command, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=240)
        text = done.stdout + done.stderr
    except subprocess.TimeoutExpired:
        return dict(model=model, run=run, right=False, why="timed out after 240 s")
    steps = re.search(r"finished in (\d+) step", text)
    seconds = re.search(r"time: (\d+(?:\.\d+)?)s total", text)
    cost = re.search(r"cost: \$(\d+\.\d+)", text)
    screen = "continuing on the screen" in text
    # The answer is printed on standard output and the rest on standard
    # error, so the order of the two in `text` says nothing: look in all of it.
    right = bool(steps) and all(version in text for version in EXPECTED) and not screen
    why = ""
    if not right:
        if screen:
            why = "went to the screen"
        elif not steps:
            lines = [line for line in text.strip().splitlines() if line.startswith(("failed", "stopped", "error"))]
            why = (lines or text.strip().splitlines()[-3:])[0][:200]
        else:
            why = "answer incomplete: " + done.stdout.strip()[:200]
    return dict(
        model=model, run=run, right=right, why=why,
        steps=int(steps.group(1)) if steps else None,
        seconds=float(seconds.group(1)) if seconds else None,
        cost=float(cost.group(1)) if cost else None,
    )


jobs = [(model, run) for model in models for run in range(RUNS)]
with ThreadPoolExecutor(max_workers=6) as pool:
    results = list(pool.map(trial, jobs))
json.dump(results, open(out_file, "w"), indent=1)
print(f"{'model':40s} right  steps        seconds            cost")
for model in models:
    rows = [r for r in results if r["model"] == model]
    steps = [r["steps"] for r in rows if r.get("steps")]
    secs = [r["seconds"] for r in rows if r.get("seconds")]
    costs = [r["cost"] for r in rows if r.get("cost") is not None]
    print(f"{model:40s} {sum(r['right'] for r in rows)}/{len(rows)}   {steps!s:12s} {secs!s:18s} {['%.4f' % c for c in costs]}")
    for r in rows:
        if not r["right"]:
            print(f"    - {r['why']}")
