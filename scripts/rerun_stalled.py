#!/usr/bin/env python3
"""Rerun a workflow run's failed jobs when all that went wrong is a stalled macOS runner.

    scripts/rerun_stalled.py RUN_ID [--dry-run]

GitHub's Intel macOS runners sometimes freeze, at any step. .github/workflows/
rerun-stalled.yml calls this for each run that didn't pass; by hand, --dry-run says
what it would do. Needs `gh`, and GITHUB_REPOSITORY.
"""

import json
import os
import subprocess
import sys

MAX_RERUNS = 2
# The checks that only repeat what the jobs before them did (ci.yml).
GATE = "CI Pass"
# The workflows where a newer run makes an older one's result moot. A release is
# still needed however many pushes come after it.
SUPERSEDED = ("test", "edge")


def stalled(job):
    """Whether the job's runner stopped answering, by the errors GitHub left on it."""
    if not any("macos" in label for label in job["labels"]):
        return False
    said = " ".join(job["messages"])
    if "lost communication with the server" in said:
        return True
    # A runner that is alive when the time runs out stops the job and says so: that
    # job was slow or hung in our own code. A frozen one says nothing.
    return "exceeded the maximum execution time" in said and "The operation was canceled" not in said


def failed(jobs):
    return [
        job
        for job in jobs
        if job["conclusion"] not in ("success", "skipped", "neutral") and job["name"].split(" / ")[-1] != GATE
    ]


def decide(run, jobs, newer):
    """(whether to rerun, why). `newer` is the later runs of the workflow on the branch."""
    bad = failed(jobs)
    if not any(stalled(job) for job in bad):
        return False, "no job stalled"
    others = [job["name"] for job in bad if not stalled(job)]
    if others:
        return False, f"these failed on their own: {', '.join(others)}"
    if run["run_attempt"] > MAX_RERUNS:
        return False, f"it stalled again after {MAX_RERUNS} reruns"
    # The rerun would join its concurrency group and push out a run waiting there,
    # and an older edge build would replace a newer one.
    if run["name"] in SUPERSEDED and any(other["conclusion"] != "skipped" for other in newer):
        return False, "a newer run has taken its place"
    return True, f"stalled: {', '.join(job['name'] for job in bad)}"


def gh(path, *args):
    result = subprocess.run(["gh", "api", path, *args], check=True, stdout=subprocess.PIPE, text=True)
    return json.loads(result.stdout or "null")


def pages(path, key=None):
    """Every item of a listing; `key` names the list when it's inside an object."""
    out = gh(path, "--paginate", "--slurp")
    return [item for page in out for item in (page[key] if key else page)]


def main(run_id, dry_run):
    repo = f"repos/{os.environ['GITHUB_REPOSITORY']}"
    run = gh(f"{repo}/actions/runs/{run_id}")
    jobs = pages(f"{repo}/actions/runs/{run_id}/jobs?filter=latest&per_page=100", "jobs")
    for job in jobs:
        job["messages"] = []
    for job in failed(jobs):
        notes = pages(f"{repo}/check-runs/{job['id']}/annotations?per_page=100")
        job["messages"] = [note["message"] for note in notes if note["annotation_level"] == "failure"]
    later = gh(
        f"{repo}/actions/workflows/{run['workflow_id']}/runs",
        *("-X", "GET", "-f", f"branch={run['head_branch']}", "-f", f"event={run['event']}"),
        *("-f", f"created=>={run['created_at']}", "-F", "per_page=100"),
    )["workflow_runs"]
    newer = [other for other in later if other["run_number"] > run["run_number"]]

    rerun, why = decide(run, jobs, newer)
    print(f"{'Rerunning' if rerun else 'Not rerunning'} {run['name']} {run_id}, attempt {run['run_attempt']}: {why}")
    if rerun and not dry_run:
        gh(f"{repo}/actions/runs/{run_id}/rerun-failed-jobs", "-X", "POST")


if __name__ == "__main__":
    args = [arg for arg in sys.argv[1:] if arg != "--dry-run"]
    if len(args) != 1:
        sys.exit(__doc__)
    main(args[0], "--dry-run" in sys.argv)
