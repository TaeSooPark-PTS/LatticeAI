#!/usr/bin/env python3

from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import re
import stat
import subprocess
import tarfile
import zipfile
import zlib
from collections.abc import Callable
from email import policy
from email.parser import BytesParser
from pathlib import Path, PurePosixPath
from typing import Any

if __package__:
    from .lib.release_signing import verify_signed_dmg
else:
    from lib.release_signing import verify_signed_dmg

SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+([.-][0-9A-Za-z.]+)?$")
FORBIDDEN_PERSONAL_PATHS = (
    re.compile(r"(?:^|/)DISCORD_AGENTS\.md$", re.IGNORECASE),
    re.compile(r"(?:^|/)scripts/[^/]*discord-bridge[^/]*\.mjs$", re.IGNORECASE),
    re.compile(r"(?:^|/)scripts/start-[^/]*-discord\.sh$", re.IGNORECASE),
    re.compile(r"(?:^|/)scripts/com\.[^/]*\.discord\.plist$", re.IGNORECASE),
    re.compile(r"(?:^|/)bin/pts-grok$", re.IGNORECASE),
    re.compile(r"(?:^|/)scripts/launch-pts-grok\.sh$", re.IGNORECASE),
    re.compile(r"(?:^|/)(?:HEARTBEAT|IDENTITY|SOUL|TOOLS|USER)\.md$", re.IGNORECASE),
)


ARCHIVE_ERRORS = (
    OSError,
    ValueError,
    RuntimeError,
    EOFError,
    tarfile.TarError,
    zipfile.BadZipFile,
    zlib.error,
    NotImplementedError,
)

NPM_SMOKE_ENTRIES = (
    "package/bin/ltcai.js",
    "package/static/app/index.html",
    "package/static/app/asset-manifest.json",
)

CORE_KINDS = ("wheel", "sdist", "tgz", "vsix")
WINDOWS_INSTALLER_KINDS = ("nsis", "msi")
BINARY_INSTALLER_KINDS = ("dmg", *WINDOWS_INSTALLER_KINDS)


def expected_names(version: str) -> dict[str, str]:
    return {
        "wheel": f"ltcai-{version}-py3-none-any.whl",
        "sdist": f"ltcai-{version}.tar.gz",
        "tgz": f"ltcai-{version}.tgz",
        "vsix": f"ltcai-{version}.vsix",
        "dmg": f"Lattice AI_{version}_aarch64.dmg",
        "nsis": f"Lattice AI_{version}_x64-setup.exe",
        "msi": f"Lattice AI_{version}_x64_en-US.msi",
    }


def github_asset_name(name: str, version: str) -> str:
    names = expected_names(version)
    aliases: dict[str, str] = {}
    for kind in BINARY_INSTALLER_KINDS:
        raw = names[kind]
        normalized = raw.replace(" ", ".")
        aliases[raw] = normalized
        aliases[f"{raw}.sha256"] = f"{normalized}.sha256"
    return aliases.get(name, name)


def _check_names(names: list[str]) -> None:
    canonical = []
    for name in names:
        path = PurePosixPath(name)
        if (
            path.is_absolute()
            or ".." in path.parts
            or "\\" in name
            or not path.parts
            or any(ord(char) < 32 or ord(char) == 127 for char in name)
        ):
            raise ValueError(f"invalid archive member: {name!r}")
        canonical.append(str(path))
    if len(canonical) != len(set(canonical)):
        raise ValueError("duplicate archive member")
    forbidden = sorted(
        name
        for name in canonical
        if any(pattern.search(name) for pattern in FORBIDDEN_PERSONAL_PATHS)
    )
    if forbidden:
        raise ValueError(
            f"contains machine-local bot/agent files: {', '.join(forbidden)}"
        )


def _require_members(
    names: list[str], metadata: str, alternatives: str, entries: tuple[str, ...]
) -> None:
    matches = [name for name in names if re.search(alternatives, name)]
    if matches != [metadata]:
        raise ValueError(f"expected exactly one {metadata}; found {matches}")
    for entry in entries:
        suffix = "/" + entry
        matches = [name for name in names if name == entry or name.endswith(suffix)]
        if matches != [entry]:
            raise ValueError(f"expected exactly one {entry}; found {matches}")


def _read_zip(
    path: Path, metadata: str, alternatives: str, entries: tuple[str, ...]
) -> bytes:
    with zipfile.ZipFile(path) as archive:
        names = [member.orig_filename for member in archive.infolist()]
        _check_names(names)
        _require_members(names, metadata, alternatives, entries)
        for name in (metadata, *entries):
            info = archive.getinfo(name)
            mode = stat.S_IFMT(info.external_attr >> 16)
            if info.is_dir() or mode not in (0, stat.S_IFREG) or info.file_size == 0:
                raise ValueError(f"{name} must be a nonempty regular file")
        if bad_member := archive.testzip():
            raise ValueError(f"ZIP CRC failed for {bad_member}")
        return archive.read(metadata)


def _read_tar(
    path: Path, metadata: str, alternatives: str, entries: tuple[str, ...]
) -> bytes:
    with (
        gzip.open(path, "rb") as compressed,
        tarfile.open(fileobj=compressed, mode="r:") as archive,
    ):
        names = archive.getnames()
        _check_names(names)
        _require_members(names, metadata, alternatives, entries)
        for name in (metadata, *entries):
            member = archive.getmember(name)
            if not member.isfile() or member.size == 0:
                raise ValueError(f"{name} must be a nonempty regular file")
        stream = archive.extractfile(metadata)
        if stream is None:
            raise ValueError(f"missing data for {metadata}")
        with stream:
            content = stream.read()
        compressed.seek(archive.offset)
        if compressed.read(1024) != bytes(1024):
            raise ValueError("invalid TAR end markers")
        while block := compressed.read(1024 * 1024):
            if block.strip(b"\0"):
                raise ValueError("unexpected data after TAR end markers")
        return content


def _unique_json_object(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    result: dict[str, Any] = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key {key!r}")
        result[key] = value
    return result


def validate_archive(
    kind: str, path: Path, version: str, *, npm_smoke: bool = False
) -> None:
    if kind == "wheel":
        raw = _read_zip(
            path,
            f"ltcai-{version}.dist-info/METADATA",
            r"(?:^|/)[^/]+\.dist-info/METADATA/?$",
            (),
        )
    elif kind == "sdist":
        raw = _read_tar(
            path, f"ltcai-{version}/PKG-INFO", r"^[^/]+/PKG-INFO/?$|^PKG-INFO/?$", ()
        )
    elif kind == "vsix":
        raw = _read_zip(
            path,
            "extension/package.json",
            r"(?:^|/)extension/package\.json/?$",
            ("extension/out/extension.js",),
        )
    else:
        raw = _read_tar(
            path,
            "package/package.json",
            r"(?:^|/)package/package\.json/?$",
            NPM_SMOKE_ENTRIES if npm_smoke else (),
        )

    if kind in {"wheel", "sdist"}:
        headers = BytesParser(policy=policy.default).parsebytes(raw, headersonly=True)
        names, versions = headers.get_all("Name", []), headers.get_all("Version", [])
        if headers.defects:
            raise ValueError("malformed Python package metadata")
    else:
        manifest = json.loads(raw, object_pairs_hook=_unique_json_object)
        if not isinstance(manifest, dict):
            raise ValueError("package.json must be an object")
        names, versions = [manifest.get("name")], [manifest.get("version")]
        if kind == "vsix" and (
            manifest.get("publisher") != "parktaesoo"
            or manifest.get("main") not in ("./out/extension.js", "out/extension.js")
        ):
            raise ValueError("unexpected VSIX publisher or extension entrypoint")
    if names != ["ltcai"]:
        raise ValueError(f"internal package identity {names!r} != ltcai")
    if versions != [version]:
        raise ValueError(f"internal version {versions!r} != {version!r}")


def sha256(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def _digest_entries(path: Path, canonical_name: Callable[[str], str]) -> dict[str, str]:
    entries = {}
    for line in path.read_bytes().decode("ascii").removesuffix("\n").split("\n"):
        if not line:
            raise ValueError(f"{path.name} contains an empty checksum record")
        match = re.fullmatch(r"([a-fA-F0-9]{64}) [ *]([^/\\\x00-\x1f\x7f]+)", line)
        if not match:
            raise ValueError(
                f"{path.name} has a malformed or path-bearing checksum entry"
            )
        digest, name = match.groups()
        name = canonical_name(name)
        if name in entries:
            raise ValueError(f"duplicate checksum for {name}")
        entries[name] = digest.lower()
    return entries


def verify_checksums(
    paths: dict[str, Path], sums: Path, version: str, *, assemble: bool = False
) -> None:
    expected = expected_names(version)
    files = {expected[kind]: path for kind, path in paths.items()}
    normalize = {github_asset_name(name, version): name for name in files}

    def canonical_name(name: str) -> str:
        return normalize.get(name, name)

    if assemble:
        entries = {}
        for name, path in files.items():
            sidecar = path.with_name(f"{path.name}.sha256")
            entry = _digest_entries(sidecar, canonical_name)
            if set(entry) != {name}:
                raise ValueError(
                    f"{sidecar.name} must contain exactly one digest for {name}"
                )
            entries.update(entry)
    else:
        entries = _digest_entries(sums, canonical_name)

    if entries.keys() != files.keys():
        raise ValueError(
            f"checksum entries differ from expected artifacts (missing {sorted(files.keys() - entries.keys())}, extra {sorted(entries.keys() - files.keys())})"
        )
    for name, path in files.items():
        if entries[name] != sha256(path):
            raise ValueError(f"SHA-256 mismatch for {name}")
    if assemble:
        sums.write_text(
            "".join(f"{entries[name]}  {name}\n" for name in files), encoding="ascii"
        )


def artifact_paths(
    version: str, dist_dir: Path, assets_dir: Path | None = None
) -> dict[str, Path]:
    names = expected_names(version)
    if assets_dir is not None:
        paths = {kind: assets_dir / name for kind, name in names.items()}
        for kind in BINARY_INSTALLER_KINDS:
            candidate = paths[kind]
            normalized = candidate.with_name(github_asset_name(candidate.name, version))
            if normalized.exists():
                if candidate.exists():
                    raise ValueError(
                        f"ambiguous {kind.upper()}: {candidate.name} and {normalized.name}"
                    )
                paths[kind] = normalized
        return paths
    paths = {kind: dist_dir / name for kind, name in names.items()}
    paths["tgz"] = dist_dir.parent / names["tgz"]
    paths["dmg"] = (
        dist_dir.parent / "src-tauri/target/release/bundle/dmg" / names["dmg"]
    )
    paths["nsis"] = (
        dist_dir.parent / "src-tauri/target/release/bundle/nsis" / names["nsis"]
    )
    paths["msi"] = (
        dist_dir.parent / "src-tauri/target/release/bundle/msi" / names["msi"]
    )
    return paths


def validate(
    version: str,
    dist_dir: Path,
    *,
    require_vsix: bool,
    require_tgz: bool,
    require_dmg: bool = False,
    require_windows: bool = False,
    dmg_only: bool = False,
    windows_only: bool = False,
    assets_dir: Path | None = None,
    sha256sums: Path | None = None,
    assemble_sha256sums: Path | None = None,
    require_signed: bool = False,
    require_notarized: bool = False,
) -> dict[str, Any]:
    errors: list[str] = []
    warnings: list[str] = []
    found: dict[str, Path] = {}
    result = {
        "version": version,
        "ok": False,
        "errors": errors,
        "warnings": warnings,
        "found": {},
        "expected": expected_names(version),
    }
    directory = assets_dir if assets_dir is not None else dist_dir
    if not SEMVER_RE.fullmatch(version):
        errors.append(f"version {version!r} is not a valid semantic version")
    elif not directory.is_dir():
        errors.append(f"artifact directory not found: {directory}")
    if dmg_only and windows_only:
        errors.append("dmg_only and windows_only cannot be combined")
    if errors:
        return result

    required = {
        "wheel": not (dmg_only or windows_only),
        "sdist": not (dmg_only or windows_only),
        "vsix": require_vsix and not (dmg_only or windows_only),
        "tgz": require_tgz and not (dmg_only or windows_only),
        "dmg": (require_dmg or dmg_only or require_signed or require_notarized)
        and not windows_only,
        "nsis": (require_windows or windows_only) and not dmg_only,
        "msi": (require_windows or windows_only) and not dmg_only,
    }
    labels = {
        "tgz": "npm tarball",
        "nsis": "Windows NSIS installer",
        "msi": "Windows MSI installer",
    }
    try:
        paths = artifact_paths(version, dist_dir, assets_dir)
        for kind, path in paths.items():
            if dmg_only and kind != "dmg":
                continue
            if windows_only and kind not in WINDOWS_INSTALLER_KINDS:
                continue
            if not path.is_file():
                if required[kind]:
                    errors.append(f"missing {labels.get(kind, kind)}: {path.name}")
                continue
            found[kind] = path
            if kind in BINARY_INSTALLER_KINDS:
                if path.stat().st_size == 0:
                    errors.append(f"{path.name}: installer artifact is empty")
            else:
                try:
                    validate_archive(kind, path, version)
                except ARCHIVE_ERRORS as exc:
                    errors.append(f"{path.name}: {exc}")
        if not errors and (sums := sha256sums or assemble_sha256sums):
            verify_checksums(
                found, sums, version, assemble=assemble_sha256sums is not None
            )
        if not errors and (require_signed or require_notarized):
            verify_signed_dmg(found["dmg"], require_notarized=require_notarized)
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        errors.append(str(exc))

    other_versions = {
        match.group(1)
        for item in directory.glob("ltcai-*")
        if (match := re.match(r"ltcai-(\d+\.\d+\.\d+)(?:[-.]|$)", item.name))
        and match.group(1) != version
    }
    if other_versions:
        warnings.append(
            f"{directory} also contains other versions {sorted(other_versions)}. "
            f"Use the explicit {version} filenames and avoid a dist/* glob."
        )
    result.update(
        ok=not errors, found={kind: str(path) for kind, path in found.items()}
    )
    return result


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("version", help="exact version to validate, e.g. 1.1.0")
    layout = parser.add_mutually_exclusive_group()
    layout.add_argument("--dist", default="dist", help="dist directory (default: dist)")
    layout.add_argument(
        "--assets-dir", type=Path, help="flat directory of release assets"
    )
    checksums = parser.add_mutually_exclusive_group()
    checksums.add_argument("--sha256sums", type=Path)
    checksums.add_argument("--assemble-sha256sums", type=Path)
    scope = parser.add_mutually_exclusive_group()
    scope.add_argument("--dmg-only", action="store_true")
    scope.add_argument("--windows-only", action="store_true")
    parser.add_argument("--require-signed", action="store_true")
    parser.add_argument("--require-notarized", action="store_true")
    parser.add_argument(
        "--require-vsix", action="store_true", help="fail if the VSIX is absent"
    )
    parser.add_argument(
        "--require-tgz",
        action="store_true",
        help="fail if the npm pack tarball is absent",
    )
    parser.add_argument(
        "--require-dmg", action="store_true", help="fail if the Tauri DMG is absent"
    )
    parser.add_argument(
        "--require-windows",
        action="store_true",
        help="fail if the Windows NSIS or MSI installer is absent",
    )
    parser.add_argument(
        "--json", action="store_true", help="emit machine-readable JSON"
    )
    args = parser.parse_args(argv)

    result = validate(
        args.version,
        Path(args.dist),
        require_vsix=args.require_vsix,
        require_tgz=args.require_tgz,
        require_dmg=args.require_dmg,
        require_windows=args.require_windows,
        dmg_only=args.dmg_only,
        windows_only=args.windows_only,
        assets_dir=args.assets_dir,
        sha256sums=args.sha256sums,
        assemble_sha256sums=args.assemble_sha256sums,
        require_signed=args.require_signed,
        require_notarized=args.require_notarized,
    )

    if args.json:
        print(json.dumps(result, indent=2))
    else:
        status = "OK" if result["ok"] else "FAILED"
        print(f"Release artifact validation for v{result['version']}: {status}")
        for key, path in result["found"].items():
            print(f"  found {key}: {Path(path).name}")
        for warning in result["warnings"]:
            print(f"  WARN: {warning}")
        for error in result["errors"]:
            print(f"  ERROR: {error}")

    return 0 if result["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
