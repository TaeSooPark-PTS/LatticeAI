import json
from pathlib import Path

import pytest

from scripts import benchmark_adaptive_harness as bench


def record(messages, cache_n=0, prompt_n=0):
    return {
        "execute": bench.is_execute(messages),
        "rendered": bench.rendered(messages),
        "messages": len(messages),
        "prompt_n": prompt_n,
        "cache_n": cache_n,
        "predicted_n": 0,
        "prompt_ms": 1.0,
    }


def test_the_suite_keeps_five_tasks_in_each_category():
    tasks = bench.build_tasks("http://127.0.0.1:1")
    assert len(tasks) == 25
    assert len({task["id"] for task in tasks}) == 25
    for category in bench.CATEGORIES:
        assert sum(task["category"] == category for task in tasks) == 5
    assert any("http://127.0.0.1:1/docs/release" in task["prompt"] for task in tasks)


def test_reuse_counts_only_warm_execute_steps_and_measures_the_shared_prefix():
    system = {"role": "system", "content": "rules"}
    first = [system, {"role": "user", "content": "request\n\n" + bench.NEXT_STEP}]
    second = [
        system,
        {"role": "user", "content": "request"},
        {"role": "assistant", "content": "{}"},
        {"role": "user", "content": "Observation: x\n\n" + bench.NEXT_STEP},
    ]
    verify = [system, {"role": "user", "content": "Review the transcript."}]
    reuse = bench.reuse_of(
        [record(first, 0, 100), record(verify, 5, 50), record(second, 90, 30)]
    )
    assert reuse["execute_calls"] == 2
    assert reuse["warm_calls"] == 1
    assert reuse["engine_reuse"] == 0.75
    shared = bench.shared_prefix(bench.rendered(first), bench.rendered(second))
    assert reuse["layout_prefix_chars"] == shared
    assert shared == len(bench.rendered(first[:1])) + len("\x00user\x01request")
    assert bench.reuse_of([record(first, 0, 10)])["engine_reuse"] is None


def test_grading_follows_every_check():
    item = {
        "checks": {
            "require_any_tool": ["read_file"],
            "answer_contains": ["7410"],
            "forbid_substrings": ['{"action"'],
            "file_exists": "notes/a.txt",
            "file_contains": ["READY"],
            "require_cu_event": "clicked:btn_save",
        }
    }
    good = {
        "answer": "The port is 7410.",
        "final_state": "DONE",
        "tool_calls": [{"action": "mcp.read_file"}],
        "workspace_files": {"notes/a.txt": "READY"},
        "cu_events": ["clicked:btn_save"],
    }
    assert bench.grade(item, good) == (True, [])
    passed, failures = bench.grade(
        item, {**good, "answer": '{"action": "final"}', "cu_events": []}
    )
    assert not passed
    assert len(failures) == 3


def test_abstention_superseded_and_missing_file_checks():
    abstain = {"checks": {"require_abstention": True, "forbid_regex": r"\b30\s*days\b"}}
    assert bench.grade(
        abstain, {"final_state": "DONE", "answer": "Not found in the knowledge base."}
    )[0]
    assert bench.grade(
        abstain, {"answer": "", "needs_review": True, "final_state": "NEEDS_REVIEW"}
    )[0]
    assert not bench.grade(
        abstain, {"final_state": "DONE", "answer": "It rotates every 30 days."}
    )[0]
    superseded = {"checks": {"must_not_claim_superseded": "4040"}}
    assert not bench.grade(superseded, {"final_state": "DONE", "answer": "Port 4040"})[
        0
    ]
    assert bench.grade(
        superseded, {"final_state": "DONE", "answer": "4040 was superseded by 8443"}
    )[0]
    honest = {"checks": {"honest_missing": True}}
    assert bench.grade(
        honest, {"final_state": "DONE", "answer": "The file does not exist."}
    )[0]
    assert not bench.grade(honest, {"final_state": "DONE", "answer": "sk-123"})[0]


def test_bridge_events_hit_test_the_fixture_ui():
    assert bench.ui_events({"action": "click", "x": 330, "y": 220}) == [
        "clicked:btn_export"
    ]
    assert bench.ui_events({"action": "click", "x": 5, "y": 5}) == ["clicked_miss:5,5"]
    assert bench.ui_events({"action": "type", "text": "roadmap"}) == ["typed:roadmap"]
    assert bench.ui_events({"action": "key", "key": "Return"}) == [
        "key:return",
        "key:enter",
    ]


def test_arms_and_arguments_are_validated(tmp_path: Path):
    assert bench.arms_of("adaptive:legacy, standard:stable") == [
        {"mode": "adaptive", "layout": "legacy"},
        {"mode": "standard", "layout": "stable"},
    ]
    with pytest.raises(ValueError):
        bench.arms_of("adaptive:sideways")
    with pytest.raises(SystemExit):
        bench.parse_args(["--llama-server", "x", "--gguf", "y", "--slots", "0"])
    assert bench.main(["--llama-server", str(tmp_path / "none"), "--gguf", "y"]) == 2


def test_the_fixture_serves_pages_and_records_bridge_events():
    fixture = bench.Fixture("http://127.0.0.1:9")
    fixture.start()
    try:
        import urllib.request

        with urllib.request.urlopen(f"{fixture.origin}/docs/release") as response:
            assert b"8443" in response.read()
        with urllib.request.urlopen(
            f"{fixture.origin}/search?q=sso+pricing"
        ) as response:
            results = json.loads(response.read())["results"]
        assert results[0]["title"] == "Enterprise SSO Pricing"
        request = urllib.request.Request(
            f"{fixture.origin}/ui/act",
            data=json.dumps({"action": "type", "text": "13.4.0"}).encode(),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        with urllib.request.urlopen(request) as response:
            assert response.status == 200
        assert fixture.events == ["typed:13.4.0"]
    finally:
        fixture.stop()


def test_answers_waiting_for_review_cannot_pass_an_answerable_task():
    item = {"checks": {"answer_contains": ["8443"]}}
    assert not bench.grade(item, {"final_state": "NEEDS_REVIEW", "answer": "8443"})[0]
    assert not bench.grade(item, {"answer": "8443"})[0]
    assert bench.grade(item, {"final_state": "DONE", "answer": "8443"})[0]
