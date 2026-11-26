# Each test sets up with xdotool or xclip, acts with letme, and checks with a tool other than
# letme. The windows are recorder.py: /tmp/<name>.log holds their events, /tmp/<name>.log.text
# their text.

source /e2e/lib.sh

before_each() {
    pkill -f recorder.py || true
    pkill -x xclip || true
    pkill -x xev || true
    pkill -f "xclip -selection clipboard -o" || true
    xdotool mousemove 0 0
}

open_window() {
    local name=$1 title=$2
    python3 /e2e/x11/recorder.py "$name" "$title" "/tmp/$name.log" &
    echo $! >"/tmp/$name.pid"
    # The first window of a run starts Python and Tk cold.
    within 10 window_exists "$name" || fail "the window $name did not open"
    set_pid "$name" "$(cat "/tmp/$name.pid")"
}

# GTK and Qt set _NET_WM_PID on their windows, which finding a window by pid needs; Tk does not.
# Set on every window of the class: the one the window manager lists is among them.
set_pid() {
    local window
    for window in $(xdotool search --classname "^$1\$"); do
        xprop -id "$window" -f _NET_WM_PID 32c -set _NET_WM_PID "$2"
    done
}

window_exists() {
    xdotool search --onlyvisible --classname "^$1\$" >/dev/null
}

activate() {
    xdotool search --onlyvisible --classname "^$1\$" | head -1 | xargs xdotool windowactivate --sync
}

window_text_is() {
    [ "$(cat "/tmp/$1.log.text" 2>/dev/null)" = "$2" ]
}

expect_text() {
    local name=$1 expected=$2
    eventually window_text_is "$name" "$expected" ||
        expect_eq "the text in $name" "$(cat "/tmp/$name.log.text")" "$expected"
}

# Every key that went down came up again, counted by keycode: a remapped key reports a
# different keysym when it is released.
expect_every_key_released() {
    local held
    sleep 0.3
    held=$(awk '$1 == "key-down" {count[$2]++; name[$2] = $3}
                $1 == "key-up" {count[$2]--}
                END {for (code in count) if (count[code] > 0) print name[code]}' "/tmp/$1.log")
    expect_eq "the keys still held" "$held" ""
}

buttons_pressed() {
    awk '$1 == "button-down" {print $2}' "/tmp/$1.log" | paste -sd' '
}

expect_buttons() {
    local name=$1 expected=$2
    eventually test "$(buttons_pressed "$name")" = "$expected" ||
        expect_eq "the buttons pressed in $name" "$(buttons_pressed "$name")" "$expected"
}

pointer_position() {
    xdotool getmouselocation | awk '{print $1, $2}'
}

active_class() {
    xprop -id "$(xdotool getactivewindow)" WM_CLASS
}

expect_active() {
    local name=$1
    eventually grep -q "\"$name\"" <(active_class) ||
        fail "the active window is $(active_class), expected $name"
}

# Locks the keyboard on a layout group, from 0. The tests have no key that switches groups.
lock_group() {
    python3 - "$1" <<'PY'
import ctypes, sys
xlib = ctypes.cdll.LoadLibrary("libX11.so.6")
xlib.XOpenDisplay.restype = ctypes.c_void_p
display = ctypes.c_void_p(xlib.XOpenDisplay(None))
USE_CORE_KEYBOARD = 0x100
xlib.XkbLockGroup(display, USE_CORE_KEYBOARD, int(sys.argv[1]))
xlib.XSync(display, 0)
xlib.XCloseDisplay(display)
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

# --- type

test_type_writes_any_character() {
    open_window first First
    activate first
    letme type 'héllo wörld ñ € 🎉'
    expect_text first 'héllo wörld ñ € 🎉'
    expect_every_key_released first
}

test_type_writes_shifted_characters() {
    open_window first First
    activate first
    letme type 'Hello World! @#$ ABC'
    expect_text first 'Hello World! @#$ ABC'
    expect_every_key_released first
}

test_type_writes_the_text_whichever_layout_group_is_active() {
    use_us_and_russian
    lock_group 1
    open_window first First
    activate first
    letme type 'hello'
    expect_text first 'hello'
}

test_type_presses_enter_and_tab() {
    open_window first First
    activate first
    letme type $'one\ttwo\nthree'
    expect_text first $'one\ttwo\nthree'
}

test_type_leaves_the_keyboard_mapping_as_it_found_it() {
    open_window first First
    activate first
    local before
    before=$(xmodmap -pke)
    letme type 'ŧ 🎉'
    expect_text first 'ŧ 🎉'
    expect_eq "the keyboard mapping" "$(xmodmap -pke)" "$before"
}

# --- press

test_press_holds_the_modifiers_then_releases_every_key() {
    open_window first First
    activate first
    letme press ctrl+shift+t
    eventually grep -qE '^key-down [0-9]+ [tT] ' /tmp/first.log || fail "no T arrived"
    local state
    state=$(awk '$1 == "key-down" && ($3 == "t" || $3 == "T") {print $4; exit}' /tmp/first.log)
    [ $((state & 5)) -eq 5 ] || fail "T arrived with modifier state $state; Shift (1) and Control (4) must be held"
    expect_every_key_released first
}

first_key_pressed() {
    awk '$1 == "key-down" && $3 !~ /^(Shift|Control)_/ {print $3; exit}' "/tmp/$1.log"
}

test_press_a_shifted_character_presses_shift() {
    open_window first First
    activate first
    letme press '!'
    eventually test -n "$(first_key_pressed first)" || fail "no key arrived"
    expect_eq "the key pressed" "$(first_key_pressed first)" exclam
    expect_every_key_released first
}

test_press_a_key_the_layout_lacks() {
    open_window first First
    activate first
    local before
    before=$(xmodmap -pke)
    letme press 'ctrl+é'
    eventually test -n "$(first_key_pressed first)" || fail "no key arrived"
    expect_eq "the key pressed" "$(first_key_pressed first)" eacute
    expect_every_key_released first
    expect_eq "the keyboard mapping" "$(xmodmap -pke)" "$before"
}

# --- move, click, scroll

test_move_puts_the_pointer_at_a_position() {
    letme move 100 200
    expect_eq "the pointer" "$(pointer_position)" "x:100 y:200"
}

test_move_by_moves_from_where_the_pointer_is() {
    xdotool mousemove 100 200
    letme move --by 10 -5
    expect_eq "the pointer" "$(pointer_position)" "x:110 y:195"
}

test_click_presses_and_releases_a_button() {
    open_window first First
    xdotool mousemove 200 200
    letme click
    letme click right
    expect_buttons first "1 3"
    expect_eq "the button releases" "$(awk '$1 == "button-up" {print $2}' /tmp/first.log | paste -sd' ')" "1 3"
}

# xev, because Tk reports a horizontal wheel step (X button 6 or 7) as Shift with button 4 or 5.
test_scroll_turns_the_wheel_by_steps() {
    xev -geometry 400x300+50+50 -event button >/tmp/xev.log 2>&1 &
    eventually grep -q MapNotify /tmp/xev.log 2>/dev/null || sleep 1
    xdotool mousemove 200 200
    letme scroll 0 2
    letme scroll -1 0
    eventually test "$(wheel_steps)" = "5 5 6" ||
        expect_eq "the wheel buttons" "$(wheel_steps)" "5 5 6"
}

wheel_steps() {
    awk '/^ButtonPress/ {pressed = 1} pressed && /button [0-9]+/ {
            match($0, /button [0-9]+/); print substr($0, RSTART + 7, RLENGTH - 7); pressed = 0}' \
        /tmp/xev.log | paste -sd' '
}

# --- focus

test_focus_by_class() {
    open_window first First
    open_window second Second
    activate second
    letme focus --class first
    expect_active first
}

test_focus_by_title() {
    open_window first 'Alpha window'
    open_window second 'Beta window'
    activate second
    letme focus --title Alpha
    expect_active first
}

test_focus_by_pid() {
    open_window first First
    open_window second Second
    activate second
    letme focus --pid "$(cat /tmp/first.pid)"
    expect_active first
}

# --- clipboard

test_read_returns_the_clipboard_text() {
    printf 'from xclip ü 🎉' | xclip -selection clipboard -i
    expect_eq "the text read" "$(letme read)" 'from xclip ü 🎉'
}

test_read_returns_an_image_byte_for_byte() {
    python3 -c 'import base64, sys; sys.stdout.buffer.write(base64.b64decode(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg=="))' >/tmp/pixel.png
    xclip -selection clipboard -t image/png -i /tmp/pixel.png
    letme read --mime image/png >/tmp/read.png
    cmp /tmp/pixel.png /tmp/read.png || fail "the image read differs from the one copied"
}

# Data too large for one request comes in pieces (INCR).
test_read_returns_a_large_clipboard_whole() {
    head -c 3000000 /dev/urandom | base64 -w0 >/tmp/large.txt
    xclip -selection clipboard -i /tmp/large.txt
    letme read >/tmp/large.read
    cmp /tmp/large.txt /tmp/large.read || fail "read $(wc -c </tmp/large.read) bytes that differ from the 4 MB copied"
}

test_read_fails_when_nothing_owns_the_clipboard() {
    local status=0 message
    message=$(letme read 2>&1 >/dev/null) || status=$?
    expect_eq "the exit code" "$status" 1
    expect_eq "the message" "$message" "letme: the clipboard holds no text/plain;charset=utf-8"
}

test_read_fails_when_the_clipboard_lacks_the_type() {
    printf 'only text' | xclip -selection clipboard -i
    local status=0 message
    message=$(letme read --mime image/png 2>&1 >/dev/null) || status=$?
    expect_eq "the exit code" "$status" 1
    expect_eq "the message" "$message" "letme: the clipboard holds no image/png"
}

test_copy_keeps_serving_after_letme_exits() {
    pending "stage 2: on X11 the owner serves the clipboard, so letme copy must stay running"
    printf 'copied ü' | letme copy
    expect_eq "the clipboard" "$(xclip -selection clipboard -o)" 'copied ü'
}

# --- paste

test_paste_puts_text_in_the_window() {
    open_window first First
    activate first
    letme paste 'pasted ü 🎉'
    expect_text first 'pasted ü 🎉'
    expect_every_key_released first
}

# A clipboard manager (CopyQ, Klipper) reads every new clipboard at once. Its read must not count
# as the paste: letme would exit before the window asks for the text.
test_paste_waits_for_the_window_while_a_clipboard_manager_reads() {
    open_window first First
    activate first
    while true; do xclip -selection clipboard -o >/dev/null 2>&1 || true; sleep 0.005; done &
    letme paste 'pasted past a manager'
    expect_text first 'pasted past a manager'
}

run_tests "$@"
