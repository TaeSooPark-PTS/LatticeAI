from __future__ import annotations

import re
import subprocess
import sys
from collections.abc import Callable
from pathlib import Path
from tempfile import TemporaryDirectory

COMMAND_TIMEOUT = 120
CommandRunner = Callable[[list[str], int], str]


def run_command(command: list[str], timeout: int) -> str:
    return subprocess.run(
        command,
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        timeout=timeout,
    ).stdout


def verify_signed_dmg(
    dmg: Path,
    *,
    require_notarized: bool = False,
    runner: CommandRunner = run_command,
    platform: str = sys.platform,
) -> None:
    if platform != "darwin":
        raise ValueError("signed DMG verification requires macOS")

    def run(*command: str) -> str:
        return runner(list(command), COMMAND_TIMEOUT)

    def verify_signature(path: Path, *, app: bool) -> None:
        flags = ["--deep"] if app else []
        run("codesign", "--verify", "--strict", *flags, str(path))
        signature = run("codesign", "--display", "--verbose=4", str(path))
        if not re.search(
            r"^Authority=Developer ID Application: .+", signature, re.MULTILINE
        ):
            raise ValueError(
                f"{path.name} is missing a Developer ID Application signature"
            )
        if app and not re.search(
            r"^CodeDirectory [^\n]*flags=0x[0-9a-f]+\([^\n)]*\bruntime\b",
            signature,
            re.MULTILINE,
        ):
            raise ValueError(f"{path.name} is missing hardened runtime")

    dmg = dmg.resolve()
    run("hdiutil", "verify", str(dmg))
    verify_signature(dmg, app=False)
    if require_notarized:
        run("xcrun", "stapler", "validate", str(dmg))
        run(
            "spctl",
            "--assess",
            "--type",
            "open",
            "--context",
            "context:primary-signature",
            str(dmg),
        )

    with TemporaryDirectory(prefix="ltcai-dmg-") as directory:
        mount = Path(directory)
        attached = False
        try:
            run(
                "hdiutil",
                "attach",
                "-readonly",
                "-nobrowse",
                "-mountpoint",
                directory,
                str(dmg),
            )
            attached = True
            app = mount / "Lattice AI.app"
            if not app.is_dir() or app.is_symlink():
                raise ValueError(f"{dmg.name} is missing the Lattice AI.app bundle")
            verify_signature(app, app=True)
            if require_notarized:
                run("spctl", "--assess", "--type", "execute", str(app))
        finally:
            try:
                run("hdiutil", "detach", "-force", directory)
            except (OSError, subprocess.SubprocessError):
                if attached or mount.is_mount():
                    raise
