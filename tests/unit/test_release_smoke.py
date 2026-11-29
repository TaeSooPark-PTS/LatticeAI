import json

import pytest

from scripts import release_smoke
from scripts.validate_release_artifacts import NPM_SMOKE_ENTRIES, expected_names
from tests.unit.test_release_artifacts import VERSION, write_tar


@pytest.mark.parametrize(
    "case", ["valid", "missing", "duplicate", "wrong-version", "wrong-name"]
)
def test_npm_tarball_smoke_checks_exact_identity_and_assets(tmp_path, case):
    manifest = {
        "name": "wrong" if case == "wrong-name" else "ltcai",
        "version": "0.0.0" if case == "wrong-version" else VERSION,
    }
    entries = [("package/package.json", json.dumps(manifest).encode())]
    entries += [(name, b"content") for name in NPM_SMOKE_ENTRIES]
    if case == "missing":
        entries.pop()
    if case == "duplicate":
        entries.append(entries[-1])
    write_tar(tmp_path / expected_names(VERSION)["tgz"], entries)
    if case == "valid":
        release_smoke.smoke_npm_tgz(VERSION, tmp_path)
    else:
        with pytest.raises(SystemExit):
            release_smoke.smoke_npm_tgz(VERSION, tmp_path)
