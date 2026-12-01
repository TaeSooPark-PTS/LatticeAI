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
        CORE_KINDS,
        SEMVER_RE,
        WINDOWS_INSTALLER_KINDS,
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
        CORE_KINDS,
        SEMVER_RE,
        WINDOWS_INSTALLER_KINDS,
        artifact_paths,
        expected_names,
        github_asset_name,
        sha256,
        validate,
        verify_checksums,
    )


def asset_names(version: str, kinds: tuple[str, ...] | None = None) -> set[str]:
    expected = expected_names(version)
    selected = expected.values() if kinds is None else (expected[k] for k in kinds)
    names = set(selected)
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
        if kind in CORE_KINDS:
            if not path.exists():
                shutil.copyfile(build_paths[kind], path)
            elif path != build_paths[kind]:
                shutil.copyfile(path, build_paths[kind])
        if path.is_file():
            sidecar = path.with_name(f"{path.name}.sha256")
            if not sidecar.exists():
                sidecar.write_text(
                    f"{sha256(path)}  {path.name}\n", encoding="ascii", newline="\n"
                )
            verify_checksums({kind: path}, sidecar, version)


def stage_windows(
    version: str, directory: Path, dist_dir: Path = Path("dist")
) -> dict[str, Path]:
    directory.mkdir(parents=True, exist_ok=True)
    build_paths = artifact_paths(version, dist_dir)
    staged: dict[str, Path] = {}
    for kind in WINDOWS_INSTALLER_KINDS:
        source = build_paths[kind]
        if not source.is_file() or source.stat().st_size == 0:
            raise ValueError(f"missing or empty Windows installer ({kind}): {source}")
        dest = directory / source.name
        shutil.copyfile(source, dest)
        sidecar = dest.with_name(f"{dest.name}.sha256")
        sidecar.write_text(
            f"{sha256(dest)}  {dest.name}\n", encoding="ascii", newline="\n"
        )
        verify_checksums({kind: dest}, sidecar, version)
        staged[kind] = dest
    return staged


def verify_staged(
    version: str, directory: Path, *, require_windows: bool = False
) -> tuple[str, ...]:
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
        require_windows=require_windows,
        **options,
    )
    if not result["ok"]:
        raise ValueError("\n".join(result["errors"]))
    found_kinds = tuple(result["found"].keys())
    for kind in found_kinds:
        path = Path(result["found"][kind])
        verify_checksums({kind: path}, path.with_name(f"{path.name}.sha256"), version)
    return found_kinds


def publish(
    version: str,
    tag: str,
    directory: Path,
    *,
    ad_hoc: bool,
    require_windows: bool = False,
) -> None:
    found_kinds = verify_staged(version, directory, require_windows=require_windows)
    names = asset_names(version, found_kinds)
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
    parser.add_argument(
        "command", choices=("fetch", "prepare-core", "stage-windows", "upload")
    )
    parser.add_argument("version")
    parser.add_argument("tag")
    parser.add_argument("directory", type=Path)
    parser.add_argument("--ad-hoc", action="store_true")
    parser.add_argument("--require-windows", action="store_true")
    args = parser.parse_args()
    if not SEMVER_RE.fullmatch(args.version):
        parser.error("expected a semantic version")
    try:
        if args.command == "fetch":
            fetch(args.version, args.tag, args.directory)
            paths = artifact_paths(args.version, Path("dist"), args.directory)
            set_outputs(
                core_reused=all(
                    path.is_file() for kind, path in paths.items() if kind in CORE_KINDS
                ),
                need_macos_dmg=not paths["dmg"].is_file(),
            )
        elif args.command == "prepare-core":
            prepare_core(args.version, args.directory)
        elif args.command == "stage-windows":
            stage_windows(args.version, args.directory)
        else:
            publish(
                args.version,
                args.tag,
                args.directory,
                ad_hoc=args.ad_hoc,
                require_windows=args.require_windows,
            )
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        parser.exit(1, f"{exc}\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
