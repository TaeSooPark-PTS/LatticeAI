from __future__ import annotations

import hashlib
import json
import sys
import tomllib
from pathlib import Path
from urllib.parse import quote


def inventory(path: Path) -> dict:
    data = path.read_bytes()
    packages = tomllib.loads(data.decode())["package"]
    if not packages:
        raise ValueError(f"Empty lockfile: {path}")
    components = []
    lookup: dict[str, list[str]] = {}
    for package in packages:
        name, version = package["name"], package["version"]
        source = package.get("source")
        key = f"{name} {version}"
        identity = f"{key} ({source})" if source else key
        ref = "cargo:" + quote(identity, safe="")
        for label in {name, key, identity}:
            lookup.setdefault(label, []).append(ref)
        component = {
            "type": "library",
            "name": name,
            "version": version,
            "bom-ref": ref,
        }
        if source:
            component["properties"] = [{"name": "cargo:source", "value": source}]
            if source == "registry+https://github.com/rust-lang/crates.io-index":
                component["purl"] = f"pkg:cargo/{quote(name)}@{quote(version)}"
        if "checksum" in package:
            component["hashes"] = [{"alg": "SHA-256", "content": package["checksum"]}]
        components.append(component)
    dependencies = []
    for package, component in zip(packages, components, strict=True):
        refs = []
        for dependency in package.get("dependencies", []):
            (target,) = lookup[dependency]
            refs.append(target)
        dependencies.append(
            {"ref": component["bom-ref"], "dependsOn": sorted(set(refs))}
        )
    return {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {
            "properties": [
                {"name": "cargo:lockfile", "value": str(path)},
                {"name": "cargo:sha256", "value": hashlib.sha256(data).hexdigest()},
            ]
        },
        "components": components,
        "dependencies": dependencies,
    }


if __name__ == "__main__":
    print(json.dumps(inventory(Path(sys.argv[1])), indent=2))
