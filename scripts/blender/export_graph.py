import argparse
import json
import math
import sys
from pathlib import Path

import bpy
from mathutils import Vector

sys.path.insert(0, str(Path(__file__).resolve().parent))


def label(value):
    return "".join(c for c in str(value) if c.isprintable()).strip()[:48] or "Node"


def number(value):
    if type(value) not in (int, float) or not math.isfinite(value) or abs(value) > 1e7:
        raise ValueError("Invalid spatial number")
    return value


def position(value):
    x, y, z = (value[k] for k in "xyz") if isinstance(value, dict) else value
    return Vector((number(x), -number(z), number(y)))


def collection(parent, name):
    child = bpy.data.collections.new(name)
    parent.children.link(child)
    return child


def instance(parent, name, data, point, size=1):
    if number(size) <= 0:
        raise ValueError("Expected positive size")
    obj = bpy.data.objects.new(name, data)
    parent.objects.link(obj)
    obj.location = point
    obj.scale = (size,) * 3
    return obj


def groups_for(nodes, hulls):
    groups = {}
    for item in [*hulls, *nodes]:
        key = item.get("community_id")
        index = item.get("community_index")
        if index is not None:
            if type(index) is not int or not 0 <= index <= 4294967295:
                raise ValueError("Invalid community index")
            if key is not None and groups.setdefault(key, index) != index:
                raise ValueError("Conflicting community index")
    used = {item.get("community_index") for item in [*nodes, *hulls]}
    next_index = 0
    for item in [*hulls, *nodes]:
        key = item.get("community_id")
        if key not in groups and item.get("community_index") is None:
            while next_index in used:
                next_index += 1
            groups[key] = next_index
            next_index += 1
    return groups


def group_index(item, groups):
    index = item.get("community_index")
    return groups[item.get("community_id")] if index is None else index


def node_position(item):
    return position(item.get("position3d") or item.get("position") or item)


def add_nodes(parent, nodes, groups, unit):
    import capsules

    prototype = capsules.node()
    data = prototype.data
    bpy.data.objects.remove(prototype, do_unlink=True)
    collections = {}
    objects = {}
    for item in nodes:
        key = item["id"]
        if not isinstance(key, str) or not key or key in objects or "\x00" in key:
            raise ValueError("Expected unique node ID")
        group = item.get("community_id")
        index = group_index(item, groups)
        if index not in collections:
            collections[index] = collection(parent, f"Community_{index:03d}")
        point = node_position(item)
        title = label(item.get("label") or item.get("title") or key)
        obj = instance(collections[index], title, data, point, item.get("radius", unit))
        obj["label"] = title
        obj["node_id"] = key
        obj["community_index"] = index
        if group is not None:
            obj["community_id"] = str(group)
        objects[key] = obj
    return objects


def add_shells(parent, hulls, groups):
    from geometry import ring

    prototype = ring("Hull", "MemoryMineral", 1, 0, 0.008, 48, 5)
    data = prototype.data
    bpy.data.objects.remove(prototype, do_unlink=True)
    for hull in hulls:
        index = group_index(hull, groups)
        for axis in range(3):
            obj = instance(
                parent,
                f"Shell_{index:03d}",
                data,
                position(hull["center"]),
                hull["radius"],
            )
            if axis:
                obj.rotation_euler[axis - 1] = math.pi / 2


def add_paths(parent, edges, objects, unit, active):
    from materials import material

    if not edges:
        return
    curve = bpy.data.curves.new(parent.name, "CURVE")
    curve.dimensions = "3D"
    curve.resolution_u = 8
    curve.bevel_depth = unit * (0.12 if active else 0.043)
    curve.bevel_resolution = 1
    curve.materials.append(material("CoreEmission" if active else "SynapseAlloy"))
    instance(parent, parent.name, curve, (0, 0, 0))
    for edge in edges:
        if isinstance(edge, dict):
            start, end = (
                edge.get("source", edge.get("from")),
                edge.get("target", edge.get("to")),
            )
        else:
            start, end = edge
        if start not in objects or end not in objects:
            raise ValueError("Unknown edge endpoint")
        a, b = objects[start].location, objects[end].location
        spline = curve.splines.new("BEZIER")
        if (b - a).length < 1e-6:
            coords = [
                a,
                a + Vector((unit * 2, 0, unit)),
                a + Vector((0, 0, unit * 3)),
                a - Vector((unit * 2, 0, -unit)),
                a,
            ]
        else:
            delta = b - a
            bend = (
                delta.orthogonal().normalized()
                * delta.length
                * (0.14 if active else 0.06)
            )
            coords = [a, (a + b) * 0.5 + bend, b]
        spline.bezier_points.add(len(coords) - 1)
        for p, co in zip(spline.bezier_points, coords, strict=True):
            p.co = co
            p.handle_left_type = p.handle_right_type = "AUTO"


def studio(root, center, span):
    scene = bpy.context.scene
    cameras = collection(root, "Cameras")
    lights = collection(root, "StudioLights")
    environment = collection(root, "Environment")
    focus = instance(environment, "Focus", None, center)
    focus.empty_display_size = span * 0.02
    scene.world = bpy.data.worlds.new("Midnight")
    scene.world.color = (0.009, 0.016, 0.035)
    camera = bpy.data.cameras.new("Overview")
    scene.camera = instance(
        cameras, "Overview", camera, center + Vector((1, -2.7, 1)) * span
    )
    scene.camera.rotation_euler = (
        (center - scene.camera.location).to_track_quat("-Z", "Y").to_euler()
    )
    camera.type = "ORTHO"
    camera.ortho_scale = span * 2.3
    camera.clip_start = span * 0.001
    camera.clip_end = span * 10
    for name, direction, color in [
        ("Key", (1, -1, 2), (1, 0.88, 0.72)),
        ("Rim", (-1, 1, 1), (0.38, 0.8, 1)),
    ]:
        light = bpy.data.lights.new(name, "AREA")
        light.energy = span**2 * 110
        light.size = span
        light.color = color
        obj = instance(lights, name, light, center + Vector(direction) * span)
        obj.rotation_euler = (center - obj.location).to_track_quat("-Z", "Y").to_euler()


def build(scene):
    nodes = scene["nodes"]
    hulls = scene.get("community_hulls", scene.get("communities", []))
    edges = scene.get("edges", [])
    path = scene.get("retrieval_path", [])
    retrieval = list(scene.get("retrieval_edges", []))
    if path and isinstance(path[0], str):
        retrieval.extend(zip(path[:-1], path[1:], strict=True))
    else:
        retrieval.extend(path)
    if (
        not 1 <= len(nodes) <= 10000
        or len(edges) + len(retrieval) > 50000
        or len(hulls) > 10000
    ):
        raise ValueError("Invalid scene size")
    groups = groups_for(nodes, hulls)
    points = [node_position(n) for n in nodes]
    for h in hulls:
        points.extend(
            position(h["center"]) + Vector((number(h["radius"]) * s,) * 3)
            for s in (-1, 1)
        )
    lo, hi = (
        Vector(fn(axis) for axis in zip(*points, strict=True)) for fn in (min, max)
    )
    span = max((hi - lo).length, 1)
    unit = span * min(0.04, 0.16 / math.sqrt(len(nodes)))
    bpy.ops.wm.read_factory_settings(use_empty=True)
    root = collection(bpy.context.scene.collection, "LatticeAI")
    objects = add_nodes(collection(root, "Knowledge"), nodes, groups, unit)
    add_paths(collection(root, "Connections"), edges, objects, unit, False)
    add_paths(collection(root, "RetrievalPath"), retrieval, objects, unit, True)
    add_shells(collection(root, "CommunityShells"), hulls, groups)
    studio(root, (lo + hi) / 2, span)


def main(argv):
    from geometry import export_glb

    parser = argparse.ArgumentParser()
    parser.add_argument("--scene", type=Path, required=True)
    parser.add_argument("--blend", type=Path, required=True)
    parser.add_argument("--glb", type=Path)
    args = parser.parse_args(argv)
    if args.blend.suffix != ".blend" or (args.glb and args.glb.suffix != ".glb"):
        raise ValueError("Invalid output extension")
    paths = [p.resolve() for p in (args.scene, args.blend, args.glb) if p]
    if len(paths) != len(set(paths)):
        raise ValueError("Scene and outputs must be distinct")
    if args.scene.stat().st_size > 64 * 1024 * 1024:
        raise ValueError("Scene too large")
    build(json.loads(args.scene.read_text(encoding="utf8")))
    bpy.context.preferences.filepaths.save_version = 0
    if "FINISHED" not in bpy.ops.wm.save_as_mainfile(
        filepath=str(args.blend.resolve()), compress=True
    ):
        raise RuntimeError("Failed saving Blender scene")
    if args.glb:
        export_glb(args.glb.resolve())


if __name__ == "__main__":
    main(sys.argv[sys.argv.index("--") + 1 :])
