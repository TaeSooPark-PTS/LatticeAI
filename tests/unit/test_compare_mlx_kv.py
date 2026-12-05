import json

import pytest

from scripts import compare_mlx_kv as mlx


def rows(precision):
    digest = "1" * 64
    cases = mlx.expected_cases()
    yield {
        "count": len(cases),
        "seed": 42,
        "max_tokens": 128,
        "precision": precision,
        "model_sha256": digest,
        "model_bytes": 1000,
        "hardware": {"fingerprint": "sha256:" + digest},
        "feed_sha256": digest,
        "runner_sha256": digest,
        "mlx": "1",
        "mlx_lm": "2",
        "transformers": "3",
    }
    for work, rep, case in sorted(cases):
        is_rag = work == "rag-answers"
        yield {
            "case_sha256": digest,
            "workload": {
                "needle-16384": "needle-16k",
                "needle-32768": "needle-32k",
            }.get(work, work),
            "repetition": rep,
            "prompt_tokens": 32,
            "completion_tokens": 4,
            "mlx_peak_bytes": 100,
            "prefill_tps": 1,
            "decode_tps": 1,
            "cache_layers": {precision: 4, "ArraysCache": 2},
            "score": {
                "case_id": case,
                "reply": "value",
                "complete": True,
                "answer_correct": True,
                "passed": True,
                "context_in_range": None if is_rag else True,
                "citations_correct": True if is_rag else None,
                "evidence_retrieved": True if is_rag else None,
            },
        }
    yield {"completed": len(cases)}


def write(path, measurements):
    path.write_text("".join(json.dumps(row) + "\n" for row in measurements))
    return path


def test_compares_realized_layers_and_all_paired_cases(tmp_path):
    base, peak = mlx.load_cell(write(tmp_path / "f16", rows("f16")))
    measured = list(rows("q8"))
    measured[1]["score"].update(passed=False, answer_correct=False, reply="wrong")
    candidate, other_peak = mlx.load_cell(write(tmp_path / "q8", measured))
    result = mlx.compare(base, candidate)
    assert peak == other_peak == 100
    assert len(result["changed_replies"]) == len(result["regressions"]) == 1
    assert not result["all_needles_passed"]
    for row in measured[1:-1]:
        row["cache_layers"]["q8"] -= 1
    other, _ = mlx.load_cell(write(tmp_path / "different", measured))
    with pytest.raises(ValueError, match="same conditions"):
        mlx.compare(base, other)


@pytest.mark.parametrize(
    "change", ["footer", "missing", "duplicate", "actual", "topology", "extra"]
)
def test_refuses_partial_or_inconsistent_measurements(tmp_path, change):
    measured = list(rows("q8"))
    if change == "footer":
        measured[-1]["completed"] -= 1
    elif change == "missing":
        measured = measured[:-2]
    elif change == "duplicate":
        measured[2] = measured[1]
    elif change == "actual":
        measured[2]["cache_layers"] = {"f16": 4}
    elif change == "topology":
        measured[2]["cache_layers"]["q8"] = 2
    else:
        measured.append(measured[-1])
    with pytest.raises(ValueError):
        mlx.load_cell(write(tmp_path / "bad", measured))
