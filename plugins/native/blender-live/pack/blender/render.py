import json
import os
import sys

import bpy

job = json.loads(sys.argv[sys.argv.index("--") + 1])
scene = bpy.context.scene
if scene.camera is None:
    print("LATTICE no-camera", flush=True)
    sys.exit(3)
for item in [*bpy.data.images, *bpy.data.libraries, *bpy.data.fonts, *bpy.data.sounds]:
    outside = (
        getattr(item, "packed_file", None) is None
        and getattr(item, "source", "FILE") == "FILE"
    )
    if outside and item.filepath and item.filepath != "<builtin>":
        print(
            "LATTICE missing " + json.dumps(os.path.basename(item.filepath)), flush=True
        )
render = scene.render
render.engine = "CYCLES"
scene.cycles.device = "CPU"
scene.cycles.samples = job["samples"]
scene.cycles.use_adaptive_sampling = True
scene.cycles.seed = 0
render.use_persistent_data = True
render.threads_mode = "FIXED"
render.threads = job["threads"]
render.resolution_x = job["width"]
render.resolution_y = job["height"]
render.resolution_percentage = 100
render.use_border = False
render.use_sequencer = False
for name in dir(render):
    if name.startswith("use_stamp"):
        setattr(render, name, False)
image = render.image_settings
if hasattr(image, "media_type"):
    image.media_type = "IMAGE"
image.file_format = "PNG"
image.color_mode = "RGBA" if render.film_transparent else "RGB"
image.color_depth = "8"
for frame in job["frames"]:
    scene.frame_set(frame)
    part = os.path.join(job["folder"], "part.png")
    render.filepath = part
    bpy.ops.render.render(write_still=True)
    os.replace(part, os.path.join(job["folder"], "%06d.png" % frame))
    print("LATTICE frame %d" % frame, flush=True)
