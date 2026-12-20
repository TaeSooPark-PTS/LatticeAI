import argparse
import json
import sys
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parent))


def main():
    import beacon
    import capsules
    import community
    import core
    import prism
    import strata
    from geometry import export_glb, normalize
    from validate_assets import VERSION, manifest, require

    require(bpy.app.version_string == VERSION, "Expected Blender " + VERSION)
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", required=True, type=Path)
    root = parser.parse_args(sys.argv[sys.argv.index("--") + 1 :]).output.resolve()
    root.mkdir(exist_ok=True, parents=True)
    for name, build in {
        "brain-core": core.build,
        "memory-prism": prism.build,
        "community-shell": community.build,
        "synapse-beacon": beacon.build,
        "chronicle-strata": strata.build,
        "source-capsule": capsules.source,
        "knowledge-node": capsules.node,
    }.items():
        bpy.ops.wm.read_factory_settings(use_empty=True)
        build()
        normalize()
        export_glb(root / (name + ".glb"))
    (root / "manifest.json").write_text(
        json.dumps(manifest(root), indent=2) + "\n", encoding="utf8"
    )


if __name__ == "__main__":
    main()
