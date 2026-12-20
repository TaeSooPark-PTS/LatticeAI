import argparse
import hashlib
import json
import math
import struct
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEFAULT = HERE.parents[1] / "frontend/src/assets/spatial"
BUDGET = json.loads((HERE / "asset_budget.json").read_text())
VERSION = "5.3.1"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def chunk(raw, start, expected):
    size, kind = struct.unpack_from("<I4s", raw, start)
    end = start + 8 + size
    require(kind == expected and size % 4 == 0 and end <= len(raw), "Invalid GLB chunk")
    return raw[start + 8 : end], end


def check_resources(item):
    if isinstance(item, dict):
        for key, value in item.items():
            require(
                key != "uri"
                and "texture" not in key.lower()
                and key not in {"images", "KHR_draco_mesh_compression"},
                f"Forbidden {key}",
            )
            check_resources(value)
    elif isinstance(item, list):
        for value in item:
            check_resources(value)


def parse_glb(raw):
    require(
        struct.unpack_from("<4sII", raw) == (b"glTF", 2, len(raw)), "Invalid GLB header"
    )
    header, end = chunk(raw, 12, b"JSON")
    data, end = chunk(raw, end, b"BIN\0")
    doc = json.loads(header)
    require(
        end == len(raw) and doc["asset"]["version"] == "2.0",
        "Invalid glTF version or length",
    )
    check_resources(doc)
    require(
        len(doc["buffers"]) == 1
        and 0 <= len(data) - doc["buffers"][0]["byteLength"] <= 3,
        "Invalid buffer",
    )
    return doc, data


def unpack(doc, data, index, kind):
    require(0 <= index < len(doc["accessors"]), "Missing accessor")
    acc = doc["accessors"][index]
    require(
        acc["type"] == kind and acc["count"] > 0 and "sparse" not in acc,
        "Invalid accessor",
    )
    code = ({5126: "fff"} if kind == "VEC3" else {5121: "B", 5123: "H", 5125: "I"})[
        acc["componentType"]
    ]
    fmt = struct.Struct("<" + code)
    require(0 <= acc["bufferView"] < len(doc["bufferViews"]), "Missing buffer view")
    view = doc["bufferViews"][acc["bufferView"]]
    offset = view.get("byteOffset", 0)
    start = acc.get("byteOffset", 0)
    stride = view.get("byteStride", fmt.size)
    length = view["byteLength"]
    require(
        view["buffer"] == 0
        and offset >= 0
        and offset + length <= doc["buffers"][0]["byteLength"],
        "Invalid view",
    )
    require(
        start >= 0
        and stride >= fmt.size
        and start + (acc["count"] - 1) * stride + fmt.size <= length,
        "Invalid stride",
    )
    return [
        fmt.unpack_from(data, offset + start + i * stride) for i in range(acc["count"])
    ]


def inspect(path):
    raw = path.read_bytes()
    doc, data = parse_glb(raw)
    points = []
    triangles = 0
    require(
        all(
            not {"matrix", "translation", "scale", "rotation"}.intersection(n)
            for n in doc["nodes"]
        ),
        "Unapplied transform",
    )
    require(
        sorted(n["mesh"] for n in doc["nodes"]) == list(range(len(doc["meshes"]))),
        "Expected unique static meshes",
    )
    for mesh in doc["meshes"]:
        for prim in mesh["primitives"]:
            require(
                prim.get("mode", 4) == 4
                and 0 <= prim["material"] < len(doc["materials"]),
                "Expected shaded triangles",
            )
            positions = unpack(doc, data, prim["attributes"]["POSITION"], "VEC3")
            indices = unpack(doc, data, prim["indices"], "SCALAR")
            require(
                len(indices) % 3 == 0 and max(indices)[0] < len(positions),
                "Invalid triangles",
            )
            triangles += len(indices) // 3
            points.extend(positions)
    require(all(math.isfinite(x) for p in points for x in p), "Nonfinite positions")
    bounds = {
        key: [fn(axis) for axis in zip(*points, strict=True)]
        for key, fn in [("min", min), ("max", max)]
    }
    require(
        all(
            -1.00001 <= a < 0 < b <= 1.00001 and abs(a + b) < 1e-5
            for a, b in zip(bounds["min"], bounds["max"], strict=True)
        ),
        "Unnormalized bounds",
    )
    cap = BUDGET[path.name]
    require(
        0 < triangles <= cap["triangles"] and len(raw) <= cap["bytes"],
        f"{path.name}: {triangles} triangles, {len(raw)} bytes exceeds {cap}",
    )
    return dict(
        file=path.name,
        bytes=len(raw),
        sha256=hashlib.sha256(raw).hexdigest(),
        triangles=triangles,
        meshes=len(doc["meshes"]),
        materials=len(doc["materials"]),
        bounds=bounds,
    )


def manifest(root):
    require(
        {p.name for p in root.glob("*.glb")} == set(BUDGET) and len(BUDGET) == 7,
        "Asset set mismatch",
    )
    assets = [inspect(root / name) for name in BUDGET]
    for key, total in [("triangles", 30460), ("bytes", 913408)]:
        require(sum(cap[key] for cap in BUDGET.values()) <= total, "Invalid cap total")
        require(sum(a[key] for a in assets) <= total, "Aggregate budget exceeded")
    return dict(
        schema="lattice.spatial-assets.v1", blender_version=VERSION, assets=assets
    )


def smoke_test(bpy):
    from tempfile import TemporaryDirectory

    import export_graph

    scene = {
        "nodes": [
            {
                "id": "a",
                "label": "A\n\x00\u202e" + "Ω" * 60,
                "position3d": {"x": 1, "y": 2, "z": 3},
                "community_id": "test",
                "community_index": 7,
            },
            {"id": "b", "position": [-1, 0, 1], "community_id": "test"},
            {"id": "c", "x": 0, "y": 1, "z": 1, "community_index": 1},
        ],
        "edges": [{"from": "a", "to": "b"}, {"source": "c", "target": "a"}],
        "retrieval_path": ["b", "c"],
        "community_hulls": [{"community_id": "test", "center": [0, 1, 2], "radius": 2}],
    }
    with TemporaryDirectory(dir="/tmp", prefix="lattice-graph-") as temp:
        source, blend, glb = (
            Path(temp) / name for name in ("scene.json", "graph.blend", "graph.glb")
        )
        source.write_text(json.dumps(scene), encoding="utf8")
        export_graph.main(
            ["--scene", str(source), "--blend", str(blend), "--glb", str(glb)]
        )
        doc, _ = parse_glb(glb.read_bytes())
        names = {n["name"] for n in doc["nodes"] if "mesh" in n}
        require(
            {"Connections", "RetrievalPath", "b", "c"} <= names,
            "Missing graph geometry",
        )
        bpy.ops.wm.open_mainfile(filepath=str(blend), use_scripts=False)
        root = bpy.context.scene.collection.children["LatticeAI"]
        groups = root.children["Knowledge"].children
        a, b = groups["Community_007"].objects
        if a["node_id"] != "a":
            a, b = b, a
        require(
            a.data == b.data == groups["Community_001"].objects[0].data, "Unshared data"
        )
        require(
            a["label"] == "A" + "Ω" * 47 and tuple(a.location) == (1, -3, 2),
            "Invalid label or coordinates",
        )
        require(
            bpy.context.scene.camera
            and len(root.children["StudioLights"].objects) == 2,
            "Missing studio",
        )
        require(len(root.children["CommunityShells"].objects) == 3, "Missing shells")
        for name, count in [("Connections", 2), ("RetrievalPath", 1)]:
            splines = root.children[name].objects[0].data.splines
            require(
                len(splines) == count and all(s.type == "BEZIER" for s in splines),
                "Invalid paths",
            )
        bpy.ops.wm.read_factory_settings(use_empty=True)
        bpy.ops.import_scene.gltf(filepath=str(glb))
        require(
            names <= {o.name for o in bpy.context.scene.objects},
            "GLB round trip failed",
        )
        bpy.ops.wm.read_factory_settings(use_empty=True)
    print("Graph BLEND and GLB round trip passed")


def reimport(bpy, root, assets):
    require(bpy.app.version_string == VERSION, "Expected Blender " + VERSION)
    for asset in assets:
        bpy.ops.wm.read_factory_settings(use_empty=True)
        bpy.ops.import_scene.gltf(filepath=str(root / asset["file"]))
        meshes = [obj.data for obj in bpy.context.scene.objects if obj.type == "MESH"]
        require(
            len(meshes) == asset["meshes"]
            and sum(len(m.loop_triangles) for m in meshes) == asset["triangles"],
            asset["file"] + " reimport mismatch",
        )
    print("Seven Blender reimports passed")
    smoke_test(bpy)


def main():
    bpy = sys.modules.get("bpy")
    args = sys.argv[1:]
    if bpy:
        sys.path.insert(0, str(HERE))
        args = args[args.index("--") + 1 :] if "--" in args else []
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", "--assets", type=Path, default=DEFAULT)
    root = parser.parse_args(args).output.resolve()
    actual = manifest(root)
    require(
        actual == json.loads((root / "manifest.json").read_text(encoding="utf8")),
        "Manifest or SHA-256 mismatch",
    )
    for asset in actual["assets"]:
        print(asset["file"], asset["bytes"], asset["triangles"], asset["sha256"])
    print("Binary validation passed")
    if bpy:
        reimport(bpy, root, actual["assets"])


if __name__ == "__main__":
    main()
