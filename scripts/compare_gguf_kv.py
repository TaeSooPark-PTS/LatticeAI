import argparse
import json
import re
import sys
from pathlib import Path

DATASET = Path(__file__).resolve().parents[1] / "datasets" / "rag_eval_v1.json"
GATES = ("complete", "answer_correct", "citations_correct", "passed")
KV_FLAGS = {
    "-ctk": "k",
    "--cache-type-k": "k",
    "-ctv": "v",
    "--cache-type-v": "v",
}
ALLOCATION = re.compile(
    r"llama_kv_cache: size = [^\n]*?\), K \((\w+)\):\s*([\d.]+) MiB, "
    r"V \((\w+)\):\s*([\d.]+) MiB"
)


def digest(value, prefix=""):
    if not isinstance(value, str) or not re.fullmatch(prefix + "[0-9a-f]{64}", value):
        raise ValueError("missing or invalid SHA-256")
    return value


def launch_conditions(args):
    kv = {}
    fixed = []
    args = iter(args)
    for flag in args:
        if flag in KV_FLAGS:
            side = KV_FLAGS[flag]
            if side in kv:
                raise ValueError(f"duplicate KV option {flag}")
            kv[side] = next(args, None)
        elif flag in ("--port", "-m"):
            if not next(args, None):
                raise ValueError(f"missing value for {flag}")
        else:
            fixed.append(flag)
    if not kv.get("k") or not kv.get("v"):
        raise ValueError("both K and V precisions must be explicit")
    return fixed, (kv["k"], kv["v"])


def allocated_types(log):
    allocations = set()
    with log.open(encoding="utf-8", errors="replace") as stream:
        for line in stream:
            if "llama_kv_cache: size =" in line:
                match = ALLOCATION.search(line)
                if not match or min(float(match[2]), float(match[4])) <= 0:
                    raise ValueError("unrecognized or empty KV allocation")
                allocations.add((match[1], match[3]))
            if "srv  llama_server: model loaded" in line:
                break
        else:
            raise ValueError("engine log has no model-loaded event")
    if len(allocations) != 1:
        raise ValueError("missing or mixed KV allocations; run with --verbosity 4")
    return allocations.pop()


def expected_cases():
    queries = json.loads(DATASET.read_text(encoding="utf-8"))["queries"]
    categories = {}
    for query in queries:
        categories.setdefault(query["category"], query["id"])
    cases = set()
    for rep, depth in enumerate((10, 50, 90)):
        cases.update(("rag-answers", rep, case) for case in categories.values())
        for size in (16384, 32768):
            cases.add((f"needle-{size}", rep, f"needle-{size}-{depth}pct"))
    return cases


def samples(workloads):
    result = {}
    for work in workloads:
        for run in work["runs"]:
            if run["error"] is not None:
                raise ValueError(f"failed repetition in {work['name']}")
            for step in run["steps"]:
                score = step["quality"]
                key = (work["name"], run["repetition"], score["case_id"])
                if key in result:
                    raise ValueError(f"duplicate sample {key}")
                digest(score["prompt_sha256"])
                if step["prompt_tokens"] <= 0 or not isinstance(score["reply"], str):
                    raise ValueError(f"invalid response for {key}")
                rag = work["name"] == "rag-answers"
                flags = (*GATES[:2], "passed")
                applicable = (
                    ("citations_correct", "evidence_retrieved")
                    if rag
                    else ("context_in_range",)
                )
                if any(type(score[name]) is not bool for name in (*flags, *applicable)):
                    raise ValueError(f"missing quality measurement for {key}")
                if not rag and not score["context_in_range"]:
                    raise ValueError(
                        f"needle prompt outside the token window for {key}"
                    )
                result[key] = (step["prompt_tokens"], score)
    if result.keys() != expected_cases():
        raise ValueError("incomplete or unexpected D4 fixture coverage")
    return result


def load_cell(path):
    report = json.loads(path.read_text(encoding="utf-8"))
    engine = report["engine"]
    if (
        report["schema"] != "lattice.perf.v1"
        or engine["kind"] != "llama-server"
        or engine["spawned"] is not True
    ):
        raise ValueError("expected a managed llama-server perf report")
    conditions = dict(report["conditions"])
    conditions.pop("notes", None)
    if conditions["temperature"] != 0 or conditions["repetitions"] != 3:
        raise ValueError("expected three greedy repetitions")
    fixed, requested = launch_conditions(engine["args"])
    log_name = engine["startup_log"]
    if not re.fullmatch(r"llama-server-\d+-\d+\.log", log_name):
        raise ValueError("invalid engine startup log reference")
    actual = allocated_types(path.parent.parent / "logs" / log_name)
    if actual != requested:
        raise ValueError(f"engine allocated {actual}, requested {requested}")
    identity = {
        "engine_sha256": digest(engine["binary_sha256"]),
        "engine_build": engine["build"],
        "model_digest": digest(report["model"]["digest"], "sha256:"),
        "hardware": digest(report["hardware"]["fingerprint"], "sha256:"),
        "tool_version": report["tool_version"],
        "conditions": conditions,
        "engine_args": fixed,
    }
    return identity, actual, samples(report["workloads"])


def compare(baseline, candidate):
    identity, reference_kv, reference = baseline
    conditions, kv, measured = candidate
    if reference_kv != ("f16", "f16") or kv == reference_kv or conditions != identity:
        raise ValueError(
            "expected an f16 reference and a different KV precision under the same conditions"
        )
    losses = []
    changes = []
    totals = {}
    for key, (tokens, before) in sorted(reference.items()):
        other_tokens, after = measured[key]
        if (
            tokens != other_tokens
            or before["prompt_sha256"] != after["prompt_sha256"]
            or before["evidence_retrieved"] != after["evidence_retrieved"]
        ):
            raise ValueError(f"input or retrieved evidence differs for {key}")
        label = {"workload": key[0], "repetition": key[1], "case_id": key[2]}
        counts = totals.setdefault(
            key[0], {"cases": 0, "baseline_passed": 0, "candidate_passed": 0}
        )
        counts["cases"] += 1
        counts["baseline_passed"] += before["passed"]
        counts["candidate_passed"] += after["passed"]
        if before["reply"] != after["reply"]:
            changes.append(label)
        dropped = [
            name for name in GATES if before[name] is True and after[name] is False
        ]
        if dropped:
            losses.append(dict(label, metrics=dropped))
    needles_passed = all(
        row["candidate_passed"] == row["cases"]
        for name, row in totals.items()
        if name.startswith("needle-")
    )
    return {
        "conditions": identity,
        "kv": {"k": kv[0], "v": kv[1]},
        "workloads": totals,
        "changed_replies": changes,
        "regressions": losses,
        "all_needles_passed": needles_passed,
    }


def main():
    parser = argparse.ArgumentParser(
        description="Compare two GGUF KV quality runs using their startup logs and paired fixture scores."
    )
    parser.add_argument("f16", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    try:
        result = compare(load_cell(args.f16), load_cell(args.candidate))
    except (KeyError, ValueError, TypeError, OSError) as error:
        parser.exit(2, f"incomparable KV measurements: {error}\n")
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return int(bool(result["regressions"]) or not result["all_needles_passed"])


if __name__ == "__main__":
    sys.exit(main())
