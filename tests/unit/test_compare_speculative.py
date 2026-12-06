import importlib.util
import json
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "compare_speculative", ROOT / "scripts" / "compare_speculative.py"
)
spec = importlib.util.module_from_spec(SPEC)
sys.modules["compare_speculative"] = spec
SPEC.loader.exec_module(spec)

SHA = "a" * 64
BASE_ARGS = ["-m", "/models/9b.gguf", "--port", "4000", "-c", "8192", "-fa", "on"]


def step(index, output, decode_ms, drafted=None, accepted=None, prompt="p"):
    value = {
        "step": index,
        "prompt_sha256": prompt * 64 if prompt else None,
        "decode_tokens": 101,
        "decode_ms": decode_ms,
        "total_ms": decode_ms + 50.0,
        "output_sha256": output,
    }
    if drafted is not None:
        value["draft_tokens"] = drafted
        value["draft_accepted"] = accepted
    return value


def report(path, args, steps, temperature=0, error=None):
    data = {
        "schema": "lattice.perf.v1",
        "engine": {
            "kind": "llama-server",
            "spawned": True,
            "binary_sha256": SHA,
            "args": args,
        },
        "model": {"digest": "sha256:" + SHA},
        "hardware": {"fingerprint": "sha256:" + SHA},
        "conditions": {
            "repetitions": 1,
            "temperature": temperature,
            "seed": 42,
            "max_tokens": 256,
            "ballast_bytes": 0,
            "notes": ["anything"],
        },
        "workloads": [
            {
                "name": "spec-code",
                "runs": [{"repetition": 0, "error": error, "steps": steps}],
            }
        ],
    }
    path.write_text(json.dumps(data), encoding="utf-8")
    return path


def baseline(tmp_path):
    return report(
        tmp_path / "base.json",
        BASE_ARGS,
        [step(0, "1" * 64, 5000.0), step(1, "2" * 64, 5000.0)],
    )


def test_lossless_faster_candidate_is_enabled(tmp_path):
    candidate = report(
        tmp_path / "spec.json",
        ["--spec-type", "ngram-mod"] + BASE_ARGS[:3] + ["4001"] + BASE_ARGS[4:],
        [step(0, "1" * 64, 2500.0, 80, 60), step(1, "2" * 64, 2000.0, 100, 90)],
    )
    result = spec.compare(spec.load(baseline(tmp_path)), spec.load(candidate))
    row = result["workloads"]["spec-code"]
    assert row["identity_rate"] == 1.0
    assert row["decode_speedup"] == pytest.approx(((40.4 + 50.5) / 2) / 20.2)
    assert row["draft_acceptance"] == pytest.approx((0.75 + 0.9) / 2)
    assert row["enable"] is True
    assert result["enable_for"] == ["spec-code"]
    assert result["speculative"] == ["--spec-type", "ngram-mod"]


def test_slow_or_divergent_candidate_is_reported_not_enabled(tmp_path):
    candidate = report(
        tmp_path / "spec.json",
        BASE_ARGS
        + ["--spec-draft-model", "/elsewhere/draft.gguf", "--spec-draft-n-max", "16"],
        [step(0, "1" * 64, 4800.0, 50, 10), step(1, "3" * 64, 4900.0, 50, 5)],
    )
    result = spec.compare(spec.load(baseline(tmp_path)), spec.load(candidate))
    row = result["workloads"]["spec-code"]
    assert row["identical_outputs"] == 1
    assert row["diverged"] == [{"repetition": 0, "step": 1}]
    assert row["enable"] is False
    assert result["enable_for"] == []
    assert result["speculative"][1] == "draft.gguf"


def test_different_launch_or_conditions_are_incomparable(tmp_path):
    reference = spec.load(baseline(tmp_path))
    other_ctx = report(
        tmp_path / "ctx.json",
        [
            "--spec-type",
            "ngram-simple",
            "-m",
            "x",
            "--port",
            "1",
            "-c",
            "4096",
            "-fa",
            "on",
        ],
        [step(0, "1" * 64, 1000.0)],
    )
    with pytest.raises(ValueError, match="differ"):
        spec.compare(reference, spec.load(other_ctx))
    with pytest.raises(ValueError, match="no speculative"):
        spec.compare(reference, reference)
    with pytest.raises(ValueError, match="baseline"):
        candidate = report(
            tmp_path / "spec.json",
            ["--spec-type", "ngram-mod"] + BASE_ARGS,
            [step(0, "1" * 64, 1000.0)],
        )
        loaded = spec.load(candidate)
        spec.compare(loaded, loaded)


def test_unusable_reports_are_rejected(tmp_path):
    with pytest.raises(ValueError, match="greedy"):
        spec.load(
            report(
                tmp_path / "t.json",
                BASE_ARGS,
                [step(0, "1" * 64, 1.0)],
                temperature=0.7,
            )
        )
    with pytest.raises(ValueError, match="no successful"):
        spec.load(
            report(
                tmp_path / "e.json", BASE_ARGS, [step(0, "1" * 64, 1.0)], error="boom"
            )
        )
    missing = step(0, "1" * 64, 1.0)
    missing.pop("output_sha256")
    with pytest.raises(ValueError, match="output digest"):
        spec.load(report(tmp_path / "m.json", BASE_ARGS, [missing]))
    with pytest.raises(ValueError, match="missing value"):
        spec.split_args(["--spec-type"])


def test_rates_ignore_impossible_counters():
    assert spec.decode_tps({"decode_tokens": 1, "decode_ms": 10.0}) is None
    assert spec.acceptance({"draft_tokens": 4, "draft_accepted": 5}) is None
    assert spec.acceptance({"draft_tokens": 0, "draft_accepted": 0}) is None
    assert spec.median([None, None]) is None


def test_cli_prints_one_result_per_candidate(tmp_path, capsys, monkeypatch):
    base = baseline(tmp_path)
    candidate = report(
        tmp_path / "spec.json",
        ["--spec-type", "ngram-simple"] + BASE_ARGS,
        [step(0, "1" * 64, 2000.0, 10, 9), step(1, "2" * 64, 2000.0, 10, 9)],
    )
    monkeypatch.setattr(sys, "argv", ["compare", str(base), str(candidate)])
    assert spec.main() == 0
    printed = json.loads(capsys.readouterr().out)
    assert printed[0]["enable_for"] == ["spec-code"]
    monkeypatch.setattr(sys, "argv", ["compare", str(base), str(base)])
    with pytest.raises(SystemExit) as exit_info:
        spec.main()
    assert exit_info.value.code == 2


def test_identity_is_judged_only_on_identical_prompts(tmp_path):
    candidate = report(
        tmp_path / "spec.json",
        ["--spec-type", "ngram-mod"] + BASE_ARGS,
        [
            step(0, "9" * 64, 2500.0, 10, 5, prompt="q"),
            step(1, "2" * 64, 2500.0, 10, 5),
        ],
    )
    row = spec.compare(spec.load(baseline(tmp_path)), spec.load(candidate))[
        "workloads"
    ]["spec-code"]
    assert (row["pairs"], row["same_prompt_pairs"], row["cascaded_pairs"]) == (2, 1, 1)
    assert row["identity_rate"] == 1.0
    assert row["diverged"] == []
    unhashed = report(
        tmp_path / "old.json",
        ["--spec-type", "ngram-mod"] + BASE_ARGS,
        [
            step(0, "1" * 64, 2500.0, prompt=None),
            step(1, "2" * 64, 2500.0, prompt=None),
        ],
    )
    row = spec.compare(spec.load(baseline(tmp_path)), spec.load(unhashed))["workloads"][
        "spec-code"
    ]
    assert row["identity_rate"] is None
    assert row["cascaded_pairs"] == 2
