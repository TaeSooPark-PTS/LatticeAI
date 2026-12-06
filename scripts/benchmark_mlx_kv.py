import argparse
import hashlib
import json
import math
import os
import subprocess
from collections import Counter
from datetime import datetime, timezone
from importlib.metadata import version
from pathlib import Path


def cache_layout(cache, precision, mx):
    from mlx_lm.models.cache import (
        ArraysCache,
        CacheList,
        KVCache,
        QuantizedKVCache,
        RotatingKVCache,
    )

    layout = Counter()
    matched = 0
    pending = list(cache)
    while pending:
        layer = pending.pop()
        if isinstance(layer, CacheList):
            pending.extend(layer.caches)
            continue
        if isinstance(layer, QuantizedKVCache):
            kind = f"q{layer.bits}"
            if (
                layer.group_size != 64
                or layer.offset == 0
                or any(tensor is None for tensor in (layer.keys, layer.values))
            ):
                raise ValueError("unexpected quantized cache shape")
        elif isinstance(layer, (KVCache, RotatingKVCache)):
            if layer.offset == 0 or any(
                tensor is None or tensor.dtype != mx.float16
                for tensor in (layer.keys, layer.values)
            ):
                raise ValueError("expected allocated float16 keys and values")
            kind = "f16"
        elif isinstance(layer, ArraysCache):
            layout[type(layer).__name__] += 1
            continue
        else:
            raise ValueError(f"unsupported cache class: {type(layer).__name__}")
        if kind != precision:
            raise ValueError(f"measured cache {kind}, requested {precision}")
        layout[kind] += 1
        matched += 1
    if not matched:
        raise ValueError("no active KV layers could be verified")
    return layout


def measure_case(model, tokenizer, case, header, precision):
    import mlx.core as mx
    from mlx_lm import stream_generate
    from mlx_lm.models.cache import make_prompt_cache
    from mlx_lm.sample_utils import make_sampler

    mx.random.seed(header["seed"])
    prompt = tokenizer.apply_chat_template(
        case["messages"],
        tokenize=True,
        add_generation_prompt=True,
        enable_thinking=False,
    )
    cache = make_prompt_cache(model)
    mx.reset_peak_memory()
    text = []
    last = None
    for last in stream_generate(
        model,
        tokenizer,
        prompt=prompt,
        prompt_cache=cache,
        max_tokens=header["max_tokens"],
        sampler=make_sampler(temp=0),
        kv_bits={"f16": None, "q8": 8, "q4": 4}[precision],
        kv_group_size=64,
        quantized_kv_start=0,
        prefill_step_size=512,
    ):
        text.append(last.text)
    if last is None or last.finish_reason is None or last.prompt_tokens != len(prompt):
        raise ValueError("incomplete MLX generation metrics")
    reply = {
        "case_id": case["case_id"],
        "text": "".join(text),
        "prompt_tokens": last.prompt_tokens,
        "finish": last.finish_reason,
    }
    metrics = {
        "prompt_tokens": last.prompt_tokens,
        "completion_tokens": last.generation_tokens,
        "finish": last.finish_reason,
        "cache_layers": cache_layout(cache, precision, mx),
        "mlx_peak_bytes": mx.get_peak_memory(),
        "prefill_tps": last.prompt_tps,
        "decode_tps": last.generation_tps,
    }
    return reply, metrics


def record(stream, row):
    print(json.dumps(row, ensure_ascii=False), file=stream, flush=True)


def measure_cases(model_dir, precision):
    import mlx.core as mx
    from mlx_lm import load

    model, tokenizer = load(
        str(model_dir), tokenizer_config={"trust_remote_code": False}
    )
    model.set_dtype(mx.float16, predicate=lambda dtype: dtype == mx.bfloat16)
    return lambda case, header: measure_case(model, tokenizer, case, header, precision)


def file_digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def previous_rows(path, header):
    if path is None:
        return [], None
    content = path.read_bytes()
    complete_lines = content.split(b"\n")[:-1]
    if not complete_lines:
        raise ValueError("missing checkpoint header")
    saved = json.loads(complete_lines[0])
    fields = (
        "model_sha256",
        "model_bytes",
        "precision",
        "mlx",
        "mlx_lm",
        "transformers",
        "runner_sha256",
        "feed_sha256",
        "count",
        "seed",
        "max_tokens",
    )
    if any(saved.get(key) != header[key] for key in fields) or (
        saved["hardware"]["fingerprint"] != header["hardware"]["fingerprint"]
    ):
        raise ValueError("checkpoint and run conditions differ")
    rows = [json.loads(line) for line in complete_lines[1:]]
    if len(rows) > header["count"] or any("score" not in row for row in rows):
        raise ValueError("expected an unfinished quality report")
    return rows, hashlib.sha256(content).hexdigest()


def validate_metrics(row, precision):
    for key in ("mlx_peak_bytes", "prompt_tokens", "completion_tokens"):
        if type(row[key]) is not int or row[key] <= 0:
            raise ValueError(f"invalid {key}")
    for key in ("prefill_tps", "decode_tps"):
        if not math.isfinite(row[key]) or row[key] <= 0:
            raise ValueError(f"invalid {key}")
    layers = row["cache_layers"]
    if layers.get(precision, 0) <= 0 or any(
        kind in layers and kind != precision for kind in ("f16", "q8", "q4")
    ):
        raise ValueError("invalid measured KV precision")


def run(args, feed, report):
    def receive():
        line = feed.stdout.readline()
        if not line:
            raise ValueError("quality feed exited before completing the protocol")
        return json.loads(line)

    header = receive()
    if header["model_sha256"] != args.sha256:
        raise ValueError("unexpected snapshot digest")
    header = dict(
        header,
        model=str(args.model),
        precision=args.precision,
        mlx=version("mlx"),
        mlx_lm=version("mlx-lm"),
        transformers=version("transformers"),
        runner_sha256=file_digest(Path(__file__)),
        feed_sha256=file_digest(args.perf_bench),
        started_at=datetime.now(timezone.utc).isoformat(),
    )
    previous, source_hash = previous_rows(args.resume_from, header)
    if source_hash:
        header["resumed_from_sha256"] = source_hash
    record(report, header)
    measure = None
    for index in range(header["count"]):
        case = receive()
        case_hash = hashlib.sha256(
            json.dumps(case, sort_keys=True, ensure_ascii=False).encode()
        ).hexdigest()
        if index < len(previous):
            row = previous[index]
            if row["case_sha256"] != case_hash or (
                row["workload"],
                row["repetition"],
                row["score"]["case_id"],
            ) != (case["workload"], case["repetition"], case["case_id"]):
                raise ValueError("checkpoint does not match quality fixture")
            reply = dict(
                case_id=case["case_id"],
                text=row["score"]["reply"],
                prompt_tokens=row["prompt_tokens"],
                finish=row["finish"],
            )
        else:
            if measure is None:
                measure = measure_cases(args.model, args.precision)
            reply, metrics = measure(case, header)
            row = dict(
                metrics,
                case_sha256=case_hash,
                workload=case["workload"],
                repetition=case["repetition"],
                measured_at=datetime.now(timezone.utc).isoformat(),
            )
        validate_metrics(row, args.precision)
        record(feed.stdin, reply)
        score = receive()["score"]
        if score["case_id"] != case["case_id"]:
            raise ValueError("out-of-sequence score")
        if index < len(previous) and row["score"] != score:
            raise ValueError("checkpoint score differs from the current scorer")
        record(report, dict(row, score=score))
    footer = receive()
    if footer.get("completed") != header["count"] or feed.wait() != 0:
        raise ValueError("incomplete quality run")
    record(report, footer)


def main():
    parser = argparse.ArgumentParser(
        description="Measure verified MLX KV precision on the perf_bench quality fixtures."
    )
    parser.add_argument("--perf-bench", type=Path, required=True)
    parser.add_argument("--model", type=Path, required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--precision", choices=["f16", "q8", "q4"], required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--resume-from", type=Path)
    args = parser.parse_args()
    os.environ.update(HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1")
    command = [
        str(args.perf_bench.resolve()),
        "quality-feed",
        str(args.model.resolve()),
        args.sha256,
    ]
    with (
        args.output.open("x", encoding="utf-8") as report,
        subprocess.Popen(
            command,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            encoding="utf-8",
        ) as feed,
    ):
        try:
            run(args, feed, report)
        finally:
            if feed.poll() is None:
                feed.terminate()


if __name__ == "__main__":
    main()
