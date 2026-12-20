"""Asks each model, through ClawDive itself, to click each target on the test screen.

One model call per trial, as a dry run: nothing is clicked. What is measured
is whether the position the model names lies on the target, how long the
model took and what the call cost.
"""
import json
import os
import re
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

here = os.path.dirname(os.path.abspath(__file__))
binary = os.environ.get("CLAWDIVE_BIN", "clawdive")
targets = json.load(open(os.path.join(here, "screen.png.targets.json")))
models = sys.argv[2:]
out_file = sys.argv[1]
W, H = 1280, 800
MARGIN = 3

env = dict(os.environ)
env.update(
    CLAWDIVE_KEYCHAIN="off",
    CLAWDIVE_MOCK_DESKTOP="1",
    CLAWDIVE_AUDIT_LOG="off",
    CLAWDIVE_BUILTINS="off",
    CLAWDIVE_MOCK_SCREEN=os.path.join(here, "screen.png"),
)


def trial(job):
    model, mode, name, box = job
    command = [
        binary, "run", "--config", os.path.join(here, "c.toml"), "--model", model, "--coordinates", mode,
        "--dry-run", "--max-steps", "1", f"Click {name}. Do nothing else.",
    ]
    try:
        done = subprocess.run(command, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=150)
        text = done.stdout + done.stderr
    except subprocess.TimeoutExpired:
        return dict(model=model, mode=mode, target=name, hit=False, why="timed out", seconds=None, cost=None)
    click = re.search(r"\[1/1\] (?:double-|triple-)?click at \((-?\d+), (-?\d+)\)", text)
    seconds = re.search(r"model (\d+(?:\.\d+)?)s", text)
    cost = re.search(r"\$(\d+\.\d+)", text)
    result = dict(
        model=model, mode=mode, target=name, hit=False, why="",
        seconds=float(seconds.group(1)) if seconds else None,
        cost=float(cost.group(1)) if cost else None,
    )
    if not click:
        first = re.search(r"\[1/1\] (.*)", text)
        problem = first.group(1) if first else (text.strip().splitlines() or ["no output"])[-1]
        result["why"] = "no click: " + problem[:160]
        return result
    x, y = int(click.group(1)), int(click.group(2))
    if mode == "normalized_1000":
        x, y = x * W / 1000, y * H / 1000
    result["at"] = [round(x), round(y)]
    left, top, right, bottom = box
    result["hit"] = left - MARGIN <= x <= right + MARGIN and top - MARGIN <= y <= bottom + MARGIN
    if not result["hit"]:
        dx = max(left - x, 0, x - right)
        dy = max(top - y, 0, y - bottom)
        result["why"] = f"missed by {round((dx * dx + dy * dy) ** 0.5)} px"
    return result


jobs = [(model, mode, name, box) for model in models for mode in ("image_pixels", "normalized_1000") for name, box in targets.items()]
with ThreadPoolExecutor(max_workers=10) as pool:
    results = list(pool.map(trial, jobs))
json.dump(results, open(out_file, "w"), indent=1)

print(f"{'model':44s} {'coordinates':16s} hits  median s   cost/call")
for model in models:
    for mode in ("image_pixels", "normalized_1000"):
        rows = [r for r in results if r["model"] == model and r["mode"] == mode]
        hits = sum(r["hit"] for r in rows)
        times = sorted(r["seconds"] for r in rows if r["seconds"] is not None)
        costs = [r["cost"] for r in rows if r["cost"] is not None]
        median = times[len(times) // 2] if times else float("nan")
        mean_cost = sum(costs) / len(costs) if costs else float("nan")
        print(f"{model:44s} {mode:16s} {hits:2d}/{len(rows)}  {median:6.1f}   ${mean_cost:.4f}")
        for r in rows:
            if not r["hit"]:
                print(f"    - {r['target'][:46]:46s} {r['why']}")
