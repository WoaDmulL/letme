"""A pointer through KWin's own EIS interface and libei, for a KWin without a pointer device.

usage: kwin-pointer.py hold
       kwin-pointer.py put <x> <y>

KWin's seat has a pointer only while some device has one, and a window binds its pointer only
once the seat has one: the motion of a pointer that comes and goes reached no window. hold keeps
a pointer on the seat until it is killed, as a real desktop has a mouse; it writes "ready" to
stdout once KWin has added it. put moves the pointer to a position in logical pixels.
"""

import ctypes
import select
import sys
import time

from gi.repository import Gio, GLib

ei = ctypes.CDLL("libei.so.1")
P = ctypes.c_void_p
for name, result, args in [
    ("ei_new_sender", P, [P]),
    ("ei_configure_name", None, [P, ctypes.c_char_p]),
    ("ei_setup_backend_fd", ctypes.c_int, [P, ctypes.c_int]),
    ("ei_get_fd", ctypes.c_int, [P]),
    ("ei_dispatch", None, [P]),
    ("ei_get_event", P, [P]),
    ("ei_event_get_type", ctypes.c_int, [P]),
    ("ei_event_get_seat", P, [P]),
    ("ei_event_get_device", P, [P]),
    ("ei_event_unref", P, [P]),
    ("ei_device_ref", P, [P]),
    ("ei_device_has_capability", ctypes.c_bool, [P, ctypes.c_int]),
    ("ei_device_start_emulating", None, [P, ctypes.c_uint32]),
    ("ei_device_stop_emulating", None, [P]),
    ("ei_device_frame", None, [P, ctypes.c_uint64]),
    ("ei_now", ctypes.c_uint64, [P]),
    ("ei_device_pointer_motion_absolute", None, [P, ctypes.c_double, ctypes.c_double]),
    ("ei_new_ping", P, [P]),
    ("ei_ping", None, [P]),
]:
    function = getattr(ei, name)
    function.restype, function.argtypes = result, args
ei.ei_seat_bind_capabilities.restype = None

DISCONNECT, SEAT_ADDED, DEVICE_RESUMED, PONG = 2, 3, 8, 90
POINTER, ABSOLUTE, SCROLL, BUTTON = 1, 2, 16, 32
# KWin's flag for the pointer in connectToEIS, the portal's device type.
KWIN_POINTER = 2
# KWin ends the EIS connection when the D-Bus connection that asked for it closes.
bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)


class Client:
    def __init__(self, name):
        result, fds = bus.call_with_unix_fd_list_sync(
            "org.kde.KWin", "/org/kde/KWin/EIS/RemoteDesktop", "org.kde.KWin.EIS.RemoteDesktop",
            "connectToEIS", GLib.Variant("(i)", (KWIN_POINTER,)), GLib.VariantType("(hi)"),
            Gio.DBusCallFlags.NONE, -1, None, None,
        )
        self.ei = ei.ei_new_sender(None)
        ei.ei_configure_name(self.ei, name.encode())
        if ei.ei_setup_backend_fd(self.ei, fds.get(result.unpack()[0])) != 0:
            sys.exit("libei could not take the connection KWin gave")
        self.resumed = []
        self.ponged = False

    def dispatch(self, until, seconds=None):
        deadline = None if seconds is None else time.monotonic() + seconds
        while not until():
            left = None if deadline is None else deadline - time.monotonic()
            if left is not None and left <= 0:
                sys.exit("KWin did not answer in time")
            select.select([ei.ei_get_fd(self.ei)], [], [], left)
            ei.ei_dispatch(self.ei)
            while event := ei.ei_get_event(self.ei):
                self.handle(event)
                ei.ei_event_unref(event)

    def handle(self, event):
        kind = ei.ei_event_get_type(event)
        if kind == SEAT_ADDED:
            caps = [ctypes.c_int(cap) for cap in (POINTER, ABSOLUTE, SCROLL, BUTTON)]
            ei.ei_seat_bind_capabilities(P(ei.ei_event_get_seat(event)), *caps, P(None))
        elif kind == DEVICE_RESUMED:
            self.resumed.append(ei.ei_device_ref(ei.ei_event_get_device(event)))
        elif kind == DISCONNECT:
            sys.exit("KWin ended the connection")
        elif kind == PONG:
            self.ponged = True

    def absolute(self):
        found = [device for device in self.resumed if ei.ei_device_has_capability(device, ABSOLUTE)]
        return found[0] if found else None


if sys.argv[1] == "hold":
    client = Client("letme-e2e-mouse")
    client.dispatch(client.absolute, 5)
    print("ready", flush=True)
    client.dispatch(lambda: False)
else:
    x, y = float(sys.argv[2]), float(sys.argv[3])
    client = Client("letme-e2e-put")
    client.dispatch(client.absolute, 5)
    device = client.absolute()
    ei.ei_device_start_emulating(device, 1)
    ei.ei_device_pointer_motion_absolute(device, x, y)
    ei.ei_device_frame(device, ei.ei_now(client.ei))
    ei.ei_device_stop_emulating(device)
    ei.ei_ping(ei.ei_new_ping(client.ei))
    client.dispatch(lambda: client.ponged, 5)
