import subprocess
from pathlib import Path

import pytest

from scripts.lib.release_signing import COMMAND_TIMEOUT, verify_signed_dmg

DEVELOPER_SIGNATURE = (
    "Authority=Developer ID Application: Example (TESTID)\n"
    "CodeDirectory v=20500 size=567 flags=0x10000(runtime) hashes=4+7\n"
)


@pytest.mark.parametrize(
    "stage", ["success", "attach", "app", "hardened", "gatekeeper", "staple"]
)
def test_verify_signed_dmg_cleanup_and_notarization(tmp_path, stage):
    calls = []

    def runner(command, timeout):
        assert timeout == COMMAND_TIMEOUT
        calls.append(command)
        if command[:2] == ["hdiutil", "attach"]:
            assert "-readonly" in command
            mount = Path(command[command.index("-mountpoint") + 1])
            (mount / "Lattice AI.app").mkdir()
            if stage == "attach":
                raise subprocess.TimeoutExpired(command, timeout)
        if command[:2] == ["xcrun", "stapler"] and stage == "staple":
            raise subprocess.CalledProcessError(1, command)
        if (
            command[:2] == ["spctl", "--assess"]
            and "--type" in command
            and "execute" in command
            and stage == "gatekeeper"
        ):
            raise subprocess.CalledProcessError(1, command)
        if command[:2] == ["codesign", "--display"] and command[-1].endswith(".app"):
            if stage == "app":
                return "Signature=adhoc"
            if stage == "hardened":
                return DEVELOPER_SIGNATURE.replace("runtime", "adhoc")
        return DEVELOPER_SIGNATURE

    args = {"require_notarized": True, "runner": runner, "platform": "darwin"}
    dmg = tmp_path / "sample.dmg"
    if stage == "success":
        verify_signed_dmg(dmg, **args)
        assert any(cmd[:3] == ["xcrun", "stapler", "validate"] for cmd in calls)
        assert sum(cmd[0] == "spctl" for cmd in calls) == 2
    else:
        with pytest.raises((ValueError, subprocess.SubprocessError)):
            verify_signed_dmg(dmg, **args)
    if stage != "staple":
        assert calls[-1][:3] == ["hdiutil", "detach", "-force"]
        assert not Path(calls[-1][-1]).exists()


def test_signed_dmg_requires_macos(tmp_path):
    with pytest.raises(ValueError, match="requires macOS"):
        verify_signed_dmg(tmp_path / "sample.dmg", platform="linux")
