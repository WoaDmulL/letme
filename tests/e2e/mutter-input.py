"""A keyboard and a pointer through mutter's own remote desktop interface, for headless mutter.

usage: mutter-input.py hold
       mutter-input.py put <x> <y>

Headless mutter's seat has a keyboard or a pointer only while some device has one, and a window
binds its own only once the seat has one: the first keys and the motion of an EIS device that
comes and goes reached no window. hold keeps a virtual keyboard and pointer on the seat until it
is killed, as a real desktop has them; it writes "ready" to stdout once they are there. mutter
makes a session's devices on their first event, so hold taps Shift and moves by nothing.

put moves the pointer to a position in logical pixels. An absolute move needs a screen cast
stream, which needs PipeWire; mutter does not accelerate a virtual pointer's relative motion, so
put moves into the top left corner and from there by the position. Mutter sends a window that
maps under a still pointer no pointer event, so put moves a pixel past the position and back: the
pointer moves even when it was there already.
"""

import sys

from gi.repository import Gio, GLib

NAME = "org.gnome.Mutter.RemoteDesktop"
SESSION = "org.gnome.Mutter.RemoteDesktop.Session"
SHIFT = 42
bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)


def call(path, interface, method, args=None, reply=None):
    reply_type = GLib.VariantType(reply) if reply else None
    return bus.call_sync(NAME, path, interface, method, args, reply_type,
                         Gio.DBusCallFlags.NONE, -1, None)


def session_call(method, signature=None, *args):
    call(session, SESSION, method, GLib.Variant(signature, args) if signature else None)


(session,) = call("/org/gnome/Mutter/RemoteDesktop", NAME, "CreateSession", None, "(o)").unpack()
session_call("Start")

if sys.argv[1] == "hold":
    session_call("NotifyKeyboardKeycode", "(ub)", SHIFT, True)
    session_call("NotifyKeyboardKeycode", "(ub)", SHIFT, False)
    session_call("NotifyPointerMotionRelative", "(dd)", 0.0, 0.0)
    print("ready", flush=True)
    GLib.MainLoop().run()
else:
    x, y = float(sys.argv[2]), float(sys.argv[3])
    for dx, dy in [(-1e6, -1e6), (x + 1, y + 1), (-1.0, -1.0)]:
        session_call("NotifyPointerMotionRelative", "(dd)", dx, dy)
    session_call("Stop")
