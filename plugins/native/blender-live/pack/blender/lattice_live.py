import base64
import hashlib
import json
import math
import os
import socket
import stat
import tempfile

import bpy

bl_info = {
    "name": "Lattice AI Live Link",
    "author": "Lattice AI",
    "version": (1, 0, 0),
    "blender": (4, 2, 0),
    "location": "Preferences > Add-ons",
    "description": "Shares the scene and the selection with Lattice AI on this computer",
    "category": "System",
}

PROTOCOL = "lattice.blender.v1"
MAX_REQUEST = 1024 * 1024
MAX_ANSWER = 24 * 1024 * 1024
MAX_OBJECTS = 5000
MAX_SIDE = 640
MAX_SAMPLES = 16
MAX_SECONDS = 10
MAX_CLIENTS = 4
TURN = 0.05


class Refused(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


def folder():
    return "/tmp/lattice-blender-%d" % os.getuid()


def numbers(values):
    return [round(float(value), 6) for value in values]


def describe(item):
    data = item.data
    mesh = item.type == "MESH" and data is not None
    return {
        "name": item.name,
        "kind": item.type.lower(),
        "parent": item.parent.name if item.parent else None,
        "collections": sorted(group.name for group in item.users_collection),
        "location": numbers(item.location),
        "rotation": numbers(math.degrees(angle) for angle in item.rotation_euler),
        "scale": numbers(item.scale),
        "size": numbers(item.dimensions),
        "selected": bool(item.select_get()),
        "visible": bool(item.visible_get()),
        "materials": [
            slot.material.name for slot in item.material_slots if slot.material
        ],
        "vertices": len(data.vertices) if mesh else 0,
        "faces": len(data.polygons) if mesh else 0,
    }


def scene_now():
    scene = bpy.context.scene
    layer = bpy.context.view_layer
    members = sorted(layer.objects, key=lambda item: item.name)
    active = layer.objects.active
    found = {
        "file": os.path.basename(bpy.data.filepath),
        "scene": scene.name,
        "frame": scene.frame_current,
        "first_frame": scene.frame_start,
        "last_frame": scene.frame_end,
        "mode": bpy.context.mode.lower(),
        "active": active.name if active else None,
        "camera": scene.camera.name if scene.camera else None,
        "objects": [describe(item) for item in members[:MAX_OBJECTS]],
        "left_out": max(0, len(members) - MAX_OBJECTS),
    }
    text = json.dumps(found, sort_keys=True, ensure_ascii=False)
    found["revision"] = hashlib.sha256(text.encode()).hexdigest()[:32]
    return found


def triple(value, limit):
    if not isinstance(value, list) or len(value) != 3:
        raise Refused("invalid_input", "three numbers are needed")
    found = []
    for number in value:
        if isinstance(number, bool) or not isinstance(number, (int, float)):
            raise Refused("invalid_input", "three numbers are needed")
        if not math.isfinite(number) or abs(number) > limit:
            raise Refused("invalid_input", "a number is out of range")
        found.append(float(number))
    return found


def planned(change):
    kind = change.get("op")
    layer = bpy.context.view_layer
    if kind == "frame":
        frame = change.get("frame")
        if (
            isinstance(frame, bool)
            or not isinstance(frame, int)
            or abs(frame) > 1000000
        ):
            raise Refused("invalid_input", "the frame is out of range")
        return lambda: bpy.context.scene.frame_set(frame)
    if kind == "select":
        items = [found(name) for name in change.get("names", [])]

        def select():
            for item in layer.objects:
                item.select_set(item in items)
            layer.objects.active = items[-1] if items else None

        return select
    item = found(change.get("name"))
    if kind == "move":
        location = triple(change.get("to"), 1e6)
        return lambda: setattr(item, "location", location)
    if kind == "rotate":
        if item.rotation_mode in {"QUATERNION", "AXIS_ANGLE"}:
            raise Refused("unsupported", "%s does not turn by three angles" % item.name)
        angles = [math.radians(angle) for angle in triple(change.get("to"), 36000)]
        return lambda: setattr(item, "rotation_euler", angles)
    if kind == "scale":
        scale = triple(change.get("to"), 1e4)
        return lambda: setattr(item, "scale", scale)
    if kind == "show":
        shown = change.get("shown") is True
        return lambda: item.hide_set(not shown)
    if kind == "camera":
        if item.type != "CAMERA":
            raise Refused("invalid_input", "%s is not a camera" % item.name)
        return lambda: setattr(bpy.context.scene, "camera", item)
    raise Refused("unsupported", "this change is not known")


def found(name):
    item = bpy.context.view_layer.objects.get(name) if isinstance(name, str) else None
    if item is None:
        raise Refused("not_found", "there is no object %s" % name)
    return item


def change(request):
    now = scene_now()
    if request.get("revision") != now["revision"]:
        raise Refused("conflict", "the scene has changed since it was read")
    if now["mode"] != "object":
        raise Refused("conflict", "Blender is in another mode than the object mode")
    steps = [planned(item) for item in request.get("changes", [])]
    for step in steps:
        step()
    bpy.context.view_layer.update()
    bpy.ops.ed.undo_push(message="Lattice AI")
    return scene_now()


def preview(request):
    scene = bpy.context.scene
    if scene.camera is None:
        raise Refused("not_found", "the scene has no camera")
    render = scene.render
    image = render.image_settings
    if hasattr(image, "media_type"):
        image_fields = [
            "media_type",
            "file_format",
            "color_mode",
            "color_depth",
            "compression",
        ]
    else:
        image_fields = ["file_format", "color_mode", "color_depth", "compression"]
    kept = [
        (render, name, getattr(render, name))
        for name in (
            "engine",
            "resolution_x",
            "resolution_y",
            "resolution_percentage",
            "filepath",
            "use_border",
            "use_compositing",
            "use_sequencer",
            "use_file_extension",
        )
    ]
    kept += [(image, name, getattr(image, name)) for name in image_fields]
    side = max(16, min(int(request.get("side", 480)), MAX_SIDE))
    samples = max(1, min(int(request.get("samples", 8)), MAX_SAMPLES))
    ratio = render.resolution_y / max(1, render.resolution_x)
    width, height = (side, side * ratio) if ratio <= 1 else (side / ratio, side)
    handle, path = tempfile.mkstemp(suffix=".png")
    os.close(handle)
    try:
        if request.get("look") == "rendered":
            render.engine = "CYCLES"
            cycles = scene.cycles
            for name, value in (
                ("samples", samples),
                ("time_limit", MAX_SECONDS),
                ("device", "CPU"),
                ("use_adaptive_sampling", True),
            ):
                kept.append((cycles, name, getattr(cycles, name)))
                setattr(cycles, name, value)
        else:
            render.engine = "BLENDER_WORKBENCH"
        render.resolution_x = max(16, round(width))
        render.resolution_y = max(16, round(height))
        render.resolution_percentage = 100
        render.use_border = False
        render.use_compositing = False
        render.use_sequencer = False
        render.filepath = path
        if hasattr(image, "media_type"):
            image.media_type = "IMAGE"
        image.file_format = "PNG"
        image.color_mode = "RGB"
        image.color_depth = "8"
        bpy.ops.render.render(write_still=True)
        with open(path, "rb") as file:
            data = file.read()
    finally:
        for owner, name, value in kept:
            setattr(owner, name, value)
        os.unlink(path)
    if not data:
        raise Refused("unavailable", "Blender made no picture")
    return {
        "png": base64.b64encode(data).decode(),
        "width": max(16, round(width)),
        "height": max(16, round(height)),
        "revision": scene_now()["revision"],
    }


def answer(request):
    if request.get("protocol") != PROTOCOL:
        raise Refused("unsupported", "the add-on and the pack have different versions")
    calls = {"scene": lambda _: scene_now(), "change": change, "preview": preview}
    call = calls.get(request.get("call"))
    if call is None:
        raise Refused("unsupported", "this request is not known")
    return call(request)


def answered(line):
    try:
        request = json.loads(line)
        if not isinstance(request, dict):
            raise ValueError("no object")
        return {"ok": answer(request)}
    except Refused as error:
        return {"error": {"code": error.code, "message": str(error)}}
    except (ValueError, TypeError, AttributeError):
        return {"error": {"code": "invalid_input", "message": "the request is broken"}}
    except RuntimeError as error:
        return {"error": {"code": "unavailable", "message": str(error)[:500]}}


class Link:
    def __init__(self):
        self.path = None
        self.listener = None
        self.clients = {}

    def open(self):
        place = folder()
        os.makedirs(place, mode=0o700, exist_ok=True)
        state = os.lstat(place)
        if (
            not stat.S_ISDIR(state.st_mode)
            or state.st_uid != os.getuid()
            or state.st_mode & 0o077
        ):
            raise RuntimeError("the folder %s belongs to somebody else" % place)
        self.path = os.path.join(place, "live.sock")
        if os.path.lexists(self.path):
            probe = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                probe.connect(self.path)
            except OSError:
                os.unlink(self.path)
            else:
                self.path = None
                raise RuntimeError(
                    "another Blender is already connected with Lattice AI"
                )
            finally:
                probe.close()
        self.listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listener.setblocking(False)
        self.listener.bind(self.path)
        os.chmod(self.path, 0o600)
        self.listener.listen(MAX_CLIENTS)

    def close(self):
        for client in list(self.clients):
            self.drop(client)
        if self.listener is not None:
            self.listener.close()
            self.listener = None
        if self.path is not None and os.path.lexists(self.path):
            os.unlink(self.path)
        self.path = None

    def drop(self, client):
        self.clients.pop(client, None)
        client.close()

    def turn(self):
        if self.listener is None:
            return
        while len(self.clients) < MAX_CLIENTS:
            try:
                client, _ = self.listener.accept()
            except BlockingIOError:
                break
            client.setblocking(False)
            self.clients[client] = [bytearray(), bytearray()]
        for client in list(self.clients):
            try:
                self.serve(client)
            except BlockingIOError:
                continue
            except OSError:
                self.drop(client)

    def serve(self, client):
        incoming, outgoing = self.clients[client]
        if not outgoing:
            data = client.recv(65536)
            if not data or len(incoming) + len(data) > MAX_REQUEST:
                self.drop(client)
                return
            incoming += data
            end = incoming.find(b"\n")
            if end < 0:
                return
            line = bytes(incoming[:end])
            del incoming[: end + 1]
            text = json.dumps(answered(line), ensure_ascii=False).encode()
            if len(text) > MAX_ANSWER:
                text = b'{"error":{"code":"limit_exceeded","message":"the answer is too large"}}'
            outgoing += text + b"\n"
        while outgoing:
            del outgoing[: client.send(outgoing[:1048576])]


link = Link()


def tick():
    link.turn()
    return TURN


def register():
    link.open()
    bpy.app.timers.register(tick, persistent=True)


def unregister():
    if bpy.app.timers.is_registered(tick):
        bpy.app.timers.unregister(tick)
    link.close()


if __name__ == "__main__":
    register()
