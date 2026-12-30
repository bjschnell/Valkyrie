#!/usr/bin/env python3
"""Tests of scripts/rerun_stalled.py, on what GitHub reported for real runs. CI's coverage job runs them."""

import sys
import unittest

sys.dont_write_bytecode = True
import rerun_stalled  # noqa: E402

TIMED_OUT = "The job has exceeded the maximum execution time of 30m0s"
CANCELED = "The operation was canceled."
LOST = (
    "The hosted runner lost communication with the server. Anything in your workflow that "
    "terminates the runner process, starves it for CPU/Memory, or blocks its network access "
    "can cause this error."
)
MAC = "macos-26-intel"


def job(name, conclusion, *messages, label=MAC):
    return {"name": name, "conclusion": conclusion, "labels": [label], "messages": list(messages)}


def run(name="test", attempt=1):
    return {"name": name, "run_attempt": attempt}


PASSED = job("rust (ubuntu-latest)", "success", label="ubuntu-latest")
SKIPPED = job("commits", "skipped", label="ubuntu-latest")
GATE = job("CI Pass", "failure", "Process completed with exit code 1.", label="ubuntu-latest")


class Decide(unittest.TestCase):
    def reruns(self, run, jobs, newer=()):
        return rerun_stalled.decide(run, jobs, list(newer))[0]

    def test_a_job_whose_runner_froze_is_rerun(self):
        # Run 52702782334, on main: edge was not published.
        self.assertTrue(self.reruns(run(), [PASSED, SKIPPED, job("desktop (macos-26-intel)", "cancelled", TIMED_OUT)]))

    def test_the_gate_failing_with_the_stalled_job_does_not_stop_it(self):
        # Run 52390480888: the Rust job is one CI Pass needs.
        self.assertTrue(self.reruns(run(), [PASSED, job("rust (macos-26-intel)", "cancelled", TIMED_OUT), GATE]))

    def test_a_lost_runner_is_rerun(self):
        # Run 52671921683, edge's build.
        self.assertTrue(
            self.reruns(run("edge"), [job("build / build (aarch64-apple-darwin, macos-26-intel)", "failure", LOST)])
        )

    def test_a_release_is_rerun_with_newer_pushes_on_main(self):
        # Run 51841933094, v0.6.0: every later push starts a run of release-please.
        lost = job("release / desktop / bundle (macos-26-intel, aarch64-apple-darwin)", "failure", LOST)
        self.assertTrue(self.reruns(run("release-please"), [lost], newer=[{"conclusion": "success"}]))

    def test_a_job_that_was_only_slow_is_not(self):
        # Run 51650884458: the runner was alive and stopped the job itself.
        self.assertFalse(self.reruns(run(), [job("rust (macos-26-intel)", "cancelled", TIMED_OUT, CANCELED), GATE]))

    def test_a_job_that_was_cancelled_is_not(self):
        superseded = "Canceling since a higher priority waiting request for test-test-refs/pull/568/merge exists"
        self.assertFalse(self.reruns(run(), [job("desktop (macos-26-intel)", "cancelled", superseded)]))

    def test_a_real_failure_beside_the_stall_is_left_to_be_seen(self):
        failed = job("rust (ubuntu-latest)", "failure", "Process completed with exit code 101.", label="ubuntu-latest")
        stalled = job("desktop (macos-26-intel)", "cancelled", TIMED_OUT)
        self.assertFalse(self.reruns(run(), [failed, stalled, GATE]))

    def test_it_gives_up_after_two_reruns(self):
        stalled = [job("rust (macos-26-intel)", "cancelled", TIMED_OUT)]
        self.assertTrue(self.reruns(run(attempt=2), stalled))
        self.assertFalse(self.reruns(run(attempt=3), stalled))

    def test_a_newer_run_is_left_alone(self):
        # A rerun joins the run's concurrency group, where it would push out a waiting
        # run, and an older edge build would replace a newer one.
        for name in ("test", "edge"):
            stalled = [job("a (macos-26-intel)", "cancelled", TIMED_OUT)]
            self.assertFalse(self.reruns(run(name), stalled, newer=[{"conclusion": None}]))
            self.assertTrue(self.reruns(run(name), stalled, newer=[{"conclusion": "skipped"}]))


if __name__ == "__main__":
    unittest.main()
