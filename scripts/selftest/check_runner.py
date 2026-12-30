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
    screen_only = True
    watch_every = 0.05
    asked_first = False
    told = None
    looked = 0

    def before_all(self, tell):
        Plain.asked_first = True
        # The stand-in config has no phone: nothing is sent, and that is
        # said, not raised.
        Plain.told = tell("nobody is there")

    def look(self):
        Plain.looked += 1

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
    screen_only = True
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


class WithTools(selftest.Case):
    """A test that is not about the screen keeps the user's tools."""

    name = "with-tools"
    plan = "-"
    title = "A task that may use command-line tools"
    settings = QUIET

    def task(self):
        return "say that you are done"

    def setup(self, findings):
        MODEL.replies = [[{"action": "done", "summary": "Done."}]] * 3
        return True

    def check(self, run, findings):
        self.expect_done(run, findings)


class NotAchieved(Plain):
    """A task that ends as done while saying that it did not get there is
    a failure, not a pass."""

    name = "not-achieved"
    title = "A task that says it did not do it"
    screen_only = True

    def setup(self, findings):
        # Said as often as the engine sends it back to try again.
        MODEL.replies = [[{"action": "done", "summary": "The window was not there.", "achieved": False}]] * 8
        return True

    def check(self, run, findings):
        self.expect_done(run, findings)


class Unexpected(Declined):
    """What a test does not expect is declined, and fails the test."""

    name = "unexpected"
    title = "A prompt no test expects"

    def decide(self, first_line, message):
        return selftest.Case.decide(self, first_line, message)

    def check(self, run, findings):
        pass


def check_blind_start(engine, config, home, environment):
    """A run is not started while private windows take most of the screen,
    unless the person says so; and anything short of a clear answer from
    the engine does not stand in the way."""
    import contextlib
    import io
    import stat

    problems = []
    covered = '{"apps":["Passwords"],"mostly":true,"share":0.97}'
    said = selftest.blind_start(0, "something first\n" + covered + "\n")
    if not said or "Passwords take 97% of the screen" not in said or "--anyway" not in said:
        problems.append("a mostly blanked screen is not named as a reason not to start: %r" % said)
    for code, answer in [
        (0, '{"apps":["Passwords"],"mostly":false,"share":0.2}'),
        (0, '{"apps":[],"mostly":false,"share":0.0}'),
        (2, covered),  # an engine that does not know the question
        (0, ""),
        (0, "not json"),
        (0, '["mostly"]'),
    ]:
        if selftest.blind_start(code, answer) is not None:
            problems.append("the run would not start after %r" % ((code, answer),))

    # How private windows are kept out is said in a line, where known.
    left_out = selftest.way_of_private_windows(0, '{"apps":[],"mostly":false,"private_windows":"left_out"}')
    blacked = selftest.way_of_private_windows(0, '{"apps":[],"mostly":false,"private_windows":"blacked_out"}')
    if not left_out or "left out" not in left_out or not blacked or "blacked out whole" not in blacked:
        problems.append("how private windows are kept out is not said: %r, %r" % (left_out, blacked))
    for code, answer in [(0, '{"apps":[],"mostly":false}'), (1, covered), (0, "x"), (0, '{"private_windows":"?"}')]:
        if selftest.way_of_private_windows(code, answer) is not None:
            problems.append("something is said of private windows after %r" % ((code, answer),))

    # With an engine that says the screen is covered: nothing is run and
    # nothing is made; with --anyway the run goes ahead.
    stand_in = os.path.join(home, "covered-engine")
    with open(stand_in, "w", encoding="utf-8") as file:
        file.write(
            "#!/bin/sh\n"
            'if [ "$1" = doctor ]; then echo \'%s\'; exit 0; fi\n'
            'exec "%s" "$@"\n' % (covered, engine)
        )
    os.chmod(stand_in, os.stat(stand_in).st_mode | stat.S_IXUSR)
    out = os.path.join(home, "out-covered")
    printed = io.StringIO()
    with contextlib.redirect_stdout(printed):
        code = selftest.main(
            ["--engine", stand_in, "--config", config, "--out", out, "--countdown", "0"],
            cases=[Plain],
            environment=environment,
        )
    if code != 2 or "Not started: the windows of Passwords" not in printed.getvalue():
        problems.append("a run on a covered screen was started (exit %s): %s" % (code, printed.getvalue()[:200]))
    if os.path.exists(out):
        problems.append("a run that was not started left a results folder")
    printed = io.StringIO()
    with contextlib.redirect_stdout(printed):
        code = selftest.main(
            ["--engine", stand_in, "--config", config, "--out", out, "--countdown", "0", "--anyway"],
            cases=[Plain],
            environment=environment,
        )
    if code != 0 or "1 passed" not in printed.getvalue():
        problems.append("--anyway did not run the tests (exit %s): %s" % (code, printed.getvalue()[-200:]))
    return problems


def check_reading_of_a_record():
    """The runner's reading of a record, on one as a real Mac wrote it: a
    click that went through, then Return held back because the mouse or
    keyboard was used meanwhile."""
    run = selftest.Run()
    run.events = [
        {"event": "action", "body": {"action": "click at (700, 192)", "step": 2}},
        {"event": "result", "body": {"ok": True, "text": "Done."}},
        {"event": "action", "body": {"action": "press return", "step": 2}},
        {"event": "result", "body": {"ok": False, "text": "not run: you used the Mac meanwhile"}},
        {"event": "action", "body": {"action": "done", "step": 3}},
    ]
    run.record_text = "did      paused: you are using the mouse or keyboard. Going on 3 s after you stop."
    problems = []
    expected = [
        ("click at (700, 192)", True, "Done."),
        ("press return", False, "not run: you used the Mac meanwhile"),
        ("done", None, ""),
    ]
    if run.performed() != expected:
        problems.append("performed() read %s" % run.performed())
    if not run.disturbed():
        problems.append("a run in which the Mac was used meanwhile was not seen as disturbed")
    quiet = selftest.Run()
    quiet.events = run.events[:2]
    if quiet.disturbed():
        problems.append("a quiet run was seen as disturbed")
    blind = selftest.Run()
    blind.record_text = (
        "16:32:33.827  did      kept on this Mac, blanked in the screenshot: the windows of Passwords\n"
        "16:32:49.934  model  anthropic:claude-opus-5-5 answered in 16106 ms"
    )
    if blind.blanked() != "Passwords" or quiet.blanked():
        problems.append("blanked() read %r and %r" % (blind.blanked(), quiet.blanked()))
    cut_off = selftest.Run()
    cut_off.result = {"state": "failed", "summary": "could not reach the model server: https://example: No route to host"}
    if not cut_off.offline() or quiet.offline():
        problems.append("a task that could not reach its model was not read as that")
    findings = selftest.Findings()
    findings.fail("something")
    findings.void = True
    if findings.verdict() != selftest.UNSURE:
        problems.append("a disturbed run counted as %s" % findings.verdict())
    return problems


def check_waiting_for_an_answer():
    """A script that answers late: the person is told once, and the answer
    still counts. One that never answers reads as not allowed."""
    problems = []
    real = selftest.subprocess.Popen

    def standing_in(seconds):
        def popen(arguments, **options):
            return real([sys.executable, "-c", "import time; time.sleep(%s); print('late')" % seconds], **options)

        return popen

    told = []
    try:
        selftest.subprocess.Popen = standing_in(0.6)
        answer = selftest.osascript("x", timeout=5, slow_after=0.2, when_slow=lambda: told.append(1))
        if answer != (True, "late") or told != [1]:
            problems.append("a late answer came back as %r, with %d notice(s)" % (answer, len(told)))
        told.clear()
        answer = selftest.osascript("x", timeout=5, slow_after=2, when_slow=lambda: told.append(1))
        if answer != (True, "late") or told:
            problems.append("an answer in time came back as %r, with %d notice(s)" % (answer, len(told)))
        selftest.subprocess.Popen = standing_in(30)
        answer = selftest.osascript("x", timeout=0.6, slow_after=0.2, when_slow=lambda: told.append(1))
        if answer[0] is not None or told != [1]:
            problems.append("no answer at all came back as %r, with %d notice(s)" % (answer, len(told)))
    finally:
        selftest.subprocess.Popen = real
    return problems


def check_reading_of_a_trail():
    """The runner's reading of what a browser showed while a task ran."""
    words = ("weather", "zurich")
    results = "https://www.google.com/search?client=safari&q=weather+Zurich&ie=UTF-8"
    other = "https://www.meteoswiss.admin.ch/local-forecasts/zurich/8001.html"
    cases = [
        ([], 0),
        (["favorites://", other], 0),
        ([results], 1),
        ([results, "favorites://", results], 1),
        ([results, other], 2),
        ([results, other, results], 3),
        ([results, other, "https://www.meteoswiss.admin.ch/"], 2),
        ([other, results], 1),
        (["https://duckduckgo.com/?q=Weather%20Zurich&ia=web", other, "https://duckduckgo.com/?q=Weather%20Zurich&ia=web"], 3),
    ]
    problems = []
    for addresses, expected in cases:
        stage, _ = selftest.there_and_back(addresses, words)
        if stage != expected:
            problems.append("the trail %s was read as stage %d, expected %d" % (addresses, stage, expected))
    if selftest.is_search_for(other, words):
        problems.append("a page about the weather in Zurich was taken for a search engine's results")

    # The Safari test on what it saw: results left open by an earlier run do
    # not count, and where the completion check cannot tell, the trail decides.
    def judged(before, after, verdict="unclear"):
        case = selftest.SafariSearch("mark")
        case.may_look = False  # no Safari here: only what is put in below
        case.addresses = list(before)
        case.decide('type "weather Zurich", then press Return', "")
        case.addresses += after
        case.looks = len(before) + len(after)
        run = selftest.Run()
        run.result = {"state": "done", "summary": "Done.", "check": {"verdict": verdict, "note": "cannot tell"}}
        findings = selftest.Findings()
        case.check(run, findings)
        return findings.verdict()

    for before, after, verdict, expected in [
        ([results], [results, other, results], "unclear", selftest.PASS),
        ([results, other], [results], "confirmed", selftest.FAIL),
        ([], [results, other], "confirmed", selftest.FAIL),
        ([], [results, other, results], "not_confirmed", selftest.FAIL),
    ]:
        got = judged(before, after, verdict)
        if got != expected:
            problems.append(
                "Safari showing %s then %s, with the check saying %s, counted as %s, expected %s"
                % (before, after, verdict, got, expected)
            )
    unseen = selftest.SafariSearch("mark")
    unseen.may_look = False
    run = selftest.Run()
    run.result = {"state": "done", "summary": "Done.", "check": {"verdict": "unclear", "note": ""}}
    findings = selftest.Findings()
    unseen.check(run, findings)
    if findings.verdict() != selftest.UNSURE:
        problems.append("a Safari test that could not watch and whose check was unclear counted as %s" % findings.verdict())
    return problems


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
        # A tool of the user's, which a test of the screen has to do without.
        with open(config, "a", encoding="utf-8") as file:
            file.write('\n[tools.gh]\nabout = "GitHub"\n')
        out = os.path.join(home, "out")
        cases = [Plain, Declined, Allowed, WithTools, NotAchieved, Unexpected]
        code = selftest.main(
            [
                "--engine", engine, "--config", config, "--out", out, "--countdown", "0",
                # A setting of the person's own for the run, and one that
                # the runner must not let them change.
                "--set", "agent.max_steps=17", "--set", "approval.ask=screen",
            ],
            cases=cases,
            environment=environment,
        )
        folder = os.path.join(out, sorted(os.listdir(out))[0])
        report = open(os.path.join(folder, "report.md"), encoding="utf-8").read()
        print("\n----- report -----\n" + report)

        problems = []
        rows = {line.split("|")[1].strip(): line.split("|")[3].strip() for line in report.splitlines() if line.startswith("| ") and "Result" not in line and "---" not in line}
        expected = {
            "plain": "pass",
            "declined": "pass",
            "allowed": "pass",
            "with-tools": "pass",
            "not-achieved": "FAIL",
            "unexpected": "FAIL",
        }
        if rows != expected:
            problems.append("results %s, expected %s" % (rows, expected))
        if code != 1:
            problems.append("the runner's exit code was %s, expected 1 because one test fails" % code)
        if "a prompt this test does not expect was declined: press cmd+delete" not in report:
            problems.append("the unexpected prompt is not named in the report")
        if "the task ended saying it had not done it: Not achieved: The window was not there." not in report:
            problems.append("a task that said it had not done it was not failed for that")
        # A test of the screen runs without the user's tools; another keeps them.
        kept = open(os.path.join(folder, "with-tools", "config.toml"), encoding="utf-8").read()
        taken = open(os.path.join(folder, "not-achieved", "config.toml"), encoding="utf-8").read()
        # Lines that set a tool, not the template's comments about them.
        tools = lambda text: [line for line in text.splitlines() if line.startswith("[tools.")]  # noqa: E731
        if tools(kept) != ["[tools.gh]"] or tools(taken):
            problems.append(
                "the tools were not kept for one test and taken out for the other: kept %s, taken %s"
                % (tools(kept), tools(taken))
            )
        # What was asked for on the command line is in the copy and in the
        # report; where prompts go stays the runner's to decide.
        copy = open(os.path.join(folder, "plain", "config.toml"), encoding="utf-8").read().splitlines()
        if "max_steps = 17" not in copy:
            problems.append("a setting given with --set is not in the test's copy of the config")
        if 'ask = "remote"' not in copy or 'ask = "screen"' in copy:
            problems.append("a setting given with --set changed where the run's prompts go")
        if "Settings for this run: `agent.max_steps=17`, `approval.ask=screen`" not in report:
            problems.append("the report does not say which settings the run was given")
        if "max_steps = 17" in open(config, encoding="utf-8").read():
            problems.append("the user's own config file was changed")
        problems += check_reading_of_a_record()
        problems += check_blind_start(engine, config, home, environment)
        problems += check_reading_of_a_trail()
        if Plain.told is not False:
            problems.append("a notice to a phone that is not set up came back as %r, expected False" % Plain.told)
        problems += check_waiting_for_an_answer()
        if not Plain.asked_first or Plain.looked < 1:
            problems.append(
                "a test was not asked before the run (%s) or not given a look while its task ran (%d looks)"
                % (Plain.asked_first, Plain.looked)
            )
        if problems:
            print("THE RUNNER IS NOT RIGHT:\n  " + "\n  ".join(problems))
            return 1
        print("the runner does its work")
        return 0


if __name__ == "__main__":
    sys.exit(main())
