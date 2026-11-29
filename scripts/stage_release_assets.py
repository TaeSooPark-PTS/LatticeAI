#!/usr/bin/env python3

from __future__ import annotations

import argparse
import shutil
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

if __package__:
    from .lib.github_release_assets import (
        add_ad_hoc_note,
        download,
        remote_names,
        set_outputs,
        upload_missing,
    )
    from .validate_release_artifacts import (
        SEMVER_RE,
        artifact_paths,
        expected_names,
        github_asset_name,
        sha256,
        validate,
        verify_checksums,
    )
else:
    from lib.github_release_assets import (
        add_ad_hoc_note,
        download,
        remote_names,
        set_outputs,
        upload_missing,
    )
    from validate_release_artifacts import (
        SEMVER_RE,
        artifact_paths,
        expected_names,
        github_asset_name,
        sha256,
        validate,
        verify_checksums,
    )


def asset_names(version: str) -> set[str]:
    names = set(expected_names(version).values())
    return names | {f"{name}.sha256" for name in names} | {f"SHA256SUMS-{version}.txt"}


def fetch(version: str, tag: str, directory: Path) -> None:
    names = asset_names(version)
    remote = remote_names(tag)
    aliases = {name: github_asset_name(name, version) for name in names}
    request = set()
    for name, alias in aliases.items():
        candidates = {name, alias} & remote
        if len(candidates) > 1:
            raise ValueError(f"ambiguous GitHub Release assets: {sorted(candidates)}")
        request.update(candidates)
    download(tag, request, directory)
    for name, alias in aliases.items():
        if name != alias and alias in request:
            (directory / alias).rename(directory / name)


def prepare_core(version: str, directory: Path) -> None:
    build_paths = artifact_paths(version, Path("dist"))
    for kind, path in artifact_paths(version, Path("dist"), directory).items():
        if kind != "dmg":
            if not path.exists():
                shutil.copyfile(build_paths[kind], path)
            elif path != build_paths[kind]:
                shutil.copyfile(path, build_paths[kind])
        if path.is_file():
            sidecar = path.with_name(f"{path.name}.sha256")
            if not sidecar.exists():
                sidecar.write_text(f"{sha256(path)}  {path.name}\n", encoding="ascii")
            verify_checksums({kind: path}, sidecar, version)


def verify_staged(version: str, directory: Path) -> None:
    manifest = directory / f"SHA256SUMS-{version}.txt"
    options = (
        {"sha256sums": manifest}
        if manifest.exists()
        else {"assemble_sha256sums": manifest}
    )
    result = validate(
        version,
        Path("dist"),
        assets_dir=directory,
        require_vsix=True,
        require_tgz=True,
        require_dmg=True,
        **options,
    )
    if not result["ok"]:
        raise ValueError("\n".join(result["errors"]))
    for kind, path in artifact_paths(version, Path("dist"), directory).items():
        verify_checksums({kind: path}, path.with_name(f"{path.name}.sha256"), version)


def publish(version: str, tag: str, directory: Path, *, ad_hoc: bool) -> None:
    verify_staged(version, directory)
    names = asset_names(version)
    paths = {github_asset_name(name, version): directory / name for name in names}
    with TemporaryDirectory(prefix="ltcai-release-existing-") as root:
        existing_dir = Path(root)
        fetch(version, tag, existing_dir)
        existing = {
            github_asset_name(path.name, version): path
            for path in existing_dir.iterdir()
        }
        upload_missing(tag, paths, existing, sha256)
    if ad_hoc:
        add_ad_hoc_note(tag)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("command", choices=("fetch", "prepare-core", "upload"))
    parser.add_argument("version")
    parser.add_argument("tag")
    parser.add_argument("directory", type=Path)
    parser.add_argument("--ad-hoc", action="store_true")
    args = parser.parse_args()
    if not SEMVER_RE.fullmatch(args.version):
        parser.error("expected a semantic version")
    try:
        if args.command == "fetch":
            fetch(args.version, args.tag, args.directory)
            paths = artifact_paths(args.version, Path("dist"), args.directory)
            set_outputs(
                core_reused=all(
                    path.is_file() for kind, path in paths.items() if kind != "dmg"
                ),
                need_macos_dmg=not paths["dmg"].is_file(),
            )
        elif args.command == "prepare-core":
            prepare_core(args.version, args.directory)
        else:
            publish(args.version, args.tag, args.directory, ad_hoc=args.ad_hoc)
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        parser.exit(1, f"{exc}\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
