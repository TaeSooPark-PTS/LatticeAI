import bpy

PALETTE = {
    "CortexCeramic": ((0.36, 0.66, 0.78), 0.19, 0.33),
    "SynapseAlloy": ((0.81, 0.45, 0.18), 0.82, 0.22),
    "MemoryMineral": ((0.055, 0.37, 0.48), 0.28, 0.18),
    "CoreEmission": ((0.04, 0.91, 0.79), 0.12, 0.16),
    "StrataStone": ((0.067, 0.14, 0.24), 0.48, 0.38),
    "CapsuleGlassTint": ((0.41, 0.75, 0.89), 0.12, 0.16),
    "NodeCrystal": ((0.22, 0.54, 0.98), 0.48, 0.21),
}


def material(name):
    if existing := bpy.data.materials.get(name):
        return existing
    color, metal, rough = PALETTE[name]
    mat = bpy.data.materials.new(name)
    shader = mat.node_tree.nodes.get("Principled BSDF")
    shader.inputs["Base Color"].default_value = (*color, 1)
    shader.inputs["Metallic"].default_value = metal
    shader.inputs["Roughness"].default_value = rough
    mat.diffuse_color = (*color, 1)
    if name == "CoreEmission":
        shader.inputs["Emission Color"].default_value = (*color, 1)
        shader.inputs["Emission Strength"].default_value = 2.4
    if name in {"MemoryMineral", "CapsuleGlassTint"}:
        shader.inputs["Alpha"].default_value = 0.53
        mat.surface_render_method = "BLENDED"
    return mat
