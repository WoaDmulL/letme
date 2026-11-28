"""A window that writes down everything it receives, on X11 and on Wayland.

usage: recorder.py <name> <title> <log>

<name> is the window's class on X11 and its app id on Wayland. Writes one event per line to
<log>, and the text in the window to <log>.text. On Wayland it writes the protocol to <log>.wayland.
"""

import os
import subprocess
import sys

name, title, log_path = sys.argv[1:4]

# libwayland reads WAYLAND_DEBUG when it loads, so set it before importing GTK.
if os.environ.get("GDK_BACKEND") == "wayland":
    os.environ["WAYLAND_DEBUG"] = "client"
    # libwayland writes the protocol to stderr, where a crash goes too: only the protocol's lines,
    # which start with a time in brackets, go to <log>.wayland.
    protocol = subprocess.Popen(
        ["awk", "-v", f"file={log_path}.wayland",
         r'/^\[/ {print > file; fflush(file); next} {print > "/dev/stderr"}'],
        stdin=subprocess.PIPE,
    )
    os.dup2(protocol.stdin.fileno(), 2)

import gi  # noqa: E402

gi.require_version("Gdk", "4.0")
gi.require_version("Gtk", "4.0")
from gi.repository import Gdk, GLib, Gtk  # noqa: E402

GLib.set_prgname(name)
Gtk.init()

window = Gtk.Window(title=title, decorated=False)
window.maximize()
text = Gtk.TextView()
window.set_child(text)

log = open(log_path, "w", buffering=1, encoding="utf-8")


def record(*fields):
    log.write(" ".join(str(field) for field in fields) + "\n")


STEPS = {
    Gdk.ScrollDirection.UP: (0, -1),
    Gdk.ScrollDirection.DOWN: (0, 1),
    Gdk.ScrollDirection.LEFT: (-1, 0),
    Gdk.ScrollDirection.RIGHT: (1, 0),
}


# PyGObject passes the signal's event as None; the controller still has it.
def on_event(controller, _):
    event = controller.get_current_event()
    kind = event.get_event_type()
    if kind in (Gdk.EventType.KEY_PRESS, Gdk.EventType.KEY_RELEASE):
        direction = "key-down" if kind == Gdk.EventType.KEY_PRESS else "key-up"
        keyval = Gdk.keyval_name(event.get_keyval())
        record(direction, event.get_keycode(), keyval, int(event.get_modifier_state()))
    elif kind in (Gdk.EventType.BUTTON_PRESS, Gdk.EventType.BUTTON_RELEASE):
        direction = "button-down" if kind == Gdk.EventType.BUTTON_PRESS else "button-up"
        record(direction, event.get_button())
        # The text view opens a menu on a right click, and the menu takes the release.
        return True
    elif kind == Gdk.EventType.SCROLL:
        if event.get_direction() == Gdk.ScrollDirection.SMOOTH:
            dx, dy = event.get_deltas()
        else:
            dx, dy = STEPS[event.get_direction()]
        if dx or dy:
            record("scroll", round(dx), round(dy))
    return False


events = Gtk.EventControllerLegacy(propagation_phase=Gtk.PropagationPhase.CAPTURE)
events.connect("event", on_event)
window.add_controller(events)

# A window that appears under the pointer learns where it is from the enter event, which the
# legacy controller does not see.
pointer = Gtk.EventControllerMotion()
for signal in ("enter", "motion"):
    pointer.connect(signal, lambda _, x, y: record("pointer", round(x), round(y)))
window.add_controller(pointer)


# A check reads the file while the window writes it, so it must never see half a file.
def save_text():
    buffer = text.get_buffer()
    with open(log_path + ".text.new", "w", encoding="utf-8") as file:
        file.write(buffer.get_text(buffer.get_start_iter(), buffer.get_end_iter(), True))
    os.replace(log_path + ".text.new", log_path + ".text")
    return True


# Whether the desktop has activated the window, as the window sees it: "active 1" or "active 0".
window.connect("notify::is-active", lambda window, _: record("active", int(window.is_active())))

loop = GLib.MainLoop()
window.connect("close-request", lambda _: loop.quit())
GLib.timeout_add(50, save_text)
window.present()
text.grab_focus()
loop.run()
