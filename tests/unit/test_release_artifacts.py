import io
import json
import tarfile
import zipfile
from contextlib import nullcontext
from pathlib import Path

import pytest

from scripts import validate_release_artifacts as validator

VERSION = "1.1.0"


def write_tar(path: Path, entries: list[tuple[str, bytes]], mode: str = "w:gz"):
    with tarfile.open(path, mode) as archive:
        for name, data in entries:
            member = tarfile.TarInfo(name)
            member.size = len(data)
            archive.addfile(member, io.BytesIO(data))


def _write_python_artifacts(dist: Path, version: str) -> None:
    metadata = f"Metadata-Version: 2.1\nName: ltcai\nVersion: {version}\n\n".encode()
    with zipfile.ZipFile(dist / f"ltcai-{version}-py3-none-any.whl", "w") as archive:
        archive.writestr(f"ltcai-{version}.dist-info/METADATA", metadata)
    write_tar(
        dist / f"ltcai-{version}.tar.gz", [(f"ltcai-{version}/PKG-INFO", metadata)]
    )


def _npm_manifest(version: str = VERSION) -> bytes:
    return json.dumps({"name": "ltcai", "version": version}).encode()


def _write_vsix(
    dist: Path,
    version: str,
    *,
    with_entrypoint: bool = True,
    internal_version: str | None = None,
) -> Path:
    path = dist / f"ltcai-{version}.vsix"
    with zipfile.ZipFile(path, "w") as zf:
        zf.writestr(
            "extension/package.json",
            json.dumps(
                {
                    "name": "ltcai",
                    "version": internal_version or version,
                    "publisher": "parktaesoo",
                    "main": "./out/extension.js",
                }
            ),
        )
        if with_entrypoint:
            zf.writestr("extension/out/extension.js", "console.log('ok')")
        else:
            zf.writestr("extension/readme.md", "no entrypoint")
    return path


def test_valid_artifacts_pass(tmp_path: Path):
    dist = tmp_path / "dist"
    dist.mkdir()
    _write_python_artifacts(dist, "1.1.0")
    _write_vsix(dist, "1.1.0")

    result = validator.validate("1.1.0", dist, require_vsix=True, require_tgz=False)

    assert result["ok"] is True
    assert result["errors"] == []
    assert (
        "wheel" in result["found"]
        and "sdist" in result["found"]
        and "vsix" in result["found"]
    )


def test_missing_wheel_fails(tmp_path: Path):
    dist = tmp_path / "dist"
    dist.mkdir()
    (dist / "ltcai-1.1.0.tar.gz").write_bytes(b"fake")

    result = validator.validate("1.1.0", dist, require_vsix=False, require_tgz=False)

    assert result["ok"] is False
    assert any("wheel" in err for err in result["errors"])


def test_missing_required_tgz_fails(tmp_path: Path):
    dist = tmp_path / "dist"
    dist.mkdir()
    _write_python_artifacts(dist, "1.1.0")

    result = validator.validate("1.1.0", dist, require_vsix=False, require_tgz=True)

    assert result["ok"] is False
    assert any("npm tarball" in err for err in result["errors"])


def test_present_required_tgz_passes(tmp_path: Path):
    dist = tmp_path / "dist"
    dist.mkdir()
    _write_python_artifacts(dist, "1.1.0")
    write_tar(tmp_path / "ltcai-1.1.0.tgz", [("package/package.json", _npm_manifest())])

    result = validator.validate("1.1.0", dist, require_vsix=False, require_tgz=True)

    assert result["ok"] is True
    assert result["found"]["tgz"].endswith("ltcai-1.1.0.tgz")


def test_personal_bot_and_openclaw_files_in_npm_tarball_fail(tmp_path: Path):
    dist = tmp_path / "dist"
    dist.mkdir()
    _write_python_artifacts(dist, "1.1.0")
    tgz = tmp_path / "ltcai-1.1.0.tgz"
    payload = tmp_path / "pts-private-discord-bridge.mjs"
    payload.write_text("private bridge", encoding="utf-8")
    with tarfile.open(tgz, "w:gz") as archive:
        archive.add(payload, arcname="package/scripts/pts-private-discord-bridge.mjs")
        archive.add(payload, arcname="package/HEARTBEAT.md")

    result = validator.validate("1.1.0", dist, require_vsix=False, require_tgz=True)

    assert result["ok"] is False
    assert any("machine-local bot/agent" in err for err in result["errors"])
    assert "HEARTBEAT.md" in " ".join(result["errors"])


def test_vsix_without_entrypoint_fails(tmp_path: Path):
    dist = tmp_path / "dist"
    dist.mkdir()
    _write_python_artifacts(dist, "1.1.0")
    _write_vsix(dist, "1.1.0", with_entrypoint=False)

    result = validator.validate("1.1.0", dist, require_vsix=True, require_tgz=False)

    assert result["ok"] is False
    assert any("extension/out/extension.js" in err for err in result["errors"])


def test_vsix_internal_version_mismatch_fails(tmp_path: Path):
    dist = tmp_path / "dist"
    dist.mkdir()
    _write_python_artifacts(dist, "1.1.0")
    _write_vsix(dist, "1.1.0", internal_version="1.0.1")

    result = validator.validate("1.1.0", dist, require_vsix=True, require_tgz=False)

    assert result["ok"] is False
    assert any("internal version" in err for err in result["errors"])


def test_mixed_versions_warn_about_glob(tmp_path: Path):
    dist = tmp_path / "dist"
    dist.mkdir()
    _write_python_artifacts(dist, "1.1.0")
    _write_vsix(dist, "1.1.0")
    (dist / "ltcai-1.0.1-py3-none-any.whl").write_bytes(b"stale")

    result = validator.validate("1.1.0", dist, require_vsix=True, require_tgz=False)

    assert result["ok"] is True
    assert any("dist/*" in warning for warning in result["warnings"])


def test_invalid_version_string_fails(tmp_path: Path):
    dist = tmp_path / "dist"
    dist.mkdir()
    result = validator.validate(
        "not-a-version", dist, require_vsix=False, require_tgz=False
    )
    assert result["ok"] is False


@pytest.mark.parametrize("kind", ["wheel", "sdist", "tgz", "vsix"])
def test_corrupt_archive_fails(tmp_path, kind):
    _write_python_artifacts(tmp_path, VERSION)
    _write_vsix(tmp_path, VERSION)
    write_tar(
        tmp_path / f"ltcai-{VERSION}.tgz", [("package/package.json", _npm_manifest())]
    )
    path = tmp_path / validator.expected_names(VERSION)[kind]
    path.write_bytes(path.read_bytes()[:-10])
    result = validator.validate(
        VERSION, tmp_path, assets_dir=tmp_path, require_vsix=True, require_tgz=True
    )
    assert not result["ok"], kind
    assert any(path.name in error for error in result["errors"])


def test_rejects_wrong_archive_type_and_package_identity(tmp_path):
    _write_python_artifacts(tmp_path, VERSION)
    tgz = tmp_path / f"ltcai-{VERSION}.tgz"
    write_tar(tgz, [("package/package.json", _npm_manifest())], mode="w")
    with pytest.raises(OSError):
        validator.validate_archive("tgz", tgz, VERSION)
    write_tar(
        tgz, [("package/package.json", b'{"name":"unrelated","version":"1.1.0"}')]
    )
    with pytest.raises(ValueError, match="identity"):
        validator.validate_archive("tgz", tgz, VERSION)


@pytest.mark.parametrize(
    "name",
    [
        "ltcai-1.1.0.dist-info/METADATA",
        "second.dist-info/METADATA",
        "inner/second.dist-info/METADATA",
    ],
)
def test_wheel_rejects_ambiguous_metadata(tmp_path, name):
    _write_python_artifacts(tmp_path, VERSION)
    wheel = tmp_path / validator.expected_names(VERSION)["wheel"]
    warning = (
        pytest.warns(UserWarning, match="Duplicate name")
        if name.startswith("ltcai-")
        else nullcontext()
    )
    with warning, zipfile.ZipFile(wheel, "a") as archive:
        archive.writestr(name, "Name: ltcai\nVersion: 1.1.0\n")
    with pytest.raises(ValueError, match="duplicate|exactly one"):
        validator.validate_archive("wheel", wheel, VERSION)


def test_sdist_rejects_missing_exact_metadata_and_wrong_version(tmp_path):
    path = tmp_path / validator.expected_names(VERSION)["sdist"]
    raw = b"Name: ltcai\nVersion: 0.0.0\n"
    write_tar(path, [("ltcai-0.0.0/PKG-INFO", raw)])
    with pytest.raises(ValueError, match="exactly one"):
        validator.validate_archive("sdist", path, VERSION)
    write_tar(path, [(f"ltcai-{VERSION}/PKG-INFO", raw)])
    with pytest.raises(ValueError, match="internal version"):
        validator.validate_archive("sdist", path, VERSION)


def test_vsix_rejects_lookalike_entrypoint(tmp_path):
    path = _write_vsix(tmp_path, VERSION)
    with zipfile.ZipFile(path, "a") as archive:
        archive.writestr("somewhere/extension/out/extension.js", "invalid")
    with pytest.raises(ValueError, match="exactly one extension/out/extension.js"):
        validator.validate_archive("vsix", path, VERSION)


@pytest.fixture
def staged_assets(tmp_path):
    _write_python_artifacts(tmp_path, VERSION)
    _write_vsix(tmp_path, VERSION)
    names = validator.expected_names(VERSION)
    write_tar(tmp_path / names["tgz"], [("package/package.json", _npm_manifest())])
    (tmp_path / validator.github_asset_name(names["dmg"], VERSION)).write_bytes(
        b"example"
    )
    paths = validator.artifact_paths(VERSION, tmp_path, tmp_path)
    for kind, path in paths.items():
        path.with_name(path.name + ".sha256").write_text(
            f"{validator.sha256(path)}  {names[kind]}\n"
        )
    return paths


def test_checksum_assembly_checks_producer_digests(tmp_path, staged_assets):
    sums = tmp_path / "SHA256SUMS.txt"
    validator.verify_checksums(staged_assets, sums, VERSION, assemble=True)
    assert len(sums.read_text().splitlines()) == 5
    assert validator.validate(
        VERSION,
        tmp_path,
        assets_dir=tmp_path,
        sha256sums=sums,
        require_vsix=True,
        require_tgz=True,
        require_dmg=True,
    )["ok"]
    staged_assets["dmg"].write_bytes(b"changed")
    with pytest.raises(ValueError, match="SHA-256 mismatch"):
        validator.verify_checksums(staged_assets, sums, VERSION, assemble=True)


@pytest.mark.parametrize(
    "mutation",
    [
        "missing",
        "extra",
        "duplicate",
        "normalized-duplicate",
        "path",
        "malformed",
        "blank",
        "wrong",
    ],
)
def test_checksum_manifest_must_match_the_exact_asset_set(
    tmp_path, staged_assets, mutation
):
    sums = tmp_path / "SHA256SUMS.txt"
    validator.verify_checksums(staged_assets, sums, VERSION, assemble=True)
    lines = sums.read_text().splitlines()
    variants = {
        "missing": lines[1:],
        "extra": lines + ["0" * 64 + "  another.whl"],
        "duplicate": lines + [lines[0]],
        "normalized-duplicate": lines + [lines[-1].replace("Lattice AI", "Lattice.AI")],
        "path": [lines[0].replace("  ", "  ./", 1), *lines[1:]],
        "malformed": [lines[0][1:], *lines[1:]],
        "blank": [lines[0], "", *lines[1:]],
        "wrong": [("0" * 64) + lines[0][64:], *lines[1:]],
    }
    sums.write_text("\n".join(variants[mutation]) + "\n")
    with pytest.raises(ValueError):
        validator.verify_checksums(staged_assets, sums, VERSION)


def test_flat_layout_rejects_ambiguous_dmg_aliases(tmp_path, staged_assets):
    (tmp_path / validator.expected_names(VERSION)["dmg"]).write_bytes(b"other")
    with pytest.raises(ValueError, match="ambiguous DMG"):
        validator.artifact_paths(VERSION, tmp_path, tmp_path)


def test_release_upload_skips_identical_assets_and_backfills_missing(
    tmp_path, monkeypatch
):
    from scripts.lib import github_release_assets as github

    local = tmp_path / "local"
    existing = tmp_path / "existing"
    local.write_bytes(b"same")
    existing.write_bytes(b"same")
    calls = []

    def gh(*args):
        calls.append((args[:2], [Path(item).name for item in args[2:]]))

    monkeypatch.setattr(github, "gh", gh)
    github.upload_missing(
        "v1.1.0", {"same": local}, {"same": existing}, validator.sha256
    )
    assert calls == []
    github.upload_missing(
        "v1.1.0",
        {"same": local, "missing": local},
        {"same": existing},
        validator.sha256,
    )
    assert calls == [(("upload", "v1.1.0"), ["missing"])]
    existing.write_bytes(b"conflict")
    with pytest.raises(ValueError, match="digest conflict"):
        github.upload_missing(
            "v1.1.0",
            {"same": local, "missing": local},
            {"same": existing},
            validator.sha256,
        )
    assert len(calls) == 1
