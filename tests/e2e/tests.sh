# usage: tests.sh <desktop> [--watch] [name]
# The windows are recorder.py: /tmp/<name>.log holds their events, /tmp/<name>.log.text their text.
# A failed test leaves the screen in /out/<test>.png. With --watch the desktop serves VNC on
# /out/vnc.sock, the tests start once a viewer connects, and the desktop stays up after them until
# the viewer closes.

source /e2e/lib.sh
desktop=${1:?usage: tests.sh <desktop> [--watch] [name]}
shift
source "/e2e/$desktop.sh"
source /e2e/clipboard.sh
start_desktop

watched() {
    [ "$(vnc_viewers)" -gt 0 ]
}

watch=false
if [ "${1:-}" = --watch ]; then
    shift
    watch=true
    serve_vnc /out/vnc.sock view-only
    within 60 watched || echo "no VNC viewer came; the tests run anyway"
fi

after_failure() {
    screenshot "/out/$1.png"
}

# A window can outlive its process for a moment, and a test must not find the last test's window.
before_each() {
    within 5 no_windows || fail "the windows of the last test did not close"
    reset_desktop
}

open_window() {
    local name=$1 title=$2
    rm -f "/tmp/$name".log*
    python3 /e2e/recorder.py "$name" "$title" "/tmp/$name.log" &
    echo $! >"/tmp/$name.pid"
    # The first window of a run starts Python and GTK cold.
    within 10 window_exists "$name" || fail "the window $name did not open"
}

window_text() {
    cat "/tmp/$1.log.text" 2>/dev/null
}

expect_text() {
    expect_output "the text in $1" "$2" window_text "$1"
}

# Every key that went down came up again, counted by keycode: a remapped key reports a
# different keysym when it is released.
expect_every_key_released() {
    local held
    settle
    held=$(awk '$1 == "key-down" {count[$2]++; name[$2] = $3}
                $1 == "key-up" {count[$2]--}
                END {for (code in count) if (count[code] > 0) print name[code]}' "/tmp/$1.log")
    expect_eq "the keys still held" "$held" ""
}

first_key_pressed() {
    awk '$1 == "key-down" && $3 !~ /^(Shift|Control)_/ {print $3; exit}' "/tmp/$1.log"
}

key_arrived() {
    [ -n "$(first_key_pressed "$1")" ]
}

# GTK's modifier state when a key that matches the pattern went down: Shift is 1, Control 4.
key_state() {
    awk -v key="$2" '$1 == "key-down" && $3 ~ "^" key "$" {print $4; exit}' "/tmp/$1.log"
}

# The window fills the screen and has no decorations, so a position in it is a position on the
# screen. A desktop file that defines `pointer_position` keeps its own.
if ! declare -F pointer_position >/dev/null; then
    pointer_position() {
        awk '$1 == "pointer" {x = $2; y = $3} END {print "x:" x " y:" y}' "/tmp/$1.log"
    }
fi

# sway lists a window before it places it, and pointer events miss it until then. reset_desktop
# puts the pointer at 0,0, inside the window, so a placed window logs the pointer entering.
expect_placed() {
    within 5 grep -q '^pointer ' "/tmp/$1.log" || fail "the pointer never entered $1"
}

buttons() {
    awk -v kind="$2" '$1 == kind {print $2}' "/tmp/$1.log" | paste -sd' '
}

test_type_writes_any_character() {
    needs_any_character
    open_window first First
    activate first
    letme type 'héllo wörld ñ € 🎉'
    expect_text first 'héllo wörld ñ € 🎉'
    expect_every_key_released first
}

# 200 characters no layout has: more than the spare keys hold, so letme changes the keymap partway
# through.
long_text() {
    python3 -c 'print("".join(map(chr, range(0x4e00, 0x4e00 + 200))), end="")'
}

test_type_writes_more_characters_than_the_spare_keys_hold() {
    needs_any_character
    open_window first First
    activate first
    local text
    text=$(long_text)
    letme type "$text"
    expect_text first "$text"
    expect_every_key_released first
}

test_type_writes_shifted_characters() {
    open_window first First
    activate first
    letme type 'Hello World! @#$ ABC'
    expect_text first 'Hello World! @#$ ABC'
    expect_every_key_released first
}

test_type_presses_enter_and_tab() {
    open_window first First
    activate first
    letme type $'one\ttwo\nthree'
    expect_text first $'one\ttwo\nthree'
}

test_press_holds_the_modifiers_then_releases_every_key() {
    open_window first First
    activate first
    letme press ctrl+shift+t
    eventually grep -qE '^key-down [0-9]+ [tT] ' /tmp/first.log || fail "no T arrived"
    local state
    state=$(key_state first '[tT]')
    [ $((state & 5)) -eq 5 ] || fail "T arrived with modifier state $state; Shift (1) and Control (4) must be held"
    expect_every_key_released first
}

test_press_a_shifted_character() {
    open_window first First
    activate first
    letme press '!'
    eventually key_arrived first || fail "no key arrived"
    expect_eq "the key pressed" "$(first_key_pressed first)" exclam
    local state
    state=$(key_state first exclam)
    [ $((state & 1)) -eq 1 ] || fail "! arrived with modifier state $state; Shift (1) must be held"
    expect_every_key_released first
}

test_press_a_key_the_layout_lacks() {
    needs_a_shortcut_on_any_character
    open_window first First
    activate first
    letme press 'ctrl+é'
    eventually key_arrived first || fail "no key arrived"
    expect_eq "the key pressed" "$(first_key_pressed first)" eacute
    local state
    state=$(key_state first eacute)
    [ $((state & 4)) -eq 4 ] || fail "é arrived with modifier state $state; Control (4) must be held"
    expect_every_key_released first
}

test_move_puts_the_pointer_at_a_position() {
    open_window first First
    letme move 100 200
    expect_output "the pointer" "x:100 y:200" pointer_position first
}

test_move_by_moves_from_where_the_pointer_is() {
    open_window first First
    put_pointer 100 200
    letme move --by 10 -5
    expect_output "the pointer" "x:110 y:195" pointer_position first
}

test_click_presses_and_releases_a_button() {
    open_window first First
    expect_placed first
    put_pointer 200 200
    letme click
    letme click right
    expect_output "the buttons pressed in first" "1 3" buttons first button-down
    expect_output "the buttons released in first" "1 3" buttons first button-up
}

test_scroll_turns_the_wheel_by_steps() {
    open_window first First
    expect_placed first
    put_pointer 200 200
    letme scroll 0 2
    letme scroll -1 0
    expect_output "the wheel steps (x y)" "-1 2" wheel_steps first
}

# A desktop file sets KEYMAP=compositor where letme types only the characters of the compositor's
# keymap (libei). It sets KEYMAP=keysyms where the compositor types the other characters from
# their keysyms (ei_text) but drops the modifiers held for them.
needs_any_character() {
    [ "${KEYMAP:-}" != compositor ] || pending "letme types only the layout's characters on $desktop"
}

needs_a_shortcut_on_any_character() {
    case ${KEYMAP:-} in
        compositor) pending "letme presses only the layout's keys on $desktop" ;;
        keysyms) pending "$desktop drops the modifiers of a keysym its layout lacks, so letme refuses" ;;
    esac
}

# A desktop file sets FOCUS=unsupported where letme cannot focus a window.
needs_focus() {
    [ "${FOCUS:-}" != unsupported ] || pending "letme cannot focus a window on $desktop"
}

test_focus_by_class() {
    needs_focus
    open_window first First
    open_window second Second
    activate second
    letme focus --class first
    expect_output "the active window" first active_window
}

test_focus_by_class_ignores_case() {
    needs_focus
    open_window first First
    open_window second Second
    activate second
    letme focus --class FIRST
    expect_output "the active window" first active_window
}

test_focus_by_title() {
    needs_focus
    open_window first 'Alpha window'
    open_window second 'Beta window'
    activate second
    letme focus --title Alpha
    expect_output "the active window" first active_window
}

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
    while true; do clipboard_get >/dev/null 2>&1 || true; sleep 0.005; done &
    letme paste 'pasted past a manager'
    expect_text first 'pasted past a manager'
}

# A clipboard manager that reads once, after the paste keys, must not keep paste waiting for its
# limit.
test_paste_returns_once_the_window_has_read() {
    open_window first First
    activate first
    (sleep 0.05; clipboard_get >/dev/null 2>&1) &
    local start took
    start=$(date +%s%N)
    letme paste 'pasted once'
    took=$((($(date +%s%N) - start) / 1000000))
    expect_text first 'pasted once'
    [ "$took" -lt 1000 ] || fail "paste took $took ms: it waited out its limit, not for the window"
}

# GTK pastes on Shift+Insert too.
test_paste_presses_the_keys_it_is_given() {
    open_window first First
    activate first
    letme paste --keys shift+insert 'pasted with shift+insert'
    expect_text first 'pasted with shift+insert'
    expect_eq "the key pressed" "$(first_key_pressed first)" Insert
}

test_paste_leaves_the_text_on_the_clipboard_after_letme_exits() {
    open_window first First
    activate first
    letme paste 'still on the clipboard'
    expect_text first 'still on the clipboard'
    expect_eq "the clipboard" "$(clipboard_get)" 'still on the clipboard'
}

test_insert_types_short_text() {
    open_window first First
    activate first
    letme insert 'inserted text'
    expect_text first 'inserted text'
    expect_eq "the first key" "$(first_key_pressed first)" i
}

test_insert_pastes_lines_and_puts_the_clipboard_back() {
    open_window first First
    activate first
    printf 'kept' | clipboard_set
    letme insert $'two\nlines'
    expect_text first $'two\nlines'
    expect_eq "the first key" "$(first_key_pressed first)" v
    expect_output "the clipboard" kept clipboard_get
}

no_keeper() {
    ! pgrep -x letme >/dev/null
}

# letme lets go of the clipboard, and nothing is left to keep. On GNOME, mutter's clipboard manager
# keeps a copy of the text letme pastes, and puts it back when letme lets go of the clipboard.
test_insert_leaves_an_empty_clipboard_empty() {
    if reference_runs && [ "$desktop" = x11 ]; then
        pending "the reference restores with xclip, which cannot leave the clipboard without an owner"
    fi
    open_window first First
    activate first
    letme insert $'two\nlines'
    expect_text first $'two\nlines'
    within 3 no_keeper || fail "letme still keeps the clipboard"
    local status=0
    clipboard_get >/dev/null 2>&1 || status=$?
    expect_eq "the exit code of a read" "$status" 1
}

status=0
run_tests "$@" || status=$?
if $watch && watched; then
    echo "the desktop stays up until you close the viewer"
    while watched; do sleep 0.5; done
fi
exit "$status"
