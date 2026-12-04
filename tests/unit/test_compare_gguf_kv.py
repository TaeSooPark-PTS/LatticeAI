import importlib.util
import json
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "compare_gguf_kv", ROOT / "scripts" / "compare_gguf_kv.py"
)
kv = importlib.util.module_from_spec(SPEC)
sys.modules["compare_gguf_kv"] = kv
SPEC.loader.exec_module(kv)

SHA = "a" * 64
LOG_NAME = "llama-server-1-2.log"


def score(case_id, passed=True, reply="answer", rag=True):
    value = {
        "case_id": case_id,
        "prompt_sha256": SHA,
        "reply": reply,
        "complete": passed,
        "answer_correct": passed,
        "passed": passed,
        "context_in_range": True,
    }
    value["citations_correct"] = passed if rag else None
    value["evidence_retrieved"] = True if rag else None
    return value


def workloads(fail=None, reply="answer"):
    by_name = {}
    for name, rep, case in sorted(kv.expected_cases()):
        rag = name == "rag-answers"
        passed = (name, rep, case) != fail
        step = {"prompt_tokens": 100, "quality": score(case, passed, reply, rag)}
        work = by_name.setdefault(name, {"name": name, "runs": {}})
        work["runs"].setdefault(rep, {"repetition": rep, "error": None, "steps": []})[
            "steps"
        ].append(step)
    return [
        {"name": w["name"], "runs": list(w["runs"].values())} for w in by_name.values()
    ]


def write_cell(tmp_path, name, k, v, allocated=None, fail=None, reply="answer"):
    cell = tmp_path / name
    (cell / "reports").mkdir(parents=True)
    (cell / "logs").mkdir()
    ak, av = allocated or (k, v)
    (cell / "logs" / LOG_NAME).write_text(
        f"llama_kv_cache: size = 128.00 MiB (16384 cells), K ({ak}): 64.00 MiB, V ({av}): 64.00 MiB\n"
        "srv  llama_server: model loaded\n",
        encoding="utf-8",
    )
    report = {
        "schema": "lattice.perf.v1",
        "tool_version": "1",
        "engine": {
            "kind": "llama-server",
            "spawned": True,
            "binary_sha256": SHA,
            "build": "b1",
            "startup_log": LOG_NAME,
            "args": [
                "-m",
                "model.gguf",
                "--port",
                "9",
                "-ctk",
                k,
                "-ctv",
                v,
                "--verbosity",
                "4",
            ],
        },
        "model": {"digest": "sha256:" + SHA},
        "hardware": {"fingerprint": "sha256:" + SHA},
        "conditions": {"temperature": 0, "repetitions": 3, "notes": name},
        "workloads": workloads(fail, reply),
    }
    path = cell / "reports" / "report.json"
    path.write_text(json.dumps(report), encoding="utf-8")
    return path


def test_identical_quality_has_no_regressions(tmp_path):
    base = kv.load_cell(write_cell(tmp_path, "f16", "f16", "f16"))
    cand = kv.load_cell(write_cell(tmp_path, "q8", "q8_0", "q8_0"))
    result = kv.compare(base, cand)
    assert result["kv"] == {"k": "q8_0", "v": "q8_0"}
    assert result["regressions"] == []
    assert result["changed_replies"] == []
    assert result["all_needles_passed"] is True
    assert (
        result["workloads"]["rag-answers"]["cases"]
        == result["workloads"]["rag-answers"]["candidate_passed"]
    )


def test_a_dropped_gate_and_a_changed_reply_are_reported(tmp_path):
    needle = next(
        key for key in sorted(kv.expected_cases()) if key[0].startswith("needle-")
    )
    base = kv.load_cell(write_cell(tmp_path, "f16", "f16", "f16"))
    cand = kv.load_cell(
        write_cell(tmp_path, "q4", "q4_0", "q4_0", fail=needle, reply="other")
    )
    result = kv.compare(base, cand)
    assert result["all_needles_passed"] is False
    assert len(result["changed_replies"]) == len(kv.expected_cases())
    [loss] = result["regressions"]
    assert (loss["workload"], loss["repetition"], loss["case_id"]) == needle
    assert loss["metrics"] == ["complete", "answer_correct", "passed"]


def test_an_engine_that_allocated_another_precision_is_refused(tmp_path):
    with pytest.raises(ValueError, match="engine allocated"):
        kv.load_cell(
            write_cell(tmp_path, "q8", "q8_0", "q8_0", allocated=("f16", "f16"))
        )


def test_launch_conditions_need_both_precisions_once():
    assert kv.launch_conditions(["-ctk", "q8_0", "-ctv", "f16", "-m", "x"]) == (
        [],
        ("q8_0", "f16"),
    )
    with pytest.raises(ValueError, match="both K and V"):
        kv.launch_conditions(["-ctk", "q8_0"])
    with pytest.raises(ValueError, match="duplicate"):
        kv.launch_conditions(["-ctk", "q8_0", "--cache-type-k", "f16", "-ctv", "f16"])


def test_cells_must_share_conditions_and_use_an_f16_reference(tmp_path):
    base = kv.load_cell(write_cell(tmp_path, "f16", "f16", "f16"))
    cand = kv.load_cell(write_cell(tmp_path, "q8", "q8_0", "q8_0"))
    with pytest.raises(ValueError, match="f16 reference"):
        kv.compare(cand, base)
    other = (dict(cand[0], engine_build="b2"), cand[1], cand[2])
    with pytest.raises(ValueError, match="same conditions"):
        kv.compare(base, other)


def test_incomplete_coverage_is_refused(tmp_path):
    path = write_cell(tmp_path, "f16", "f16", "f16")
    report = json.loads(path.read_text(encoding="utf-8"))
    report["workloads"][0]["runs"][0]["steps"].pop()
    path.write_text(json.dumps(report), encoding="utf-8")
    with pytest.raises(ValueError, match="coverage"):
        kv.load_cell(path)
