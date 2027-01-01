import sys
import time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi


def walk(node, depth=0):
    if node is None:
        return
    yield depth, node
    for at in range(node.get_child_count()):
        yield from walk(node.get_child_at_index(at), depth + 1)


def application(pid):
    desktop = Atspi.get_desktop(0)
    for at in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(at)
        if app is not None and app.get_process_id() == pid:
            return app
    return None


def need(pid, wanted):
    end = time.monotonic() + 30
    while time.monotonic() < end:
        try:
            for _, node in walk(application(pid)):
                if node.get_name() == wanted:
                    return node
        except gi.repository.GLib.Error:
            pass
        time.sleep(0.3)
    sys.exit(f"missing: {wanted}")


pid = int(sys.argv[1])
need(pid, "Send")
for depth, node in walk(application(pid)):
    print("  " * depth + node.get_role_name(), repr(node.get_name()))
need(pid, "Message")
settings = need(pid, "Settings")
if not settings.get_action_iface().do_action(0):
    sys.exit("Settings cannot be pressed")
need(pid, "Check again")
print("read and pressed")
