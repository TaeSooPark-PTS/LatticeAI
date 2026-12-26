import importlib
import json
import subprocess
import sys
import time

import gi

gi.require_version("Atspi", "2.0")
Atspi, Gio, GLib = (
    importlib.import_module(f"gi.repository.{name}")
    for name in ("Atspi", "Gio", "GLib")
)

SHELL = "org.gnome.Shell"
BACKEND = "org.freedesktop.impl.portal.desktop.lattice"
DESKTOP = "/org/freedesktop/portal/desktop"
SHORTCUTS = "org.freedesktop.impl.portal.GlobalShortcuts"
INTERFACE = """
<node><interface name='org.freedesktop.impl.portal.GlobalShortcuts'>
<method name='CreateSession'>
<arg type='o' direction='in'/><arg type='o' direction='in'/><arg type='s' direction='in'/>
<arg type='a{sv}' direction='in'/>
<arg type='u' direction='out'/><arg type='a{sv}' direction='out'/>
</method>
<method name='BindShortcuts'>
<arg type='o' direction='in'/><arg type='o' direction='in'/><arg type='a(sa{sv})' direction='in'/>
<arg type='s' direction='in'/><arg type='a{sv}' direction='in'/>
<arg type='u' direction='out'/><arg type='a{sv}' direction='out'/>
</method>
<signal name='Activated'>
<arg type='o'/><arg type='s'/><arg type='t'/><arg type='a{sv}'/>
</signal>
<signal name='Deactivated'>
<arg type='o'/><arg type='s'/><arg type='t'/><arg type='a{sv}'/>
</signal>
<property name='version' type='u' access='read'/>
</interface></node>
"""
DEVICES = """
const seat = imports.gi.Clutter.get_default_backend().get_default_seat();
global.latticeHand = global.latticeHand || seat.create_virtual_device(0);
"""


DIALOGS = ("share", "watch", "refuse")


def say(*words):
    print(*words, flush=True)


def rest(seconds):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        while GLib.MainContext.default().iteration(False):
            pass
        time.sleep(0.01)


class Person:
    def __init__(self, bus):
        self.bus = bus
        self.key = None
        for _ in range(50):
            try:
                self.shell(DEVICES + "Main.overview.hide(); 0")
                break
            except GLib.Error:
                rest(0.1)

    def shell(self, script):
        given = GLib.Variant("(s)", (script,))
        done, answer = self.bus.call_sync(
            SHELL, "/org/gnome/Shell", SHELL, "Eval", given, None, 0, 5000, None
        ).unpack()
        if not done:
            raise RuntimeError(answer)
        return json.loads(answer) if answer else None

    def window(self, title, act):
        for _ in range(30):
            if self.shell(
                "global.get_window_actors().map(a => a.meta_window)"
                f".filter(w => w.title === {json.dumps(title)})"
                f".map(w => {{ {act} }}).length"
            ):
                return
            rest(0.1)
        raise RuntimeError(f"no window named {title}")

    def scale(self):
        context = "imports.gi.St.ThemeContext.get_for_stage(global.stage)"
        return self.shell(f"{context}.scale_factor")

    def place(self, title, *frame):
        x, y, width, height = (side * self.scale() for side in frame)
        for _ in range(20):
            self.window(
                title, f"w.move_resize_frame(true, {x}, {y}, {width}, {height});"
            )
            rest(0.2)
            found = self.shell(
                "global.get_window_actors().map(a => a.meta_window)"
                f".filter(w => w.title === {json.dumps(title)})"
                ".map(w => w.get_frame_rect()).map(r => [r.x, r.y, r.width])[0]"
            )
            if found == [x, y, width]:
                rest(0.3)
                return
        raise RuntimeError("the window does not move")

    def move(self, x, y):
        now = "imports.gi.GLib.get_monotonic_time()"
        self.shell(f"global.latticeHand.notify_absolute_motion({now}, {x}, {y}); 0")

    def click(self, x, y):
        self.move(x - 3, y)
        rest(0.2)
        self.move(x, y)
        for down in (1, 0):
            rest(0.1)
            now = "imports.gi.GLib.get_monotonic_time()"
            self.shell(f"global.latticeHand.notify_button({now}, 1, {down}); 0")

    def program(self):
        desk = Atspi.get_desktop(0)
        # WHY: what was read before the dialog opened would hide it for good.
        desk.clear_cache()
        for index in range(desk.get_child_count()):
            try:
                program = desk.get_child_at_index(index)
                if program and "portal-gnome" in (program.get_name() or ""):
                    return program
            except GLib.Error:
                # WHY: a program that has ended stays in the list for a while.
                continue
        return None

    def dialog(self):
        for _ in range(30):
            try:
                program = self.program()
                if program:
                    program.clear_cache()
                if program and program.get_child_count():
                    rest(0.4)
                    if self.find(program, "push button", "Cancel"):
                        return program
            except GLib.Error:
                pass
            rest(0.1)
        raise RuntimeError(f"no dialog but {self.tree()}")

    def tree(self):
        seen = []

        def walk(node, depth):
            seen.append((depth, node.get_role_name(), node.get_name()))
            for index in range(node.get_child_count() if depth < 9 else 0):
                child = node.get_child_at_index(index)
                if child:
                    walk(child, depth + 1)

        try:
            desk = Atspi.get_desktop(0)
            for index in range(desk.get_child_count()):
                program = desk.get_child_at_index(index)
                if program and program.get_name() != "gnome-shell":
                    walk(program, 0)
        except GLib.Error as error:
            seen.append(repr(error))
        return seen

    def find(self, node, role, name):
        if node.get_role_name() == role and (node.get_name() or "") == name:
            return node
        for index in range(node.get_child_count()):
            child = node.get_child_at_index(index)
            found = child and self.find(child, role, name)
            if found:
                return found
        return None

    def has(self, node, state):
        return node.get_state_set().contains(state)

    def choose(self, dialog, title):
        for _ in range(12):
            row = self.find(dialog, "list item", title)
            frame = self.shell(
                "global.get_window_actors().map(a => a.meta_window)"
                ".filter(w => (w.get_wm_class() || '').includes('portal'))"
                ".map(w => w.get_frame_rect()).map(r => [r.x, r.y])[0]"
            )
            scale = self.scale()
            place = row.get_component_iface().get_extents(Atspi.CoordType.WINDOW)
            self.click(
                frame[0] + (place.x + place.width / 2) * scale,
                frame[1] + (place.y + place.height / 2) * scale,
            )
            rest(0.5)
            if self.has(row, Atspi.StateType.SELECTED):
                return
        raise RuntimeError("the window could not be chosen")

    def share(self, title, remote):
        for _ in range(5):
            try:
                return self.agree(title, remote)
            except GLib.Error:
                rest(0.5)
        raise RuntimeError("the dialog does not stay")

    def agree(self, title, remote):
        dialog = self.dialog()
        switch = self.find(dialog, "check box", "Allow Remote Interaction")
        if switch and self.has(switch, Atspi.StateType.CHECKED) != remote:
            switch.get_action_iface().do_action(0)
            rest(0.3)
        self.choose(dialog, title)
        self.find(dialog, "push button", "Share").get_action_iface().do_action(0)

    def refuse(self):
        dialog = self.dialog()
        self.find(dialog, "push button", "Cancel").get_action_iface().do_action(0)

    def hold(self, signal, name="hold-to-point"):
        given = GLib.Variant("(osta{sv})", (self.key, name, 0, {}))
        self.bus.emit_signal(None, DESKTOP, SHORTCUTS, signal, given)

    def do(self, act, words):
        if act == "share":
            self.share(" ".join(words), True)
        elif act == "watch":
            self.share(" ".join(words), False)
        elif act == "refuse":
            self.refuse()
        elif act == "hold":
            self.hold("Activated")
        elif act == "let-go":
            self.hold("Deactivated")
        elif act == "stop":
            self.hold("Activated", "stop-at-once")
        elif act == "move":
            self.move(*words)
        elif act == "place":
            self.place(" ".join(words[4:]), *map(int, words[:4]))
        elif act == "raise":
            self.window(" ".join(words), "w.activate(global.get_current_time());")
        elif act == "above":
            self.window(" ".join(words), "w.make_above();")
        elif act == "close":
            self.window(" ".join(words), "w.delete(global.get_current_time());")

    def called(self, _bus, _sender, _path, _interface, method, given, invocation):
        given = given.unpack()
        self.key = given[1]
        results = {}
        if method == "BindShortcuts":
            told = [
                (name, {"trigger_description": GLib.Variant("s", "Pause")})
                for name, _ in given[2]
            ]
            results = {"shortcuts": GLib.Variant("a(sa{sv})", told)}
        invocation.return_value(GLib.Variant("(ua{sv})", (0, results)))


def look_afresh(act, words):
    # WHY: a long-lived reader keeps programs that ended and then misses new dialogs.
    for _ in range(6):
        tried = subprocess.run(
            [sys.executable, sys.argv[1], act, *words],
            stdout=subprocess.PIPE,
            text=True,
            timeout=60,
        )
        if tried.returncode == 0:
            return
    raise RuntimeError(tried.stdout.strip())


def once(act, words):
    try:
        Person(Gio.bus_get_sync(Gio.BusType.SESSION, None)).do(act, words)
    except Exception as error:
        sys.exit(say(repr(error)) or 1)


def main():
    if sys.argv[0] != "-c":
        once(sys.argv[1], sys.argv[2:])
        return
    loop = GLib.MainLoop()
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    person = Person(bus)

    def told(*_):
        act, *words = sys.stdin.readline().split() or [None]
        if act is None:
            loop.quit()
            return False
        try:
            if act in DIALOGS:
                look_afresh(act, words)
            else:
                person.do(act, words)
            say("done")
        except Exception as error:
            say("failed", repr(error))
        return True

    node = Gio.DBusNodeInfo.new_for_xml(INTERFACE)
    version = GLib.Variant("u", 1)
    bus.register_object(
        DESKTOP, node.interfaces[0], person.called, lambda *_: version, None
    )
    Gio.bus_own_name_on_connection(
        bus,
        BACKEND,
        Gio.BusNameOwnerFlags.NONE,
        lambda *_: say("ready"),
        lambda *_: loop.quit(),
    )
    GLib.io_add_watch(sys.stdin, GLib.IO_IN | GLib.IO_HUP, told)
    loop.run()


main()
