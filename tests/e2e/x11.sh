# X11: Xvfb with openbox. The tests reach it through xdotool, xprop and xclip.

source /e2e/xclip.sh
source /e2e/openbox.sh

start_desktop() {
    unset WAYLAND_DISPLAY
    export GDK_BACKEND=x11
    start_x11_desktop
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

# letme leaves a process that keeps the clipboard, in a process group of its own.
reset_desktop() {
    pkill -x xclip || true
    pkill -x letme || true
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

# US English in group 0 and Russian in group 1, as lock_group counts them, until the test ends.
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

caps_lock_is_on() {
    python3 - <<'PY'
import ctypes, sys
xlib = ctypes.cdll.LoadLibrary("libX11.so.6")
xlib.XOpenDisplay.restype = ctypes.c_void_p
display = ctypes.c_void_p(xlib.XOpenDisplay(None))
USE_CORE_KEYBOARD = 0x100
LOCK = 2
# An XkbStateRec, whose byte 9 is the locked modifiers.
state = ctypes.create_string_buffer(32)
if xlib.XkbGetState(display, USE_CORE_KEYBOARD, state) != 0:
    sys.exit("XkbGetState failed")
sys.exit(0 if state.raw[9] & LOCK else 1)
PY
}

# The keycode of the first key that went down with the keysym.
keycode_of() {
    awk -v keysym="$2" '$1 == "key-down" && $3 == keysym {print $2; exit}' "/tmp/$1.log"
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

test_type_writes_the_case_it_is_given_with_caps_lock_on() {
    if reference_runs; then pending "xdotool type writes letters in the other case with Caps Lock on"; fi
    trap 'if caps_lock_is_on; then xdotool key Caps_Lock; fi' EXIT
    xdotool key Caps_Lock
    caps_lock_is_on || fail "Caps Lock did not turn on"
    open_window first First
    activate first
    letme type 'Hello World'
    expect_text first 'Hello World'
    caps_lock_is_on || fail "Caps Lock is off after type"
}

# The keys that went down in the window and have not come up, by keycode.
keys_held() {
    awk '$1 == "key-down" {count[$2]++; name[$2] = $3}
         $1 == "key-up" {count[$2]--}
         END {for (code in count) if (count[code] > 0) print name[code]}' "/tmp/$1.log"
}

# Ctrl+C can end letme at any moment, and the X server drops what it has not carried out yet.
# bash makes a background command ignore SIGINT, so SIGTERM ends letme here, as Ctrl+C would.
test_type_ended_halfway_leaves_caps_lock_on_and_no_key_down() {
    if reference_runs; then pending "xdotool type writes letters in the other case with Caps Lock on"; fi
    trap 'if caps_lock_is_on; then xdotool key Caps_Lock; fi' EXIT
    xdotool key Caps_Lock
    caps_lock_is_on || fail "Caps Lock did not turn on"
    open_window first First
    activate first
    letme type "$(printf 'a%.0s' $(seq 100000))" &
    local typing=$!
    eventually grep -q '^key-down ' /tmp/first.log || fail "no key arrived"
    kill -TERM "$typing" || fail "letme ended before the test ended it"
    wait "$typing" || true
    eventually output_is "" keys_held first || fail "keys still down: $(keys_held first)"
    eventually caps_lock_is_on || fail "Caps Lock is off after type ended"
}

# The Russian layout names its letters by keysyms older than Unicode ones, such as Cyrillic_pe.
# Without them letme would type each letter on a spare key it remaps.
test_type_uses_the_layout_key_of_a_letter_with_an_older_keysym() {
    if reference_runs; then pending "xdotool types a letter the layout names by an older keysym on a spare key"; fi
    use_us_and_russian
    lock_group 1
    open_window first First
    activate first
    letme type 'привет'
    expect_text first 'привет'
    expect_eq "the keycode of п" "$(keycode_of first Cyrillic_pe)" 42
}

# A terminal pastes with Ctrl+Shift+V: Ctrl+V goes to the program that runs in it. The recorder
# has a terminal's class here.
test_paste_presses_ctrl_shift_v_in_a_terminal() {
    open_window kitty Kitty
    activate kitty
    letme paste 'pasted in a terminal'
    eventually grep -qE '^key-down [0-9]+ [vV] ' /tmp/kitty.log || fail "no V arrived"
    local state
    state=$(key_state kitty '[vV]')
    [ $((state & 5)) -eq 5 ] || fail "V arrived with modifier state $state; Shift (1) and Control (4) must be held"
}

# A hotkey's modifiers are still down when it starts letme, and XTEST cannot let go of a key held
# on a real keyboard. xdotool holds Super here, as a person would.
test_type_waits_until_a_held_modifier_is_let_go() {
    if reference_runs; then pending "xdotool type does not wait for held modifiers"; fi
    open_window first First
    activate first
    xdotool keydown super
    (sleep 0.5; xdotool keyup super) &
    letme type 'after the hotkey'
    expect_text first 'after the hotkey'
}

test_type_fails_when_a_modifier_stays_held() {
    if reference_runs; then pending "xdotool type does not wait for held modifiers"; fi
    open_window first First
    activate first
    trap 'xdotool keyup super' EXIT
    xdotool keydown super
    local status=0 message
    message=$(letme type 'never' 2>&1 >/dev/null) || status=$?
    expect_eq "the exit code" "$status" 1
    expect_eq "the message" "$message" "letme: a modifier key is held down, and it would change what letme sends; release it"
    expect_eq "the text in first" "$(window_text first)" ""
}

# An app that names text by MIME type, as `xclip -t text/plain` does, offers no UTF8_STRING.
test_read_returns_text_offered_only_as_text_plain() {
    if reference_runs; then pending "the reference reads text only as UTF8_STRING"; fi
    printf 'plain text' | clipboard_set text/plain
    expect_eq "the text read" "$(letme read)" 'plain text'
}

# A private /tmp, as a systemd service with PrivateTmp=yes has, hides the socket file. Xvfb
# listens on the abstract socket of the same name too, which no mount hides.
test_read_reaches_a_server_whose_socket_file_is_hidden() {
    printf 'through the abstract socket' | clipboard_set
    mv /tmp/.X11-unix/X1 /tmp/X1-hidden
    trap 'mv /tmp/X1-hidden /tmp/.X11-unix/X1' EXIT
    expect_eq "the text read" "$(letme read)" 'through the abstract socket'
}
