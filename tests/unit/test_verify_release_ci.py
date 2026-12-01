import subprocess

import pytest

from scripts import verify_release_ci as gate

SHA = "1" * 40
HEAD = "2" * 40
BASE = "3" * 40
TREE = "4" * 40
PR = {
    "number": 9,
    "head": {"sha": HEAD, "ref": "feature", "repo": {"id": 7}},
    "base": {"ref": "main", "repo": {"id": 42}},
}
CANDIDATE = {
    "id": 101,
    "event": "pull_request",
    "head_sha": HEAD,
    "head_branch": "feature",
    "head_repository": {"id": 7},
    "pull_requests": [{"number": 9, "base": PR["base"]}],
    "status": "completed",
    "conclusion": "success",
}


@pytest.mark.parametrize(
    "key,value",
    [
        ("head_sha", SHA),
        ("event", "push"),
        ("head_repository", {"id": 8}),
        ("head_branch", "other"),
        ("pull_requests", [{"number": 10}]),
    ],
)
def test_does_not_trust_an_unrelated_workflow_run(key, value):
    assert gate.matches_pr_run(CANDIDATE, PR)
    assert not gate.matches_pr_run({**CANDIDATE, key: value}, PR)


def test_fork_run_without_pull_request_metadata_must_still_match_head_repo():
    candidate = {**CANDIDATE, "pull_requests": []}
    assert gate.matches_pr_run(candidate, PR)
    assert not gate.matches_pr_run({**candidate, "head_repository": {"id": 8}}, PR)


@pytest.mark.parametrize(
    "problem", [None, "missing", "skipped", "failure", "duplicate"]
)
def test_requires_all_checks_green(monkeypatch, problem):
    jobs = [{"name": name, "conclusion": "success"} for name in sorted(gate.CHECKS)]
    if problem == "missing":
        jobs.pop()
    elif problem == "duplicate":
        jobs.append(jobs[0])
    elif problem:
        jobs[-1]["conclusion"] = problem
    monkeypatch.setattr(gate, "api", lambda *_: {"jobs": jobs})
    assert gate.green("test/repo", CANDIDATE) is (problem is None)


@pytest.mark.parametrize("problem", [None, "wrong_head", "behind", "different_tree"])
def test_squash_requires_the_up_to_date_pr_tree(monkeypatch, problem):
    def git(*args):
        if args[:2] == ("git", "fetch"):
            return ""
        if args[1] == "merge-base":
            assert args[2:] == ("--is-ancestor", BASE, HEAD)
            if problem == "behind":
                raise subprocess.CalledProcessError(1, args)
            return ""
        objects = {
            "FETCH_HEAD": SHA if problem == "wrong_head" else HEAD,
            f"{SHA}^1": BASE,
            f"{HEAD}^{{tree}}": TREE,
            f"{SHA}^{{tree}}": SHA if problem == "different_tree" else TREE,
        }
        return objects[args[-1]]

    monkeypatch.setattr(gate, "run", git)
    if problem is None:
        gate.require_identical_pr_tree(SHA, PR)
    else:
        with pytest.raises((ValueError, subprocess.CalledProcessError)):
            gate.require_identical_pr_tree(SHA, PR)


def test_auto_release_requires_a_pr_even_if_manual_ci_is_green(monkeypatch):
    monkeypatch.setattr(gate, "require_main_commit", lambda _: None)
    monkeypatch.setattr(gate, "merged_pr", lambda *_: None)
    monkeypatch.setattr(
        gate,
        "candidate_runs",
        lambda *_: [{**CANDIDATE, "head_branch": "main"}],
    )
    monkeypatch.setattr(gate, "green", lambda *_: True)
    with pytest.raises(ValueError, match="no merged main PR"):
        gate.verify("test/repo", SHA, allow_manual=False)
    assert "exact main commit" in gate.verify("test/repo", SHA, allow_manual=True)
