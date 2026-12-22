#!/usr/bin/env python3
"""Records one run of the suite for run.sh, from pytest's exit status and its JUnit report.

It adds a line to e2e-results.log, the run's verdict, counts, duration, and failed tests, and a JSON line to
e2e-metrics.jsonl, the figures the tests gave to `record_property` and how long the slower ones took. Both are in
the history directory, newest last. A run's id is its start time, which also names its console log and report.

The verdict comes from the report and the exit status, never from the console text: Failed when a test failed,
Passed when pytest finished with none, and Incomplete when it was interrupted or killed. A run that selected no
test is not recorded."""

import argparse
import json
import pathlib
import platform
import re
import xml.etree.ElementTree as ET

# pytest's exit statuses: https://docs.pytest.org/en/stable/reference/exit-codes.html
OK, USAGE_ERROR, NO_TESTS = 0, 4, 5
# A test's time, its fixtures' included, is kept from this many seconds up; the report has every test's.
SLOW = 1.0
COLOUR = re.compile(r"\x1b\[[0-9;]*m")
HEADER = """\
# One line for each run of tests/e2e/run.sh, newest last, written by tests/e2e/record.py: the run's id, its
# verdict, pytest's arguments, the counts and duration, the version, the machine, and the failed tests.
"""


def name(case):
    """A test's id as pytest takes it, without the directory: test_fleet.py::test_name[param]."""
    module, *classes = case.get("classname").split(".")
    return "::".join([f"{module}.py", *classes, case.get("name")])


def value(text):
    """A recorded property's value: the JSON it holds, or its text. JSON has no infinity, so one stays text."""
    try:
        return json.loads(text, parse_constant=str)
    except ValueError:
        return text


def read(path):
    """The report's counts, duration, failed tests, figures, and slower tests; None when a killed run left no
    whole report."""
    try:
        suite = ET.parse(path).getroot().find("testsuite")
    except (OSError, ET.ParseError):
        return None
    counts = {key: int(suite.get(key)) for key in ("tests", "failures", "errors", "skipped")}
    failed, figures, seconds = [], {}, {}
    for case in suite.iter("testcase"):
        if not case.get("classname"):
            continue  # What an interrupt leaves for the test it stopped: no name, time, or outcome.
        test, took = name(case), float(case.get("time"))
        if (case.find("failure") is not None or case.find("error") is not None) and test not in failed:
            failed.append(test)
        properties = {p.get("name"): value(p.get("value")) for p in case.iter("property")}
        if properties:
            figures[test] = properties
        if took >= SLOW:
            seconds[test] = round(took, 1)
    return {
        "passed": counts["tests"] - counts["failures"] - counts["errors"] - counts["skipped"],
        "failed": counts["failures"],
        "errors": counts["errors"],
        "skipped": counts["skipped"],
        "duration_secs": round(float(suite.get("time")), 1),
        "failed_tests": failed,
        "figures": figures,
        "test_secs": seconds,
    }


def verdict(status, report):
    if report and report["failed_tests"]:
        return "Failed"
    return "Passed" if status == OK and report else "Incomplete"


def summary(status, report):
    """The counts and the duration, as `307 passed, 1 failed in 167.4s`."""
    if report is None:
        return f"no report (exit {status})"
    counts = [f"{report[key]} {key}" for key in ("passed", "failed", "skipped", "errors") if report[key]]
    text = f"{', '.join(counts) or 'no test finished'} in {report['duration_secs']}s"
    return text if status in (OK, 1) else f"{text} (exit {status})"


def append(path, line, header=""):
    new = not path.exists()
    with path.open("a") as f:
        f.write((header if new else "") + line + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--run", required=True, help="the run's id")
    parser.add_argument("--status", required=True, type=int, help="pytest's exit status")
    parser.add_argument("--version", required=True, help="the pool's version")
    parser.add_argument("--args", required=True, help="the arguments pytest ran with")
    parser.add_argument("--log", required=True, type=pathlib.Path, help="the run's console log")
    parser.add_argument("--report", required=True, type=pathlib.Path, help="the run's JUnit report")
    parser.add_argument("--history", required=True, type=pathlib.Path, help="the history's directory")
    args = parser.parse_args()

    args.log.write_text(COLOUR.sub("", args.log.read_text(errors="replace")))
    report = read(args.report)
    selected = report and report["passed"] + report["failed"] + report["errors"] + report["skipped"]
    if args.status in (USAGE_ERROR, NO_TESTS) or (args.status == OK and report and not selected):
        print("e2e: no test ran, so nothing is recorded")
        return

    outcome = verdict(args.status, report)
    machine = f"{platform.machine()} {platform.node().split('.')[0]}"
    fields = [args.run, f"{outcome:<10}", args.args, summary(args.status, report), args.version, machine]
    failed = report["failed_tests"] if report else []
    if failed:
        fields.append(" ".join(failed))
    args.history.mkdir(parents=True, exist_ok=True)
    append(args.history / "e2e-results.log", "  ".join(fields), HEADER)
    run = {"run": args.run, "verdict": outcome, "args": args.args, "version": args.version, "machine": machine}
    append(args.history / "e2e-metrics.jsonl", json.dumps(run | (report or {})))

    print(f"\ne2e: {outcome}, {summary(args.status, report)}")
    for test in failed:
        print(f"  {test}")
    print(f"e2e: log {args.log}\ne2e: history {args.history}")


if __name__ == "__main__":
    main()
