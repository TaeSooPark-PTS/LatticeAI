import bpy
import os

if bpy.app.version != (5, 3, 1):
    raise RuntimeError("unsupported Blender version")
bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.import_scene.gltf(filepath=os.path.abspath("graph.glb"))
bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath("graph.blend"), compress=True)
