import importlib.util
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def test_cyclonedx_covers_every_locked_package_and_edge():
    spec = importlib.util.spec_from_file_location(
        "cargo_lock_sbom", ROOT / "scripts/cargo_lock_sbom.py"
    )
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    for folder in ("rust", "src-tauri", "plugins"):
        path = ROOT / folder / "Cargo.lock"
        packages = tomllib.loads(path.read_text(encoding="utf-8"))["package"]
        report = module.inventory(path)
        refs = {component["bom-ref"] for component in report["components"]}
        assert len(refs) == len(packages)
        assert report["bomFormat"] == "CycloneDX"
        for package, edge, component in zip(
            packages, report["dependencies"], report["components"], strict=True
        ):
            assert edge["ref"] == component["bom-ref"]
            assert set(edge["dependsOn"]) <= refs
            assert len(edge["dependsOn"]) == len(package.get("dependencies", []))
            if "checksum" in package:
                assert component["hashes"][0]["content"] == package["checksum"]


def test_windows_checksums_follow_verified_payload_and_installers():
    workflow = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
    windows = workflow.split("  windows-installer:", 1)[1]
    assert (
        windows.index("--no-bundle")
        < windows.index("sign_windows.ps1")
        < windows.index("stage-windows")
    )
    script = (ROOT / "scripts/sign_windows.ps1").read_text(encoding="utf-8")
    bundle = script.index("tauri.cmd bundle")
    assert script.index("Set-ReleaseSignature $binary") < bundle
    for installer in ("$setup", "$msi"):
        assert bundle < script.index(f"Set-ReleaseSignature {installer}")
    for gate in (
        "verify /pa /all /tw",
        "TimeStamperCertificate",
        "WINDOWS_CERT_SHA256",
        "WINDOWS_PUBLISHER",
        "finally",
        "-DeleteKey",
    ):
        assert gate in script
