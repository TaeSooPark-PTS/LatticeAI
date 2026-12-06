import argparse
import json
from pathlib import Path

if __package__:
    from .benchmark_mlx_kv import validate_metrics
    from .compare_gguf_kv import compare, digest, expected_cases, index_samples
else:
    from benchmark_mlx_kv import validate_metrics
    from compare_gguf_kv import compare, digest, expected_cases, index_samples


def load_cell(path):
    with path.open(encoding="utf-8") as stream:
        header = json.loads(stream.readline())
        count = len(expected_cases())
        if (
            header["count"] != count
            or header["seed"] != 42
            or header["max_tokens"] != 128
        ):
            raise ValueError("unexpected MLX fixture count or generation settings")
        precision = header["precision"]
        if precision not in {"f16", "q8", "q4"}:
            raise ValueError("unknown MLX KV precision")
        identity = {
            "engine": "mlx",
            "model_digest": digest(header["model_sha256"]),
            "model_bytes": header["model_bytes"],
            "hardware": digest(header["hardware"]["fingerprint"], "sha256:"),
            "feed_sha256": digest(header["feed_sha256"]),
            "runner_sha256": digest(header["runner_sha256"]),
            "seed": header["seed"],
            "max_tokens": header["max_tokens"],
        }
        for key in ("mlx", "mlx_lm", "transformers"):
            if not isinstance(header[key], str) or not header[key].strip():
                raise ValueError(f"missing {key} version")
            identity[key] = header[key]
        steps = []
        peak = 0
        for index in range(count):
            line = stream.readline()
            if not line:
                raise ValueError(
                    f"incomplete report after {index} of {count} measurements"
                )
            row = json.loads(line)
            validate_metrics(row, precision)
            layers = row["cache_layers"]
            if set(layers) - {precision, "ArraysCache"} or any(
                type(n) is not int or n <= 0 for n in layers.values()
            ):
                raise ValueError("unknown or empty cache layer")
            topology = {
                "kv_layers": layers[precision],
                "array_layers": layers.get("ArraysCache", 0),
            }
            if identity.setdefault("cache_layout", topology) != topology:
                raise ValueError("cache layer counts changed between cases")
            peak = max(peak, row["mlx_peak_bytes"])
            score = row["score"]
            name = {"needle-16k": "needle-16384", "needle-32k": "needle-32768"}.get(
                row["workload"], row["workload"]
            )
            key = (name, row["repetition"], score["case_id"])
            score = dict(score, prompt_sha256=digest(row["case_sha256"]))
            steps.append((key, row["prompt_tokens"], score))
        if (
            json.loads(stream.readline()) != {"completed": count}
            or stream.read().strip()
        ):
            raise ValueError("expected exactly one completion footer")
    return (identity, (precision, precision), index_samples(steps)), peak


def main():
    parser = argparse.ArgumentParser(
        description="Compare two completed MLX KV quality reports."
    )
    parser.add_argument("f16", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    try:
        baseline, base_peak = load_cell(args.f16)
        candidate, candidate_peak = load_cell(args.candidate)
        result = compare(baseline, candidate)
    except (KeyError, ValueError, TypeError, OSError) as error:
        parser.exit(2, f"incomparable KV measurements: {error}\n")
    result["mlx_peak_bytes"] = {"baseline": base_peak, "candidate": candidate_peak}
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return int(bool(result["regressions"]) or not result["all_needles_passed"])


if __name__ == "__main__":
    raise SystemExit(main())
