from __future__ import annotations

import json
import os
import shutil
import subprocess
from collections.abc import Callable
from pathlib import Path
from tempfile import TemporaryDirectory

AD_HOC_NOTE = "macOS DMG: ad-hoc signature. Developer ID signing and Apple notarization are unavailable for this build."


def gh(*args: str) -> str:
    return subprocess.run(
        ["gh", "release", *args],
        check=True,
        stdout=subprocess.PIPE,
        text=True,
        timeout=300,
    ).stdout


def remote_names(tag: str) -> set[str]:
    release = json.loads(gh("view", tag, "--json", "assets"))
    return {asset["name"] for asset in release["assets"]}


def download(tag: str, names: set[str], directory: Path) -> None:
    directory.mkdir(parents=True, exist_ok=True)
    if names:
        patterns = [arg for name in sorted(names) for arg in ("-p", name)]
        gh("download", tag, "--dir", str(directory), *patterns)


def upload_missing(
    tag: str,
    paths: dict[str, Path],
    existing: dict[str, Path],
    digest: Callable[[Path], str],
) -> None:
    conflicts = [
        name
        for name in paths.keys() & existing.keys()
        if digest(paths[name]) != digest(existing[name])
    ]
    if conflicts:
        raise ValueError(
            f"existing release asset digest conflict: {', '.join(sorted(conflicts))}"
        )
    missing = paths.keys() - existing.keys()
    if not missing:
        print("All release assets already match byte for byte.")
        return
    with TemporaryDirectory(prefix="ltcai-release-upload-") as directory:
        for name in missing:
            shutil.copyfile(paths[name], Path(directory) / name)
        gh("upload", tag, *(str(Path(directory) / name) for name in sorted(missing)))
        print(f"Uploaded {len(missing)} missing release assets.")


def add_ad_hoc_note(tag: str) -> None:
    print(f"::warning::{AD_HOC_NOTE}")
    body = json.loads(gh("view", tag, "--json", "body"))["body"] or ""
    if AD_HOC_NOTE not in body.splitlines():
        with TemporaryDirectory(prefix="ltcai-release-notes-") as directory:
            notes = Path(directory) / "notes.md"
            notes.write_text(f"{body.rstrip()}\n\n{AD_HOC_NOTE}\n", encoding="utf-8")
            gh("edit", tag, "--notes-file", str(notes))


def set_outputs(**outputs: bool) -> None:
    if output := os.environ.get("GITHUB_OUTPUT"):
        with Path(output).open("a", encoding="utf-8") as stream:
            for key, value in outputs.items():
                print(f"{key}={str(value).lower()}", file=stream)
