from __future__ import annotations

import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def _read(rel: str) -> str:
    return (ROOT / rel).read_text(encoding="utf-8")


def _json(rel: str) -> dict:
    return json.loads(_read(rel))


def _canonical() -> str:
    from latticeai import __version__

    return __version__


def test_python_constants_agree():
    from lattice_brain import __version__ as brain_version
    from latticeai import __version__

    v = _canonical()
    assert __version__ == v
    assert brain_version == v


def test_pyproject_version_agrees():
    m = re.search(r'(?m)^version\s*=\s*"([^"]+)"', _read("pyproject.toml"))
    assert m, "version not found in pyproject.toml"
    assert m.group(1) == _canonical()


def test_package_json_versions_agree():
    v = _canonical()
    assert _json("package.json")["version"] == v
    assert _json("vscode-extension/package.json")["version"] == v
    assert _json("browser-extension/manifest.json")["version"] == v
    assert _json("src-tauri/tauri.conf.json")["version"] == v


def test_tauri_cargo_version_agrees():
    m = re.search(r'(?m)^version\s*=\s*"([^"]+)"', _read("src-tauri/Cargo.toml"))
    assert m, "version not found in src-tauri/Cargo.toml"
    assert m.group(1) == _canonical()


RUST_CRATES = (
    "lattice-agent",
    "lattice-auth",
    "lattice-backends",
    "lattice-chat",
    "lattice-computer",
    "lattice-core",
    "lattice-harness",
    "lattice-harness-api",
    "lattice-host",
    "lattice-ingest",
    "lattice-ipc",
    "lattice-jobs",
    "lattice-memory",
    "lattice-platform",
    "lattice-rag",
    "lattice-render",
    "lattice-retrieval",
    "lattice-sandbox",
)


def test_rust_crate_list_covers_every_workspace_member():
    members = re.search(r"(?ms)^members = \[(.*?)\]", _read("rust/Cargo.toml"))
    assert members, "members not found in rust/Cargo.toml [workspace]"
    declared = tuple(sorted(re.findall(r'"([^"]+)"', members.group(1))))
    assert declared == tuple(sorted(RUST_CRATES))


def test_rust_workspace_version_agrees():
    v = _canonical()
    m = re.search(r'(?m)^version\s*=\s*"([^"]+)"', _read("rust/Cargo.toml"))
    assert m, "version not found in rust/Cargo.toml [workspace.package]"
    assert m.group(1) == v
    for crate in RUST_CRATES:
        manifest = _read(f"rust/{crate}/Cargo.toml")
        assert "version.workspace = true" in manifest, (
            f"{crate} must inherit the workspace version, not declare its own"
        )


def test_rust_lockfiles_agree():
    v = _canonical()
    for lock in ("rust/Cargo.lock", "src-tauri/Cargo.lock"):
        text = _read(lock)
        for crate in RUST_CRATES:
            found = re.search(rf'name = "{crate}"\nversion = "([^"]+)"', text)
            assert found, f"{crate} not found in {lock}"
            assert found.group(1) == v, (
                f"{crate} in {lock} is {found.group(1)}, expected {v}"
            )


def test_npm_lockfiles_agree():
    v = _canonical()
    root_lock = _json("package-lock.json")
    assert root_lock["version"] == v
    assert root_lock["packages"][""]["version"] == v
    ext_lock = _json("vscode-extension/package-lock.json")
    assert ext_lock["version"] == v
    assert ext_lock["packages"][""]["version"] == v


def test_asset_manifest_version_agrees():
    assert _json("static/app/asset-manifest.json")["version"] == _canonical()


def test_no_stale_hardcoded_version_in_settings_view():
    app = _read("frontend/src/App.tsx")
    assert not re.search(r"v\d+\.\d+\.\d+(?! Release Candidate)", app), (
        "frontend shell must not hard-code a release version except the RC label; read runtime versions from /health"
    )


def _load_bump_version():
    import importlib.util

    path = ROOT / "scripts" / "bump_version.py"
    spec = importlib.util.spec_from_file_location("bump_version", path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def test_openapi_versions_and_bump_version_targets_agree(tmp_path, monkeypatch):
    v = _canonical()
    assert _json("frontend/openapi.json")["info"]["version"] == v

    envelope = _json("rust/fixtures/openapi/_envelope.json")
    assert envelope["spec_version"] == v
    assert envelope["spec"]["info"]["version"] == v

    fixture_paths = sorted((ROOT / "rust" / "fixtures" / "openapi").glob("*.json"))
    assert fixture_paths, "no OpenAPI fixtures found under rust/fixtures/openapi/"
    for fp in fixture_paths:
        rel = fp.relative_to(ROOT).as_posix()
        data = _json(rel)
        assert data["spec_version"] == v, (
            f"{rel} spec_version is {data.get('spec_version')}, expected {v}"
        )

    bump_mod = _load_bump_version()
    target_paths = {rel for rel, _kind, _spec in bump_mod.TARGETS}
    assert "frontend/openapi.json" in target_paths
    for fp in fixture_paths:
        rel = fp.relative_to(ROOT).as_posix()
        assert rel in target_paths, f"scripts/bump_version.py TARGETS is missing {rel}"

    assert bump_mod.bump(v, check=True) == 0

    (tmp_path / "frontend").mkdir(parents=True)
    (tmp_path / "rust" / "fixtures" / "openapi").mkdir(parents=True)
    (tmp_path / "frontend" / "openapi.json").write_text(
        json.dumps(
            {
                "info": {"title": "Lattice AI", "version": "1.0.0"},
                "openapi": "3.1.0",
                "paths": {},
            },
            sort_keys=True,
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )
    (tmp_path / "rust" / "fixtures" / "openapi" / "_envelope.json").write_text(
        json.dumps(
            {
                "family": "_envelope",
                "spec": {
                    "info": {"title": "Lattice AI", "version": "1.0.0"},
                    "openapi": "3.1.0",
                },
                "spec_version": "1.0.0",
            },
            sort_keys=True,
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )
    (tmp_path / "rust" / "fixtures" / "openapi" / "admin.json").write_text(
        json.dumps(
            {"family": "admin", "paths": {}, "spec_version": "1.0.0"},
            sort_keys=True,
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )
    (tmp_path / "rust" / "fixtures" / "openapi" / "_index.json").write_text(
        json.dumps(
            {
                "envelope": {"file": "_envelope.json", "sha256": "stale"},
                "fragments": [
                    {"family": "admin", "file": "admin.json", "sha256": "stale"}
                ],
                "spec_version": "1.0.0",
            },
            sort_keys=True,
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )
    monkeypatch.setattr(bump_mod, "REPO", tmp_path)
    assert bump_mod.bump("2.0.0", check=False) == 0
    assert bump_mod.bump("2.0.0", check=True) == 0
    bumped_env = json.loads(
        (tmp_path / "rust" / "fixtures" / "openapi" / "_envelope.json").read_text(
            encoding="utf-8"
        )
    )
    assert bumped_env["spec_version"] == "2.0.0"
    assert bumped_env["spec"]["info"]["version"] == "2.0.0"
    bumped_idx = json.loads(
        (tmp_path / "rust" / "fixtures" / "openapi" / "_index.json").read_text(
            encoding="utf-8"
        )
    )
    assert bumped_idx["spec_version"] == "2.0.0"
    assert bumped_idx["envelope"]["sha256"] != "stale"
    assert bumped_idx["fragments"][0]["sha256"] != "stale"
