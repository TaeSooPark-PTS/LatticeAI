from __future__ import annotations

import argparse
import os
import shutil
import sys
from pathlib import Path

from latticeai.cli.runtime import _apply_extra_path, _load_env_file


def _find_host() -> str | None:
    pinned = os.getenv("LATTICEAI_HOST_BIN") or os.getenv("LTCAI_HOST")
    name = "lattice-host.exe" if os.name == "nt" else "lattice-host"
    return shutil.which(pinned or name) or (
        None if pinned else shutil.which(str(Path.home() / ".ltcai" / "bin" / name))
    )


def main() -> None:
    _load_env_file(Path.cwd() / ".env")
    _apply_extra_path()
    argv = sys.argv[1:]
    options = argv[: argv.index("--")] if "--" in argv else argv
    direct_worker = (not argv or argv[0].startswith("-")) and bool(
        {"--worker-only", "--reload"}.intersection(options)
    )
    if not direct_worker:
        host = _find_host()
        if host is not None:
            if not os.getenv("LTCAI_PYTHON"):
                os.environ.setdefault("LATTICEAI_WORKER_PYTHON", sys.executable)
            os.execv(host, [host, *argv])

    parser = argparse.ArgumentParser(
        prog="LTCAI",
        description="Run the Lattice AI compute worker (the product server is lattice-host).",
    )
    parser.add_argument("--host", default=os.getenv("LATTICEAI_HOST") or "127.0.0.1")
    parser.add_argument(
        "--port", type=int, default=int(os.getenv("LATTICEAI_PORT") or "4825")
    )
    parser.add_argument(
        "--reload",
        action="store_true",
        help="Enable uvicorn reload for local development.",
    )
    parser.add_argument("--worker-only", action="store_true")
    args = parser.parse_args(argv)
    os.environ["LATTICEAI_HOST"] = str(args.host)
    os.environ["LATTICEAI_PORT"] = str(args.port)

    import uvicorn

    print(f"🧠 Lattice AI worker on http://{args.host}:{args.port}")
    uvicorn.run(
        "latticeai.worker_app:create_worker_app",
        factory=True,
        host=args.host,
        port=args.port,
        reload=args.reload,
        log_level="info",
    )


if __name__ == "__main__":
    main()
