import importlib.util
import json
import sys

import bpy

add_on, saved = sys.argv[sys.argv.index("--") + 1 :]
spec = importlib.util.spec_from_file_location("lattice_live", add_on)
live = importlib.util.module_from_spec(spec)
spec.loader.exec_module(live)


def ask(call, **request):
    line = json.dumps({"protocol": live.PROTOCOL, "call": call, **request})
    return live.answered(line.encode())


def change(*changes, revision=None):
    now = revision or ask("scene")["ok"]["revision"]
    return ask("change", revision=now, changes=list(changes))


bpy.data.objects["Cube"].name = "큐브"
first = ask("scene")["ok"]
result = {
    "scene": first,
    "moved": change(
        {"op": "move", "name": "큐브", "to": [1, 2, 3]},
        {"op": "select", "names": ["Light", "큐브"]},
        {"op": "rotate", "name": "큐브", "to": [0, 0, 45]},
    ),
    "stale": change({"op": "frame", "frame": 2}, revision=first["revision"]),
    "half": change(
        {"op": "move", "name": "큐브", "to": [9, 9, 9]}, {"op": "show", "name": "없음"}
    ),
    "text": change({"op": "move", "name": "큐브", "to": [1, 2, "import os"]}),
    "code": ask("exec", code="1"),
    "broken": live.answered(b"{"),
    "after": ask("scene")["ok"],
    "rendered": ask("preview", side=99999, look="rendered", samples=99999),
    "engine": bpy.context.scene.render.engine,
    "samples": bpy.context.scene.cycles.samples,
}
scene = bpy.context.scene
scene.frame_end = 6
cube = bpy.data.objects["큐브"]
for frame, place in ((1, 0), (6, 3)):
    cube.location.x = place
    cube.keyframe_insert("location", frame=frame)
scene.render.resolution_x = 10
text = bpy.data.texts.new("start.py")
text.write("open('ran', 'w')")
text.use_module = True
image = bpy.data.images.new("벽", 4, 4)
image.source = "FILE"
image.filepath = "/tmp/lattice-no-such-folder/벽.png"
image.use_fake_user = True
bpy.ops.wm.save_as_mainfile(filepath=saved)
scene.camera = None
bpy.ops.wm.save_as_mainfile(filepath=saved.replace(".blend", "-empty.blend"))
print("RESULT " + json.dumps(result), flush=True)
