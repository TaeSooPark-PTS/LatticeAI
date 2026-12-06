import argparse
import itertools
import json
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path
from tempfile import mkdtemp


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Measure MoE inference under RAM ballast."
    )
    parser.add_argument("--bench", type=Path, required=True)
    engine = parser.add_mutually_exclusive_group(required=True)
    engine.add_argument("--llama-server", type=Path)
    engine.add_argument("--mlx-url")
    parser.add_argument("--model-file", type=Path, required=True)
    parser.add_argument("--model-sha256", required=True)
    parser.add_argument("--model-id")
    parser.add_argument("--target-gib", type=int, nargs="+", default=[16, 8])
    parser.add_argument("--cpu-moe-layers", type=int, nargs="+", default=[0, 16, 32])
    parser.add_argument("--max-tokens", type=int, default=64)
    parser.add_argument("--repetitions", type=int, default=3)
    parser.add_argument("--out", type=Path, default=Path("output/perf"))
    args = parser.parse_args()
    if min(args.target_gib) <= 0 or min(args.cpu_moe_layers) < 0:
        parser.error("targets must be positive and layer counts must be nonnegative")
    now = datetime.now(timezone.utc)
    directory = args.out.resolve() / now.date().isoformat()
    directory.mkdir(parents=True, exist_ok=True)
    root = Path(mkdtemp(prefix="moe-", dir=directory))
    cells = []
    matrix = root / "matrix.json"
    for target, layers in itertools.product(
        args.target_gib, args.cpu_moe_layers if args.llama_server else [None]
    ):
        cell_dir = root / f"target-{target}-layers-{layers}"
        command = [
            str(args.bench.resolve()),
            "run",
            "--model-file",
            str(args.model_file.resolve()),
            "--model-sha256",
            args.model_sha256,
            "--target-ram-gib",
            str(target),
            "--workloads",
            "w1,prefill",
            "--max-tokens",
            str(args.max_tokens),
            "--repetitions",
            str(args.repetitions),
            "--out",
            str(cell_dir),
            "--note",
            f"RAM ballast target {target} GiB on physical host. GPU working-set limit unchanged.",
        ]
        if args.model_id:
            command.extend(["--model-id", args.model_id])
        if args.llama_server:
            command.extend(["--llama-server", str(args.llama_server.resolve())])
            for value in [
                "--parallel",
                "1",
                "--n-cpu-moe",
                str(layers),
                "-fa",
                "on",
                "--reasoning",
                "off",
            ]:
                command.extend(["--engine-arg", value])
        else:
            command.extend(["--base-url", args.mlx_url, "--engine-kind", "mlx-lm"])
        result = subprocess.run(command, capture_output=True, text=True, check=False)
        paths = list(cell_dir.glob("*/*.json"))
        cell = {
            "target_gib": target,
            "cpu_moe_layers": layers,
            "exit_code": result.returncode,
        }
        if paths:
            cell["report"] = str(paths[0].relative_to(root))
        if result.returncode or len(paths) != 1:
            cell["error"] = (
                result.stderr.strip() or result.stdout.strip() or "missing report"
            )[-1000:]
        cells.append(cell)
        temporary = root / "matrix.tmp"
        temporary.write_text(
            json.dumps({"schema": "lattice.perf.moe.v1", "cells": cells}, indent=2)
        )
        temporary.replace(matrix)
    print(matrix)
    return int(any("error" in cell for cell in cells))


if __name__ == "__main__":
    sys.exit(main())
