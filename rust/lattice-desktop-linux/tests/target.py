import os
import sys

import gi

TITLE = "Lattice target"


def say(*words):
    print(*words, flush=True)


def main():
    gi.require_version("Gdk", "3.0")
    gi.require_version("Gtk", "3.0")
    from gi.repository import Gdk, GLib, Gtk

    def quit_on_eof(*_):
        if not os.read(sys.stdin.fileno(), 1):
            Gtk.main_quit()
        return True

    window = Gtk.Window(title=TITLE)
    window.set_default_size(500, 460)
    window.move(200, 150)
    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
    window.add(box)

    name = Gtk.Entry()
    name.get_accessible().set_name("Name")
    note = Gtk.Entry(text="old ")
    note.get_accessible().set_name("Note")
    secret = Gtk.Entry(visibility=False, input_purpose=Gtk.InputPurpose.PASSWORD)
    secret.get_accessible().set_name("Secret")
    letter = Gtk.TextView()
    letter.get_accessible().set_name("Letter")
    letter.set_size_request(-1, 60)
    save = Gtk.Button(label="Save")
    save.connect("clicked", lambda _: say("clicked"))
    agree = Gtk.CheckButton(label="Agree")
    for widget in (name, note, secret, letter, save, agree):
        box.pack_start(widget, False, False, 0)

    pad = Gtk.EventBox(can_focus=True)
    blue = Gtk.CssProvider()
    blue.load_from_data(b"* { background: #0000ff; outline: none; }")
    pad.get_style_context().add_provider(blue, Gtk.STYLE_PROVIDER_PRIORITY_USER)
    pad.get_accessible().set_name("Pad")
    pad.add_events(
        Gdk.EventMask.BUTTON_PRESS_MASK
        | Gdk.EventMask.BUTTON_RELEASE_MASK
        | Gdk.EventMask.BUTTON_MOTION_MASK
        | Gdk.EventMask.SCROLL_MASK
        | Gdk.EventMask.KEY_PRESS_MASK
    )

    def pressed(widget, event):
        widget.grab_focus()
        say(
            "press", event.button, int(event.x_root), int(event.y_root), int(event.type)
        )

    pad.connect("button-press-event", pressed)
    pad.connect(
        "button-release-event",
        lambda _, e: say("release", e.button, int(e.x_root), int(e.y_root)),
    )
    pad.connect(
        "motion-notify-event", lambda _, e: say("motion", int(e.x_root), int(e.y_root))
    )
    pad.connect("scroll-event", lambda _, e: say("scroll", int(e.direction)))
    pad.connect("key-press-event", lambda _, e: say("key", e.keyval, int(e.state)))
    box.pack_start(pad, True, True, 0)

    GLib.io_add_watch(sys.stdin, GLib.IO_IN | GLib.IO_HUP, quit_on_eof)
    window.connect("destroy", Gtk.main_quit)
    window.connect("map-event", lambda *_: say("ready"))
    window.show_all()
    window.present()
    Gtk.main()


main()
