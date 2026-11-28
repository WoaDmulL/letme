"""The clipboard through mutter's own remote desktop interface, for a desktop without data control.

usage: mutter-clipboard.py get [mime]
       mutter-clipboard.py set [mime] <data
       mutter-clipboard.py clear

get writes the clipboard to stdout, and exits with 1 when nothing owns it or it lacks the type.
set owns the clipboard and serves it until another client takes it over; it writes "ready" to
stdout once it owns the clipboard. Text goes by its other names too. clear leaves the clipboard
with no owner: mutter's clipboard manager keeps a copy of text and images after their owner
exits, and drops it for an owner that offers neither.
"""

import os
import sys

from gi.repository import Gio, GLib

TEXT = "text/plain;charset=utf-8"
NAME = "org.gnome.Mutter.RemoteDesktop"
SESSION = "org.gnome.Mutter.RemoteDesktop.Session"

command = sys.argv[1]
mime = sys.argv[2] if len(sys.argv) > 2 else TEXT
bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)


def call(path, interface, method, args=None, reply=None):
    reply_type = GLib.VariantType(reply) if reply else None
    return bus.call_with_unix_fd_list_sync(
        NAME, path, interface, method, args, reply_type, Gio.DBusCallFlags.NONE, -1, None, None
    )


def session_call(method, args=None, reply=None):
    return call(session, SESSION, method, args, reply)


result, _ = call("/org/gnome/Mutter/RemoteDesktop", NAME, "CreateSession", None, "(o)")
(session,) = result.unpack()
session_call("EnableClipboard", GLib.Variant("(a{sv})", ({},)))

if command == "get":
    try:
        result, fds = session_call("SelectionRead", GLib.Variant("(s)", (mime,)), "(h)")
    except GLib.Error as error:
        sys.exit(f"nothing to read: {error.message}")
    fd = fds.get(result.unpack()[0])
    # Mutter gives the pipe non-blocking, and a read before the owner writes would find it empty.
    os.set_blocking(fd, True)
    with os.fdopen(fd, "rb") as pipe:
        data = pipe.read()
    if not data:
        sys.exit(f"the clipboard holds no {mime}")
    sys.stdout.buffer.write(data)
    sys.exit(0)

if command == "clear":
    options = {"mime-types": GLib.Variant("as", ["application/x-letme-e2e-nothing"])}
    session_call("SetSelection", GLib.Variant("(a{sv})", (options,)))
    session_call("DisableClipboard")
    sys.exit(0)

data = sys.stdin.buffer.read()
names = [mime, "text/plain", "UTF8_STRING"] if mime == TEXT else [mime]
loop = GLib.MainLoop()
# A signal about the owner before this one can arrive after SetSelection: only a loss after mutter
# said this session owns the clipboard ends the serving.
owned = False


def on_signal(_bus, _sender, _path, _interface, member, parameters):
    if member == "SelectionTransfer":
        wanted, serial = parameters.unpack()
        result, fds = session_call("SelectionWrite", GLib.Variant("(u)", (serial,)), "(h)")
        with os.fdopen(fds.get(result.unpack()[0]), "wb") as pipe:
            if wanted in names:
                pipe.write(data)
        session_call("SelectionWriteDone", GLib.Variant("(ub)", (serial, wanted in names)))
    elif member == "SelectionOwnerChanged":
        global owned
        (options,) = parameters.unpack()
        if options.get("session-is-owner", False):
            owned = True
        elif owned:
            loop.quit()


bus.signal_subscribe(None, SESSION, None, session, None, Gio.DBusSignalFlags.NONE, on_signal)
options = {"mime-types": GLib.Variant("as", names)}
session_call("SetSelection", GLib.Variant("(a{sv})", (options,)))
print("ready", flush=True)
loop.run()
