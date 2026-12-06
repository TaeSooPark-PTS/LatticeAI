import argparse
import json
import re
import statistics
import sys
from pathlib import Path

SPEC_FLAGS_WITH_VALUE = {
    "--spec-type",
    "--spec-draft-model",
    "--model-draft",
    "-md",
    "--spec-draft-n-max",
    "--spec-draft-n-min",
    "--spec-draft-p-min",
    "--spec-ngram-mod-n-min",
    "--spec-ngram-mod-n-max",
    "--spec-ngram-mod-n-match",
    "--spec-ngram-simple-size-n",
    "--spec-ngram-simple-size-m",
    "--spec-ngram-simple-min-hits",
    "-ngld",
    "--spec-draft-ngl",
    "--gpu-layers-draft",
    "-cd",
    "--spec-draft-ctx-size",
    "--ctx-size-draft",
}
TRANSPORT_FLAGS = {"--port", "-m", "--slot-save-path", "--api-key"}
DEFAULT_MIN_SPEEDUP = 1.1


def digest(value, prefix=""):
    if not isinstance(value, str) or not re.fullmatch(prefix + "[0-9a-f]{64}", value):
        raise ValueError("missing or invalid SHA-256")
    return value


def split_args(args):
    fixed = []
    speculative = []
    items = iter(args)
    for flag in items:
        if flag in TRANSPORT_FLAGS:
            if next(items, None) is None:
                raise ValueError(f"missing value for {flag}")
        elif flag in SPEC_FLAGS_WITH_VALUE:
            value = next(items, None)
            if value is None:
                raise ValueError(f"missing value for {flag}")
            if flag in ("--spec-draft-model", "--model-draft", "-md"):
                value = Path(value).name
            speculative.extend([flag, value])
        else:
            fixed.append(flag)
    return fixed, speculative


def median(values):
    values = [value for value in values if value is not None]
    return statistics.median(values) if values else None


def decode_tps(step):
    tokens = step.get("decode_tokens") or 0
    millis = step.get("decode_ms") or 0
    if tokens <= 1 or millis <= 0:
        return None
    return tokens * 1000.0 / millis


def acceptance(step):
    drafted = step.get("draft_tokens")
    accepted = step.get("draft_accepted")
    if not drafted or accepted is None or accepted > drafted:
        return None
    return accepted / drafted


def load(path):
    report = json.loads(Path(path).read_text(encoding="utf-8"))
    if report.get("schema") != "lattice.perf.v1":
        raise ValueError(f"{path}: not a lattice.perf.v1 report")
    engine = report["engine"]
    if engine.get("kind") != "llama-server" or engine.get("spawned") is not True:
        raise ValueError(f"{path}: expected a managed llama-server run")
    conditions = dict(report["conditions"])
    conditions.pop("notes", None)
    if conditions.get("temperature") != 0:
        raise ValueError(f"{path}: speculative identity needs greedy decoding")
    fixed, speculative = split_args(engine["args"])
    identity = {
        "engine_sha256": digest(engine.get("binary_sha256")),
        "model_digest": digest(report["model"].get("digest"), "sha256:"),
        "hardware": digest(report["hardware"].get("fingerprint"), "sha256:"),
        "conditions": conditions,
        "engine_args": fixed,
    }
    steps = {}
    for workload in report["workloads"]:
        for run in workload["runs"]:
            if run.get("error"):
                continue
            for step in run["steps"]:
                key = (workload["name"], run["repetition"], step["step"])
                if not step.get("output_sha256"):
                    raise ValueError(f"{path}: step {key} has no output digest")
                steps[key] = step
    if not steps:
        raise ValueError(f"{path}: no successful steps")
    return {"identity": identity, "speculative": speculative, "steps": steps}


def compare(baseline, candidate, min_speedup=DEFAULT_MIN_SPEEDUP):
    if baseline["speculative"]:
        raise ValueError("the baseline must run without speculative decoding")
    if not candidate["speculative"]:
        raise ValueError("the candidate enables no speculative decoding")
    if baseline["identity"] != candidate["identity"]:
        raise ValueError(
            "engine, model, hardware, conditions or launch arguments differ"
        )
    shared = sorted(set(baseline["steps"]) & set(candidate["steps"]))
    if not shared:
        raise ValueError("no paired steps")
    workloads = {}
    for key in shared:
        before = baseline["steps"][key]
        after = candidate["steps"][key]
        row = workloads.setdefault(
            key[0],
            {
                "pairs": 0,
                "same_prompt": 0,
                "identical": 0,
                "cascaded": 0,
                "base_tps": [],
                "spec_tps": [],
                "acceptance": [],
                "base_ms": 0.0,
                "spec_ms": 0.0,
                "diverged": [],
            },
        )
        row["pairs"] += 1
        prompt = before.get("prompt_sha256")
        if not prompt or prompt != after.get("prompt_sha256"):
            row["cascaded"] += 1
        elif before["output_sha256"] == after["output_sha256"]:
            row["same_prompt"] += 1
            row["identical"] += 1
        else:
            row["same_prompt"] += 1
            row["diverged"].append({"repetition": key[1], "step": key[2]})
        row["base_tps"].append(decode_tps(before))
        row["spec_tps"].append(decode_tps(after))
        row["acceptance"].append(acceptance(after))
        row["base_ms"] += before["total_ms"]
        row["spec_ms"] += after["total_ms"]
    summary = {}
    for name, row in sorted(workloads.items()):
        base = median(row["base_tps"])
        spec = median(row["spec_tps"])
        speedup = spec / base if base and spec else None
        wall = row["base_ms"] / row["spec_ms"] if row["spec_ms"] > 0 else None
        summary[name] = {
            "pairs": row["pairs"],
            "same_prompt_pairs": row["same_prompt"],
            "cascaded_pairs": row["cascaded"],
            "identical_outputs": row["identical"],
            "identity_rate": row["identical"] / row["same_prompt"]
            if row["same_prompt"]
            else None,
            "diverged": row["diverged"],
            "baseline_decode_tps": base,
            "candidate_decode_tps": spec,
            "decode_speedup": speedup,
            "wall_speedup": wall,
            "draft_acceptance": median(row["acceptance"]),
            "enable": speedup is not None and speedup >= min_speedup,
        }
    return {
        "speculative": candidate["speculative"],
        "min_speedup": min_speedup,
        "conditions": baseline["identity"]["conditions"],
        "workloads": summary,
        "enable_for": [name for name, row in summary.items() if row["enable"]],
    }


def main():
    parser = argparse.ArgumentParser(
        description="Compare a greedy llama-server perf report with speculative decoding against the same run without it."
    )
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path, nargs="+")
    parser.add_argument("--min-speedup", type=float, default=DEFAULT_MIN_SPEEDUP)
    args = parser.parse_args()
    try:
        reference = load(args.baseline)
        results = [
            compare(reference, load(path), args.min_speedup) for path in args.candidate
        ]
    except (KeyError, ValueError, TypeError, OSError) as error:
        parser.exit(2, f"incomparable speculative measurements: {error}\n")
    print(json.dumps(results, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
