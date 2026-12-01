import argparse
import json
import os
import re
import subprocess
import sys

CHECKS = frozenset(
    {
        "Build package",
        "Desktop shell (Linux GTK)",
        "Desktop shell (Tauri check & tests)",
        "Docker image build smoke",
        "Frontend, extensions & docs",
        "Integration smoke test",
        "Playwright visual smoke",
        "Rust (Windows workspace tests)",
        "Rust (agent, platform, chat & host)",
        "Rust (lint & core crates)",
        "Test (Python 3.11 on macos-latest)",
        "Test (Python 3.11 on ubuntu-latest)",
        "Test (Python 3.12 on ubuntu-latest)",
        "Test (Python 3.14 on ubuntu-latest)",
    }
)


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def api(*args):
    return json.loads(run("gh", "api", *args))


def valid_sha(value):
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{40}", value) is not None


def matches_pr_run(candidate, pr):
    source = pr["head"]
    if (
        candidate["event"] != "pull_request"
        or candidate["head_sha"] != source["sha"]
        or candidate["head_branch"] != source["ref"]
        or (candidate.get("head_repository") or {}).get("id") != source["repo"]["id"]
    ):
        return False
    associations = candidate.get("pull_requests", [])
    return not associations or any(
        item["number"] == pr["number"]
        and item["base"]["ref"] == "main"
        and item["base"]["repo"]["id"] == pr["base"]["repo"]["id"]
        for item in associations
    )


def green(repo, candidate):
    if candidate["status"] != "completed" or candidate["conclusion"] != "success":
        return False
    jobs = api(
        f"repos/{repo}/actions/runs/{candidate['id']}/jobs?filter=latest&per_page=100"
    )
    reported = {}
    for job in jobs["jobs"]:
        if job["name"] in reported:
            return False
        reported[job["name"]] = job["conclusion"]
    return CHECKS.issubset(reported) and all(
        reported[name] == "success" for name in CHECKS
    )


def candidate_runs(repo, sha, event):
    pages = api(
        "--paginate",
        "--slurp",
        f"repos/{repo}/actions/workflows/ci.yml/runs?head_sha={sha}&event={event}&status=completed&per_page=100",
    )
    return [item for page in pages for item in page["workflow_runs"]]


def merged_pr(repo, sha):
    pages = api(
        "--paginate", "--slurp", f"repos/{repo}/commits/{sha}/pulls?per_page=100"
    )
    for linked in (item for page in pages for item in page):
        if linked["base"]["ref"] != "main" or not linked.get("merged_at"):
            continue
        pr = api(f"repos/{repo}/pulls/{linked['number']}")
        if pr["merged"] and pr["merge_commit_sha"] == sha:
            return pr
    return None


def require_main_commit(sha):
    run(
        "git",
        "fetch",
        "--no-tags",
        "origin",
        "+refs/heads/main:refs/remotes/origin/main",
    )
    if sha not in run("git", "rev-list", "--first-parent", "origin/main").splitlines():
        raise ValueError(f"{sha} is not in the first-parent history of main")


def require_identical_pr_tree(sha, pr):
    head = pr["head"]["sha"]
    if not valid_sha(head):
        raise ValueError("merged PR has no valid head SHA")
    run("git", "fetch", "--no-tags", "origin", f"refs/pull/{pr['number']}/head")
    if run("git", "rev-parse", "FETCH_HEAD") != head:
        raise ValueError("fetched PR head does not match the merged PR")
    base = run("git", "rev-parse", f"{sha}^1")
    run("git", "merge-base", "--is-ancestor", base, head)
    if run("git", "rev-parse", f"{head}^{{tree}}") != run(
        "git", "rev-parse", f"{sha}^{{tree}}"
    ):
        raise ValueError("the release tree differs from the tested up-to-date PR head")


def verify(repo, sha, allow_manual):
    if not valid_sha(sha):
        raise ValueError("invalid release SHA")
    require_main_commit(sha)
    if allow_manual:
        for candidate in candidate_runs(repo, sha, "workflow_dispatch"):
            if candidate["head_branch"] == "main" and green(repo, candidate):
                return f"exact main commit {sha}, CI run {candidate['id']}"
    pr = merged_pr(repo, sha)
    if pr is None or not pr["head"].get("repo"):
        raise ValueError(f"no merged main PR matched release commit {sha}")
    require_identical_pr_tree(sha, pr)
    for candidate in candidate_runs(repo, pr["head"]["sha"], "pull_request"):
        if matches_pr_run(candidate, pr) and green(repo, candidate):
            return (
                f"merged PR #{pr['number']}, identical tree, CI run {candidate['id']}"
            )
    raise ValueError(f"PR #{pr['number']} has no full green CI run on its merged head")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("sha")
    parser.add_argument("--allow-manual", action="store_true")
    args = parser.parse_args()
    try:
        proof = verify(os.environ["GITHUB_REPOSITORY"], args.sha, args.allow_manual)
    except (KeyError, ValueError, subprocess.CalledProcessError) as error:
        print(f"Release CI verification failed: {error}", file=sys.stderr)
        return 1
    print(f"Release CI verified: {proof}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
