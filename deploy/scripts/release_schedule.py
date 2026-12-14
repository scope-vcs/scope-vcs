import argparse
import json
import os
import subprocess
from datetime import datetime, timezone
from urllib.parse import urlencode
from zoneinfo import ZoneInfo

REPOSITORY = "scope-vcs/scope-vcs"
CHICAGO = ZoneInfo("America/Chicago")


def window_start(now):
    local = now.astimezone(CHICAGO)
    if local.weekday() >= 5 or local.hour < 10:
        return None
    hour = 16 if local.hour >= 16 else 10
    return local.replace(hour=hour, minute=0, second=0, microsecond=0)


def release_due(now, current_number=None):
    start = window_start(now)
    if start is None:
        print("Outside weekday release hours.")
        return False

    since = start.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    query = urlencode({"branch": "main", "created": f">={since}", "per_page": 100})
    path = f"repos/{REPOSITORY}/actions/workflows/release.yml/runs?{query}"
    runs = json.loads(subprocess.check_output(["gh", "api", path]))["workflow_runs"]
    if current_number is not None and not any(run["run_number"] == current_number for run in runs):
        raise RuntimeError("Scheduled run is missing from the current release window")
    for run in runs:
        if current_number is not None and run["run_number"] >= current_number:
            continue
        if run["conclusion"] != "cancelled":
            print(f"Release already started for {start.isoformat()}: {run['html_url']}")
            return False
    print(f"No release for {start.isoformat()}.")
    return True


def main():
    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--dispatch", action="store_true")
    mode.add_argument("--check-schedule", action="store_true")
    args = parser.parse_args()
    now = datetime.now(timezone.utc)
    if args.dispatch:
        if release_due(now):
            workflow = subprocess.check_output([
                "gh", "workflow", "view", "release.yml", "--repo", REPOSITORY,
                "--ref", "main", "--yaml",
            ], text=True)
            inputs = ["-f", "scheduled=true"] if "      scheduled:" in workflow else []
            subprocess.run([
                "gh", "workflow", "run", "release.yml", "--repo", REPOSITORY,
                "--ref", "main", "-f", "scope=changed", *inputs,
            ], check=True)
    else:
        due = release_due(now, int(os.environ["GITHUB_RUN_NUMBER"]))
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print(f"due={str(due).lower()}", file=output)


if __name__ == "__main__":
    main()
