# Wayland: headless sway. The tests reach it through swaymsg, jq and wl-clipboard.

start_desktop() {
    unset DISPLAY
    export XDG_RUNTIME_DIR=/tmp/runtime GDK_BACKEND=wayland
    export WLR_BACKENDS=headless WLR_RENDERER=pixman
    mkdir -p -m 0700 "$XDG_RUNTIME_DIR"
    # No focus follows the pointer: the pointer tests move it over windows.
    cat >/tmp/sway.config <<'CONFIG'
output HEADLESS-1 resolution 1024x768 position 0 0
default_border none
default_floating_border none
focus_follows_mouse no
mouse_warping none
xwayland enable
exec sh -c 'printf "%s\n%s\n%s\n" "$WAYLAND_DISPLAY" "$SWAYSOCK" "$DISPLAY" >/tmp/sway-ready.new && mv /tmp/sway-ready.new /tmp/sway-ready'
CONFIG
    sway --config /tmp/sway.config >/tmp/sway.log 2>&1 &
    within 10 test -e /tmp/sway-ready || fail "sway did not start: $(tail -5 /tmp/sway.log)"
    WAYLAND_DISPLAY=$(sed -n 1p /tmp/sway-ready)
    SWAYSOCK=$(sed -n 2p /tmp/sway-ready)
    XWAYLAND_DISPLAY=$(sed -n 3p /tmp/sway-ready)
    export WAYLAND_DISPLAY SWAYSOCK XWAYLAND_DISPLAY
    hold_devices &
    within 5 test -e /tmp/devices-ready || fail "the keyboard and pointer did not appear"
}

# Serves the screen over VNC on the socket; `view-only` ignores the viewer's keys and pointer.
serve_vnc() {
    local socket=$1 input=()
    [ "${2:-}" = view-only ] && input=(--disable-input)
    wayvnc --verbose --unix-socket "${input[@]}" "$socket" >/tmp/vnc.log 2>&1 &
}

# The viewers connected now, from the server's log. The kernel puts a connection in the viewer's
# network namespace, so /proc/net/unix in the container does not show one from the host.
vnc_viewers() {
    awk '/New client connection/ {count++} /Closing client connection/ {count--} END {print count + 0}' \
        /tmp/vnc.log
}

screenshot() {
    grim "$1"
}

# Headless sway has no keyboard or pointer. A window binds its keyboard only once the seat has
# one, so the first keys of a new virtual keyboard would reach no window. This client holds a
# virtual keyboard and pointer until the run ends.
hold_devices() {
    python3 - <<'PY'
import os, socket, struct, sys

wayland = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
wayland.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]))

def send(target, opcode, args=b"", fds=()):
    header = struct.pack("=II", target, (8 + len(args)) << 16 | opcode)
    rights = [(socket.SOL_SOCKET, socket.SCM_RIGHTS, struct.pack(f"={len(fds)}i", *fds))]
    wayland.sendmsg([header + args], rights if fds else [])

def string(text):
    data = text.encode() + b"\0"
    return struct.pack("=I", len(data)) + data + b"\0" * (-len(data) % 4)

def messages():
    buffer = b""
    while True:
        while len(buffer) >= 8:
            target, word = struct.unpack_from("=II", buffer)
            size = word >> 16
            if len(buffer) < size:
                break
            yield target, word & 0xFFFF, buffer[8:size]
            buffer = buffer[size:]
        data = wayland.recv(65536)
        if not data:
            sys.exit("sway closed the connection")
        buffer += data

incoming = messages()

def roundtrip(callback):
    events = []
    send(1, 0, struct.pack("=I", callback))
    for target, opcode, args in incoming:
        if target == callback:
            return events
        events.append((target, opcode, args))

send(1, 1, struct.pack("=I", 2))
names = {}
for target, opcode, args in roundtrip(3):
    if target == 2 and opcode == 0:
        name, length = struct.unpack_from("=II", args)
        names[args[8 : 8 + length - 1].decode()] = name
for interface, new in [("wl_seat", 4), ("zwp_virtual_keyboard_manager_v1", 5), ("zwlr_virtual_pointer_manager_v1", 6)]:
    send(2, 0, struct.pack("=I", names[interface]) + string(interface) + struct.pack("=II", 1, new))
send(5, 0, struct.pack("=II", 4, 7))
keymap = ('xkb_keymap { xkb_keycodes { minimum = 8; maximum = 9; <K1> = 9; };'
          ' xkb_types { include "complete" }; xkb_compatibility { include "complete" };'
          ' xkb_symbols { key <K1> { [ space ] }; }; };\0').encode()
memfd = os.memfd_create("keymap")
os.write(memfd, keymap)
send(7, 0, struct.pack("=II", 1, len(keymap)), [memfd])
send(6, 0, struct.pack("=II", 4, 8))
roundtrip(9)
open("/tmp/devices-ready", "w").close()
while wayland.recv(65536):
    pass
PY
}

# letme leaves a process that keeps the clipboard, in a process group of its own.
reset_desktop() {
    pkill -x wl-copy || true
    pkill -x letme || true
    swaymsg -q seat - cursor set 0 0
}

# A window under XWayland has no app id, only the instance name of its WM_CLASS.
no_windows() {
    ! swaymsg -t get_tree | jq -e 'any(.. | objects; .app_id? != null or .window_properties? != null)' \
        >/dev/null
}

window_exists() {
    swaymsg -t get_tree |
        jq -e --arg name "$1" 'any(.. | objects; .app_id? == $name or .window_properties?.instance? == $name)' \
            >/dev/null
}

activate() {
    swaymsg -q "[app_id=\"^$1\$\"] focus" 2>/dev/null || swaymsg -q "[instance=\"^$1\$\"] focus"
}

active_window() {
    swaymsg -t get_tree | jq -r 'first(.. | objects | select(.focused? == true) | .app_id // empty)'
}

# GTK misreads the wheel on Wayland, so the steps come from the protocol:
# wl_pointer.axis(time, axis, value), 15 per step.
wheel_steps() {
    sed -n 's/.*wl_pointer#[0-9]*\.axis([0-9]*, \([01]\), \(-\{0,1\}[0-9.]*\)).*/\1 \2/p' "/tmp/$1.log.wayland" |
        awk '{steps[$1] += $2 / 15} END {print steps[1] + 0, steps[0] + 0}'
}

put_pointer() {
    swaymsg -q seat - cursor set "$1" "$2"
}

clipboard_set() {
    wl-copy ${1:+--type "$1"}
}

clipboard_get() {
    wl-paste --no-newline
}

# No Wayland protocol tells a client which process owns a window.
test_focus_by_pid_is_unsupported() {
    open_window first First
    local status=0 message
    message=$(letme focus --pid "$(cat /tmp/first.pid)" 2>&1) || status=$?
    expect_eq "the exit code" "$status" 1
    expect_eq "the message" "$message" "letme: this desktop does not tell which process owns a window; focus the window by its title or class"
}

# An X11 app under XWayland reads a key with the keymap it has when it gets to the key, as on X11,
# and XWayland drops a keymap without the US keys for its own default one.
test_type_reaches_a_window_under_xwayland_across_keymaps() {
    if reference_runs; then pending "the reference types with wtype, whose keymap has no US keys"; fi
    DISPLAY=$XWAYLAND_DISPLAY GDK_BACKEND=x11 open_window first First
    activate first
    local text
    text="héllo wörld ñ € 🎉 $(long_text)"
    letme type "$text"
    expect_text first "$text"
    expect_every_key_released first
}
