# X11: Xvfb with openbox. The tests reach it through xdotool, xprop and xclip.

source /e2e/xclip.sh

start_desktop() {
    unset WAYLAND_DISPLAY
    export DISPLAY=:1 GDK_BACKEND=x11
    Xvfb :1 -screen 0 1024x768x24 -nolisten tcp >/tmp/xvfb.log 2>&1 &
    within 5 xprop -root >/dev/null 2>&1 || fail "Xvfb did not start"
    # openbox runs --startup once it manages windows. It announces itself earlier
    # (_NET_SUPPORTING_WM_CHECK), and a window that maps in between is never shown.
    openbox --startup 'touch /tmp/openbox-ready' >/tmp/openbox.log 2>&1 &
    within 10 test -e /tmp/openbox-ready || fail "openbox did not start"
}

# Serves the screen over VNC on the socket; `view-only` ignores the viewer's keys and pointer.
serve_vnc() {
    local socket=$1 input=()
    [ "${2:-}" = view-only ] && input=(-viewonly)
    x11vnc -display "$DISPLAY" -unixsock "$socket" -rfbport 0 -forever -shared -nopw "${input[@]}" \
        >/tmp/vnc.log 2>&1 &
}

# The viewers connected now, from the server's log. The kernel puts a connection in the viewer's
# network namespace, so /proc/net/unix in the container does not show one from the host.
vnc_viewers() {
    awk '/unix sock client/ {count++} /Client .* gone$/ {count--} END {print count + 0}' /tmp/vnc.log
}

screenshot() {
    scrot --overwrite "$1"
}

reset_desktop() {
    pkill -x xclip || true
    xdotool mousemove 0 0
}

no_windows() {
    ! xdotool search --onlyvisible --classname . >/dev/null 2>&1
}

window_exists() {
    xdotool search --onlyvisible --classname "^$1\$" >/dev/null
}

activate() {
    xdotool search --onlyvisible --classname "^$1\$" | head -1 | xargs xdotool windowactivate --sync
}

# The instance name of WM_CLASS, which GTK sets to the name the window was opened with.
active_window() {
    xprop -id "$(xdotool getactivewindow)" WM_CLASS | sed -n 's/^[^"]*"\([^"]*\)".*/\1/p'
}

wheel_steps() {
    awk '$1 == "scroll" {dx += $2; dy += $3} END {print dx + 0, dy + 0}' "/tmp/$1.log"
}

put_pointer() {
    xdotool mousemove "$1" "$2"
}

# Locks the keyboard on a layout group, from 0. The tests have no key that switches groups.
lock_group() {
    python3 - "$1" <<'PY'
import ctypes, sys
xlib = ctypes.cdll.LoadLibrary("libX11.so.6")
xlib.XOpenDisplay.restype = ctypes.c_void_p
display = ctypes.c_void_p(xlib.XOpenDisplay(None))
USE_CORE_KEYBOARD = 0x100
group = int(sys.argv[1])
if not xlib.XkbLockGroup(display, USE_CORE_KEYBOARD, group):
    sys.exit("XkbLockGroup failed")
# An XkbStateRec, whose first byte is the group.
state = ctypes.create_string_buffer(32)
if xlib.XkbGetState(display, USE_CORE_KEYBOARD, state) != 0:
    sys.exit("XkbGetState failed")
if state.raw[0] != group:
    sys.exit(f"the layout group is {state.raw[0]}, expected {group}")
PY
}

# US English in group 1, Russian in group 2, until the test ends.
use_us_and_russian() {
    xkbcomp -w0 "$DISPLAY" /tmp/keymap-before.xkb
    trap 'lock_group 0; xkbcomp -w0 /tmp/keymap-before.xkb "$DISPLAY"' EXIT
    cat >/tmp/us-ru.xkb <<'XKB'
xkb_keymap {
    xkb_keycodes { include "evdev+aliases(qwerty)" };
    xkb_types { include "complete" };
    xkb_compat { include "complete" };
    xkb_symbols { include "pc+us+ru:2+inet(evdev)" };
    xkb_geometry { include "pc(pc105)" };
};
XKB
    xkbcomp -w0 /tmp/us-ru.xkb "$DISPLAY"
}

test_focus_by_pid() {
    open_window first First
    open_window second Second
    activate second
    letme focus --pid "$(cat /tmp/first.pid)"
    expect_output "the active window" first active_window
}

# On X11 letme types with the desktop's keymap, remapping spare keycodes for what it lacks.

test_type_writes_the_text_whichever_layout_group_is_active() {
    use_us_and_russian
    lock_group 1
    open_window first First
    activate first
    letme type 'hello'
    expect_text first 'hello'
}

test_type_and_press_leave_the_keyboard_mapping_as_they_found_it() {
    open_window first First
    activate first
    local before
    before=$(xmodmap -pke)
    letme type 'ŧ 🎉'
    expect_text first 'ŧ 🎉'
    expect_eq "the keyboard mapping after type" "$(xmodmap -pke)" "$before"
    letme press 'ctrl+é'
    expect_eq "the keyboard mapping after press" "$(xmodmap -pke)" "$before"
}
