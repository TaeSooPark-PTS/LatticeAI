import argparse
import json
import os
import subprocess
from collections import Counter
from importlib.metadata import version
from pathlib import Path


def cache_layout(cache, precision, mx):
    from mlx_lm.models.cache import KVCache, QuantizedKVCache

    layout = Counter()
    matched = 0
    for layer in cache:
        if isinstance(layer, QuantizedKVCache):
            kind = f"q{layer.bits}"
            if layer.group_size != 64 or layer.offset == 0:
                raise ValueError("unexpected quantized cache shape")
        elif isinstance(layer, KVCache):
            if layer.offset == 0 or any(
                tensor.dtype != mx.float16 for tensor in (layer.keys, layer.values)
            ):
                raise ValueError("expected allocated float16 keys and values")
            kind = "f16"
        else:
            layout[type(layer).__name__] += 1
            continue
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
    }
    return reply, metrics


def record(stream, row):
    print(json.dumps(row, ensure_ascii=False), file=stream, flush=True)


def run(args, feed, report):
    import mlx.core as mx
    from mlx_lm import load

    def receive():
        line = feed.stdout.readline()
        if not line:
            raise ValueError("quality feed exited before completing the protocol")
        return json.loads(line)

    header = receive()
    if header["model_sha256"] != args.sha256:
        raise ValueError("unexpected snapshot digest")
    record(
        report,
        dict(
            header,
            model=str(args.model),
            precision=args.precision,
            mlx=version("mlx"),
            mlx_lm=version("mlx-lm"),
        ),
    )
    model, tokenizer = load(
        str(args.model), tokenizer_config={"trust_remote_code": False}
    )
    model.set_dtype(mx.float16, predicate=lambda dtype: dtype == mx.bfloat16)
    for _ in range(header["count"]):
        case = receive()
        reply, metrics = measure_case(model, tokenizer, case, header, args.precision)
        record(feed.stdin, reply)
        score = receive()["score"]
        if score["case_id"] != case["case_id"]:
            raise ValueError("out-of-sequence score")
        record(
            report,
            dict(
                metrics,
                score=score,
                workload=case["workload"],
                repetition=case["repetition"],
            ),
        )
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
