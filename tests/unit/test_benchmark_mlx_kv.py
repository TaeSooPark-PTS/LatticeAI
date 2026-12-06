import io
import json
from collections import Counter
from types import SimpleNamespace

import pytest

from scripts import benchmark_mlx_kv as bench


@pytest.fixture
def measurement(tmp_path, monkeypatch):
    feed_binary = tmp_path / "perf_bench"
    feed_binary.write_bytes(b"fixture scorer")
    args = SimpleNamespace(
        model=tmp_path,
        sha256="a" * 64,
        precision="q8",
        perf_bench=feed_binary,
        resume_from=None,
    )
    header = dict(
        model_sha256=args.sha256,
        model_bytes=20,
        count=2,
        seed=42,
        max_tokens=128,
        hardware={"fingerprint": "test-device"},
    )
    frames = [header]
    calls = []
    for i in range(2):
        case = dict(case_id="q1", messages=["same"], repetition=i, workload="rag")
        frames.extend(
            [case, {"score": dict(case_id="q1", reply="answer", passed=True)}]
        )
    frames.append({"completed": 2})

    def measure(case, header):
        calls.append(case["repetition"])
        reply = dict(case_id="q1", text="answer", prompt_tokens=8, finish="stop")
        metrics = dict(
            cache_layers={"q8": 3},
            prompt_tokens=8,
            completion_tokens=1,
            finish="stop",
            mlx_peak_bytes=1024,
            prefill_tps=2,
            decode_tps=4,
        )
        return reply, metrics

    monkeypatch.setattr(bench, "version", lambda _: "0.1")
    monkeypatch.setattr(bench, "measure_cases", lambda *_: measure)

    def run(rows):
        feed = SimpleNamespace(
            stdout=io.StringIO("".join(json.dumps(row) + "\n" for row in frames)),
            stdin=io.StringIO(),
            wait=lambda: 0,
        )
        bench.run(args, feed, rows)
        return [json.loads(row) for row in feed.stdin.getvalue().splitlines()]

    partial = tmp_path / "partial"
    result = io.StringIO()
    run(result)
    lines = result.getvalue().splitlines(keepends=True)
    partial.write_bytes(("".join(lines[:2]) + '{"truncated":').encode())
    calls.clear()
    args.resume_from = partial
    return SimpleNamespace(args=args, run=run, lines=lines, calls=calls, frames=frames)


def test_resume_rescores_completed_cases_and_keeps_original(measurement):
    m = measurement
    original = m.args.resume_from.read_bytes()
    target = io.StringIO()
    replies = m.run(target)
    rows = [json.loads(line) for line in target.getvalue().splitlines()]
    assert len(replies) == 2
    assert m.calls == [1]
    assert rows[1] == json.loads(m.lines[1])
    assert rows[0]["resumed_from_sha256"] == bench.file_digest(m.args.resume_from)
    assert rows[-1] == {"completed": 2}
    assert m.args.resume_from.read_bytes() == original


@pytest.mark.parametrize(
    ("change", "error"),
    [
        ("hardware", "conditions differ"),
        ("precision", "conditions differ"),
        ("feed", "conditions differ"),
        ("messages", "does not match quality fixture"),
        ("score", "differs from the current scorer"),
        ("metrics", "invalid measured KV precision"),
        ("complete", "expected an unfinished"),
    ],
)
def test_resume_refuses_incompatible_evidence(measurement, change, error):
    m = measurement
    if change == "hardware":
        m.frames[0]["hardware"]["fingerprint"] = "other"
    elif change == "precision":
        m.args.precision = "q4"
    elif change == "feed":
        m.args.perf_bench.write_bytes(b"new scorer")
    elif change == "messages":
        m.frames[1]["messages"] = ["changed"]
    elif change == "score":
        m.frames[2]["score"]["passed"] = False
    elif change == "metrics":
        row = dict(json.loads(m.lines[1]), cache_layers={"q4": 2})
        m.args.resume_from.write_text(m.lines[0] + json.dumps(row) + "\n")
    else:
        m.args.resume_from.write_text("".join(m.lines))
    target = io.StringIO()
    with pytest.raises(ValueError, match=error):
        m.run(target)
    assert not m.calls
    assert '"completed"' not in target.getvalue()


def test_precision_checks_nested_and_rotating_layers():
    mx = pytest.importorskip("mlx.core")
    cache = pytest.importorskip("mlx_lm.models.cache")
    keys = mx.ones((1, 1, 2, 64), dtype=mx.float16)
    rotating = cache.RotatingKVCache(max_size=8)
    rotating.update_and_fetch(keys, keys)
    quantized = cache.QuantizedKVCache(bits=8)
    quantized.update_and_fetch(keys, keys)
    layers = [cache.CacheList(quantized, cache.ArraysCache(2))]
    assert bench.cache_layout(layers, "q8", mx) == Counter(q8=1, ArraysCache=1)
    assert bench.cache_layout([rotating], "f16", mx) == Counter(f16=1)
    with pytest.raises(ValueError, match="measured cache f16"):
        bench.cache_layout([quantized, rotating], "q8", mx)
    with pytest.raises(ValueError, match="unsupported cache class"):
        bench.cache_layout([quantized, object()], "q8", mx)
