#!/usr/bin/env python3
from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path
from typing import Any, Dict, Iterator, Optional, Tuple

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_BASELINE = ROOT / "rust" / "lattice-bench" / "baselines"
DEFAULT_SUMMARIES = ROOT / "rust" / "target" / "gungraun"
SCHEMA = "lattice.instruction-baseline.v1"


def summary_files(root: Path) -> Iterator[Path]:
    yield from sorted(root.rglob("summary.json"))


def find_ir(node: Any) -> Optional[int]:
    if isinstance(node, dict):
        for key, value in node.items():
            if key == "Ir" and isinstance(value, dict):
                current = value.get("metrics", value)
                number = first_number(current)
                if number is not None:
                    return number
            found = find_ir(value)
            if found is not None:
                return found
    elif isinstance(node, list):
        for item in node:
            found = find_ir(item)
            if found is not None:
                return found
    return None


def first_number(node: Any) -> Optional[int]:
    if isinstance(node, bool):
        return None
    if isinstance(node, int):
        return node
    if isinstance(node, dict):
        for key in ("Left", "Both", "new", "Int"):
            if key in node:
                return first_number(node[key])
        for value in node.values():
            found = first_number(value)
            if found is not None:
                return found
    if isinstance(node, list) and node:
        return first_number(node[0])
    return None


def benchmark_name(summary: Dict[str, Any], path: Path) -> str:
    module = str(summary.get("module_path") or "")
    ident = str(summary.get("id") or "")
    name = str(summary.get("function_name") or "")
    parts = [part for part in (module, name, ident) if part]
    if not parts:
        return path.parent.name
    if module and name and module.endswith(name):
        parts = [module, ident] if ident else [module]
    return " ".join(parts)


def collect(root: Path) -> Dict[str, int]:
    counts: Dict[str, int] = {}
    for path in summary_files(root):
        summary = json.loads(path.read_text(encoding="utf-8"))
        ir = find_ir(summary.get("profiles", summary))
        if ir is None:
            raise SystemExit(f"{path}: no instruction count in summary")
        counts[benchmark_name(summary, path)] = ir
    if not counts:
        raise SystemExit(f"no gungraun summaries under {root}")
    return counts


def toolchain() -> Tuple[str, str]:
    text = subprocess.run(
        ["rustc", "-vV"], check=True, capture_output=True, text=True
    ).stdout
    fields = dict(line.split(": ", 1) for line in text.splitlines() if ": " in line)
    return text.splitlines()[0].strip(), fields.get("host", "unknown")


def compare(baseline: Dict[str, Any], counts: Dict[str, int], tolerance: float) -> int:
    expected: Dict[str, int] = baseline["benchmarks"]
    failures = 0
    for name in sorted(set(expected) | set(counts)):
        before = expected.get(name)
        after = counts.get(name)
        if before is None or after is None:
            state = "new" if before is None else "missing"
            print(f"{name}: {state}")
            failures += 1
            continue
        delta = (after - before) / before * 100.0 if before else 0.0
        flag = "ok" if abs(delta) <= tolerance else "FAIL"
        failures += flag == "FAIL"
        print(f"{name}: {before} -> {after} ({delta:+.3f}%) {flag}")
    return failures


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--summaries", type=Path, default=DEFAULT_SUMMARIES)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--tolerance", type=float, default=1.0)
    parser.add_argument("--update", action="store_true")
    args = parser.parse_args()
    rustc, host = toolchain()
    baseline_path = args.baseline or DEFAULT_BASELINE / f"{host}.json"
    counts = collect(args.summaries)
    if args.update:
        baseline_path.parent.mkdir(parents=True, exist_ok=True)
        payload = {
            "schema": SCHEMA,
            "rustc": rustc,
            "target": host,
            "tolerance_percent": args.tolerance,
            "benchmarks": dict(sorted(counts.items())),
        }
        baseline_path.write_text(
            json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
        )
        print(f"wrote {baseline_path} ({len(counts)} benchmarks)")
        return 0
    baseline = json.loads(baseline_path.read_text(encoding="utf-8"))
    if baseline.get("schema") != SCHEMA:
        print(f"{baseline_path}: unexpected schema", file=sys.stderr)
        return 2
    if baseline.get("rustc") != rustc:
        print(
            f"baseline was recorded with {baseline.get('rustc')}, this run uses {rustc}; "
            "re-record it with --update after a toolchain change",
            file=sys.stderr,
        )
        return 2
    failures = compare(
        baseline, counts, float(baseline.get("tolerance_percent", args.tolerance))
    )
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
