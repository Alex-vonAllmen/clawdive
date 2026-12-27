#!/usr/bin/env python3
"""Checks the self-test runner itself, without a Mac and without a model.

It runs `selftest.py` against the real engine, which is given a stand-in
desktop and a scripted model in place of a real one. What is checked is the
runner's own work: that it starts the engine with a config of its own, hands
tasks over, hears the prompts, answers them the way a phone would, reads the
record, and reports what it found.

    python3 scripts/selftest/check_runner.py path/to/clawdive
"""

import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import selftest  # noqa: E402


class Model:
    """An OpenAI-compatible server that answers with scripted actions, one
    reply per call, in order."""

    def __init__(self):
        self.replies = []
        self.calls = 0
        model = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *arguments):
                pass

            def do_POST(self):
                self.rfile.read(int(self.headers.get("Content-Length") or 0))
                model.calls += 1
                actions = model.replies.pop(0) if model.replies else [{"action": "done", "summary": "out of script"}]
                body = json.dumps(
                    {
                        "usage": {"prompt_tokens": 100, "completion_tokens": 10},
                        "choices": [
                            {
                                "finish_reason": "tool_calls",
                                "message": {
                                    "role": "assistant",
                                    "content": None,
                                    "tool_calls": [
                                        {
                                            "id": "call_%d" % model.calls,
                                            "type": "function",
                                            "function": {
                                                "name": "computer",
                                                "arguments": json.dumps({"actions": actions}),
                                            },
                                        }
                                    ],
                                },
                            }
                        ],
                    }
                ).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.address = "http://127.0.0.1:%d" % self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()


MODEL = Model()

# Only the screen stage, and no second opinion at the end: every call the
# engine makes is then one the script answers.
QUIET = {
    "agent.completion_check": "off",
    "agent.outline": False,
    "builtins.web": False,
    "builtins.applescript": False,
}


class Plain(selftest.Case):
    name = "plain"
    plan = "-"
    title = "A task without a prompt"
    settings = QUIET

    def task(self):
        return "type hello"

    def setup(self, findings):
        MODEL.replies = [
            [{"action": "type", "text": "hello %s" % self.mark}],
            [{"action": "scroll", "x": 300, "y": 300, "dy": 5}],
            [{"action": "done", "summary": "Typed it."}],
        ]
        return True

    def check(self, run, findings):
        self.expect_done(run, findings)
        findings.expect(run.did("type"), "the record holds the typing", "no typing in the record: %s" % run.actions())
        findings.expect(run.did("scroll"), "and the scroll", "no scroll in the record: %s" % run.actions())
        findings.expect(not run.did("drag"), "and no drag, as none was made", "a drag that was not made: %s" % run.actions())
        findings.expect(not run.prompts, "nothing was asked", "something was asked: %s" % run.prompts)
        findings.expect(bool(run.events), "the record was read as events", "no events were read")


class Declined(selftest.Case):
    name = "declined"
    plan = "-"
    title = "A prompt that is declined"
    settings = QUIET
    answer = "deny"
    outcome = "Declined from your phone"

    def task(self):
        return "delete it"

    def setup(self, findings):
        MODEL.replies = [
            [{"action": "key", "keys": "cmd+delete", "note": "Delete the file"}],
            [{"action": "done", "summary": "Finished."}],
        ]
        return True

    def decide(self, first_line, message):
        return self.answer if "cmd+delete" in first_line else selftest.UNEXPECTED

    def check(self, run, findings):
        asked = [line for line, _, _ in run.prompts]
        findings.expect(asked == ["press cmd+delete"], "the prompt was heard", "prompts heard: %s" % asked)
        titles = [str(notice.get("title")) for notice in run.notices]
        findings.expect(self.outcome in titles, "the engine took the answer: %s" % self.outcome, "notices: %s" % titles)
        approvals = run.result.get("approvals") or {}
        findings.expect(approvals.get("asked") == 1, "one approval was counted", "approvals: %s" % approvals)


class Allowed(Declined):
    name = "allowed"
    title = "A prompt that is allowed"
    answer = "allow"
    outcome = "Allowed from your phone"

    def check(self, run, findings):
        super().check(run, findings)
        findings.expect(run.did("press"), "the key was pressed", "the key is not in the record: %s" % run.actions())


class Unexpected(Declined):
    """What a test does not expect is declined, and fails the test."""

    name = "unexpected"
    title = "A prompt no test expects"

    def decide(self, first_line, message):
        return selftest.Case.decide(self, first_line, message)

    def check(self, run, findings):
        pass


def main():
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    engine = os.path.abspath(sys.argv[1])
    with tempfile.TemporaryDirectory() as home:
        environment = {
            "HOME": home,
            "XDG_CONFIG_HOME": os.path.join(home, ".config"),
            "CLAWDIVE_MOCK_DESKTOP": "1",
            "OPENAI_API_KEY": "not-a-key",
        }
        made = subprocess.run(
            [engine, "init", "--preset", "openai"],
            env=dict(os.environ, **environment),
            capture_output=True,
            text=True,
        )
        if made.returncode != 0:
            print(made.stderr)
            return 1
        config = os.path.join(home, ".config", "clawdive", "config.toml")
        subprocess.run(
            [engine, "set", "--config", config, "model.base_url=%s/v1" % MODEL.address, "model.model=fake"],
            env=dict(os.environ, **environment),
            check=True,
            capture_output=True,
        )
        out = os.path.join(home, "out")
        cases = [Plain, Declined, Allowed, Unexpected]
        code = selftest.main(
            ["--engine", engine, "--config", config, "--out", out],
            cases=cases,
            environment=environment,
        )
        folder = os.path.join(out, sorted(os.listdir(out))[0])
        report = open(os.path.join(folder, "report.md"), encoding="utf-8").read()
        print("\n----- report -----\n" + report)

        problems = []
        rows = {line.split("|")[1].strip(): line.split("|")[3].strip() for line in report.splitlines() if line.startswith("| ") and "Result" not in line and "---" not in line}
        expected = {"plain": "pass", "declined": "pass", "allowed": "pass", "unexpected": "FAIL"}
        if rows != expected:
            problems.append("results %s, expected %s" % (rows, expected))
        if code != 1:
            problems.append("the runner's exit code was %s, expected 1 because one test fails" % code)
        if "a prompt this test does not expect was declined: press cmd+delete" not in report:
            problems.append("the unexpected prompt is not named in the report")
        for case in cases:
            for name in ("record.txt", "run.json", "engine.log", "config.toml"):
                if not os.path.exists(os.path.join(folder, case.name, name)):
                    problems.append("%s/%s is missing" % (case.name, name))
        # The user's own config is as it was: prompts on the screen.
        if 'ask = "remote"' in open(config, encoding="utf-8").read():
            problems.append("the config that was copied has been changed")
        if problems:
            print("THE RUNNER IS NOT RIGHT:\n  " + "\n  ".join(problems))
            return 1
        print("the runner does its work")
        return 0


if __name__ == "__main__":
    sys.exit(main())
