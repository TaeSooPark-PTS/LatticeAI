import sys

from gi.repository import Gio, GLib

NAME = "org.freedesktop.Notifications"
PATH = "/org/freedesktop/Notifications"
SHOWN = 9
INTERFACE = """
<node><interface name='org.freedesktop.Notifications'>
<method name='GetCapabilities'><arg type='as' direction='out'/></method>
<method name='Notify'>
<arg type='s' direction='in'/><arg type='u' direction='in'/><arg type='s' direction='in'/>
<arg type='s' direction='in'/><arg type='s' direction='in'/><arg type='as' direction='in'/>
<arg type='a{sv}' direction='in'/><arg type='i' direction='in'/><arg type='u' direction='out'/>
</method>
<method name='CloseNotification'><arg type='u' direction='in'/></method>
</interface></node>
"""


def say(*words):
    print(*words, flush=True)


def called(_bus, _sender, _path, _interface, method, given, invocation):
    if method == "GetCapabilities":
        invocation.return_value(
            GLib.Variant("(as)", (["actions", "body", "body-markup"],))
        )
    elif method == "Notify":
        invocation.return_value(GLib.Variant("(u)", (SHOWN,)))
        say("asked", given.unpack()[5])
    else:
        invocation.return_value(None)
        say("closed")


def main():
    loop = GLib.MainLoop()

    def ready(bus, _name):
        node = Gio.DBusNodeInfo.new_for_xml(INTERFACE)
        bus.register_object(PATH, node.interfaces[0], called, None, None)

        def answered(*_):
            line = sys.stdin.readline().strip()
            if not line:
                loop.quit()
                return False
            pressed = GLib.Variant("(us)", (SHOWN, line))
            bus.emit_signal(None, PATH, NAME, "ActionInvoked", pressed)
            return True

        GLib.io_add_watch(sys.stdin, GLib.IO_IN | GLib.IO_HUP, answered)

    Gio.bus_own_name(
        Gio.BusType.SESSION,
        NAME,
        Gio.BusNameOwnerFlags.NONE,
        ready,
        lambda *_: say("ready"),
        lambda *_: loop.quit(),
    )
    loop.run()


main()
