from math import cos, sin, tau

import bmesh
import bpy
from materials import material
from mathutils import Matrix, Vector


def mesh(name, mat, vertices, faces, *, bevel=0, segments=1, smooth=False, ratio=1):
    data = bpy.data.meshes.new(name)
    data.from_pydata(vertices, [], faces)
    bm = bmesh.new()
    bm.from_mesh(data)
    bmesh.ops.recalc_face_normals(bm, faces=list(bm.faces))
    if bevel:
        bmesh.ops.bevel(
            bm,
            geom=list(bm.edges),
            offset=bevel,
            segments=segments,
            affect="EDGES",
            clamp_overlap=True,
        )
        bmesh.ops.recalc_face_normals(bm, faces=list(bm.faces))
    for face in bm.faces:
        face.smooth = smooth
    bm.to_mesh(data)
    bm.free()
    data.materials.append(material(mat))
    obj = bpy.data.objects.new(name, data)
    bpy.context.scene.collection.objects.link(obj)
    if ratio < 1:
        mod = obj.modifiers.new("Reduce", "DECIMATE")
        mod.ratio = ratio
        with bpy.context.temp_override(object=obj, active_object=obj):
            bpy.ops.object.modifier_apply(modifier=mod.name)
    return obj


def loft(name, mat, rows, *, closed=False, **kwargs):
    n = len(rows[0])
    vertices = [v for row in rows for v in row]
    faces = []
    for i in range(len(rows) if closed else len(rows) - 1):
        a, b = i * n, (i + 1) * n % len(vertices)
        for j in range(n):
            k = (j + 1) % n
            faces.append((a + j, a + k, b + k, b + j))
    if not closed:
        faces.extend(
            [tuple(reversed(range(n))), tuple(range(len(vertices) - n, len(vertices)))]
        )
    return mesh(name, mat, vertices, faces, **kwargs)


def angles(count):
    return [tau * i / count for i in range(count)]


def lathe(name, mat, profile, count, **kwargs):
    return loft(
        name,
        mat,
        [[(r * cos(a), r * sin(a), z) for a in angles(count)] for z, r in profile],
        **kwargs,
    )


def tube(name, mat, points, width, sides=6, closed=False):
    path = list(map(Vector, points))
    rows = []
    previous = normal = None
    for i, p in enumerate(path):
        before = path[i - 1] if i or closed else p
        after = path[(i + 1) % len(path)] if closed or i + 1 < len(path) else p
        tangent = (after - before).normalized()
        normal = (
            tangent.orthogonal().normalized()
            if previous is None
            else previous.rotation_difference(tangent) @ normal
        )
        previous = tangent
        cross = tangent.cross(normal)
        r = width(i / (len(path) - 1)) if callable(width) else width
        rows.append([p + r * (normal * cos(a) + cross * sin(a)) for a in angles(sides)])
    return loft(name, mat, rows, closed=closed, smooth=True)


def ring(name, mat, radius, z, width, count=32, sides=6):
    return loft(
        name,
        mat,
        [
            [
                (
                    (radius + width * cos(b)) * cos(a),
                    (radius + width * cos(b)) * sin(a),
                    z + width * sin(b),
                )
                for b in angles(sides)
            ]
            for a in angles(count)
        ],
        closed=True,
        smooth=True,
    )


def normalize():
    bpy.context.view_layer.update()
    objects = list(bpy.context.scene.objects)
    points = [
        obj.matrix_world @ vertex.co for obj in objects for vertex in obj.data.vertices
    ]
    lo, hi = (Vector([fn(p[i] for p in points) for i in range(3)]) for fn in (min, max))
    transform = Matrix.Scale(2 / max(hi - lo), 4) @ Matrix.Translation(-(hi + lo) / 2)
    for obj in objects:
        obj.data.transform(transform @ obj.matrix_world)
        obj.matrix_world = Matrix.Identity(4)


def export_glb(path):
    result = bpy.ops.export_scene.gltf(
        filepath=str(path),
        export_format="GLB",
        export_yup=True,
        export_apply=True,
        export_materials="EXPORT",
        export_image_format="NONE",
        export_draco_mesh_compression_enable=False,
        export_texcoords=False,
        export_extras=True,
    )
    if "FINISHED" not in result:
        raise RuntimeError(f"Export failed for {path}")
