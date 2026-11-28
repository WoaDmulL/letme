# usage: tests.sh [name]
# letme as a libei sender, against libei's eis-demo-server, which prints each event a client
# sends. The server reads each key with its own xkbcommon state for the layout it was started
# with, so its output shows the character a key typed. Each test starts its own server.

source /e2e/lib.sh

export XDG_RUNTIME_DIR=/tmp/runtime
mkdir -p -m 0700 "$XDG_RUNTIME_DIR"
unset WAYLAND_DISPLAY DISPLAY

# Starts a server with the XKB layout $1, or with no keymap without $1, and points letme at it.
start_server() {
    local layout=${1:-}
    export LIBEI_SOCKET=eis-$BASHPID
    eis-demo-server --socketpath="$XDG_RUNTIME_DIR/$LIBEI_SOCKET" ${layout:+--layout="$layout"} \
        >/tmp/eis.log 2>&1 &
    within 5 test -S "$XDG_RUNTIME_DIR/$LIBEI_SOCKET" || fail "eis-demo-server did not start"
}

# The server's lines about what a client did, without its colors, clock and polling.
events() {
    sed 's/\x1b\[[0-9;]*m//g' /tmp/eis.log |
        sed -n 's/^EIS socket server: //p' |
        grep -v -e '^now: ' -e '^sync$' -e '^frame timestamp: ' || true
}

# The characters the server's keymap gave each key press.
typed() {
    events | sed -n 's/^key [0-9]* (press) \[\(.*\)\]$/\1/p' | tr -d '\n'
}

# Each key event: the evdev code, then press or release.
keys() {
    events | sed -n 's/^key \([0-9]*\) (\(press\|release\)).*/\1 \2/p'
}

# Each keysym sent on the text device, then press or release.
text_keysyms() {
    events | sed -n 's/^text keysym \([0-9]*\) \[.*\] (\(press\|release\))$/\1 \2/p'
}

held_keys() {
    keys | awk '$2 == "press" { down[$1]++ } $2 == "release" { down[$1]-- }
        END { for (key in down) if (down[key] != 0) print key }'
}

pointer_events() {
    events | grep -e '^motion by ' -e '^absmotion to ' -e '^button ' -e '^scroll ' || true
}

# Fails the test unless letme exits with 1, and prints letme's message.
expect_failure() {
    local message status=0
    message=$(letme "$@" 2>&1 >/dev/null) || status=$?
    expect_eq "the exit code of letme $*" "$status" 1
    printf '%s\n' "$message"
}

test_type_sends_the_keys_that_type_the_text_in_the_servers_layout() {
    start_server us
    letme type 'Hello, World! ~1'
    expect_output "the typed text" 'Hello, World! ~1' typed
    expect_eq "the keys still down" "$(held_keys)" ""
}

test_type_holds_shift_and_altgr_for_the_levels_of_a_german_layout() {
    start_server de
    letme type 'zY@€ßÄ{'
    expect_output "the typed text" 'zY@€ßÄ{' typed
    expect_eq "the keys still down" "$(held_keys)" ""
}

test_type_types_cyrillic_on_a_russian_layout() {
    start_server ru
    letme type 'Привет, мир'
    expect_output "the typed text" 'Привет, мир' typed
}

test_type_presses_enter_and_tab_between_the_text() {
    start_server us
    letme type $'a\tb\nc'
    expect_output "the keys" "$(printf '%s\n' '30 press' '30 release' '15 press' '15 release' \
        '48 press' '48 release' '28 press' '28 release' '46 press' '46 release')" keys
}

# ф is U+0444: the keysym 0x1000444.
test_type_sends_a_character_the_layout_lacks_as_its_keysym_on_the_text_device() {
    start_server de
    letme type 'aф'
    expect_output "the typed text" a typed
    expect_output "the text keysyms" "$(printf '%s\n' '16778308 press' '16778308 release')" \
        text_keysyms
}

test_press_sends_a_key_the_layout_lacks_as_its_keysym_on_the_text_device() {
    start_server de
    letme press ф
    expect_output "the text keysyms" "$(printf '%s\n' '16778308 press' '16778308 release')" \
        text_keysyms
}

test_press_refuses_a_shortcut_on_a_key_the_layout_lacks() {
    start_server de
    message=$(expect_failure press ctrl+ф)
    expect_eq "the message" "$message" \
        "letme: the keyboard layout lacks ф, and letme has no key to put it on"
    settle
    expect_eq "the text keysyms" "$(text_keysyms)" ""
    expect_eq "the keys still down" "$(held_keys)" ""
}

test_type_uses_the_keys_of_a_us_layout_when_the_server_sends_no_keymap() {
    start_server
    letme type 'A1'
    expect_output "the keys" "$(printf '%s\n' '42 press' '30 press' '30 release' '42 release' \
        '2 press' '2 release')" keys
}

test_press_holds_the_modifiers_around_the_key_and_releases_in_reverse() {
    start_server us
    letme press ctrl+shift+t
    expect_output "the keys" "$(printf '%s\n' '29 press' '42 press' '20 press' '20 release' \
        '42 release' '29 release')" keys
}

test_press_finds_a_latin_shortcut_key_in_another_layout() {
    start_server ru,us
    letme press ctrl+c
    expect_output "the keys" "$(printf '%s\n' '29 press' '46 press' '46 release' '29 release')" keys
}

# The key of c in the US layout would type с in the active Russian one.
test_type_sends_a_character_of_another_layout_as_its_keysym_not_on_that_layouts_key() {
    start_server ru,us
    letme type 'c'
    expect_output "the text keysyms" "$(printf '%s\n' '99 press' '99 release')" text_keysyms
    expect_eq "the keys" "$(keys)" ""
}

test_keys_are_sent_inside_one_emulation() {
    start_server us
    letme type 'ab'
    expect_output "the keyboard's events" "$(printf '%s\n' \
        'Device test keyboard may start sending events' \
        'key 30 (press) [a]' 'key 30 (release) [a]' 'key 48 (press) [b]' 'key 48 (release) [b]' \
        'Device test keyboard will no longer send events')" \
        eval "events | grep -e '^key ' -e '^Device test keyboard \(may start\|will no longer\) send'"
}

test_each_key_event_is_a_frame_of_its_own() {
    start_server us
    letme type 'abc'
    eventually output_is 6 eval "keys | wc -l"
    frames=$(sed 's/\x1b\[[0-9;]*m//g' /tmp/eis.log | grep -c '^EIS socket server: frame timestamp: ')
    expect_eq "the frames" "$frames" 6
}

test_move_places_the_pointer_in_the_absolute_devices_region() {
    start_server us
    letme move 100 200
    letme move 1919 1079
    expect_output "the pointer events" "$(printf '%s\n' 'absmotion to 100.00/200.00' \
        'absmotion to 1919.00/1079.00')" pointer_events
}

test_move_outside_the_region_fails_and_sends_nothing() {
    start_server us
    message=$(expect_failure move 1920 0)
    expect_eq "the message" "$message" "letme: the desktop cannot place the pointer at 1920, 0"
    settle
    expect_eq "the pointer events" "$(pointer_events)" ""
}

test_move_by_sends_relative_motion() {
    start_server us
    letme move --by 10 -5
    expect_output "the pointer events" 'motion by 10.00/-5.00' pointer_events
}

test_click_presses_and_releases_the_evdev_button() {
    start_server us
    letme click
    letme click right
    letme click middle
    expect_output "the pointer events" "$(printf '%s\n' 'button 272 (press)' \
        'button 272 (release)' 'button 273 (press)' 'button 273 (release)' 'button 274 (press)' \
        'button 274 (release)')" pointer_events
}

test_scroll_sends_wheel_steps_with_down_and_right_positive() {
    start_server us
    letme scroll 0 2
    letme scroll -1 0
    expect_output "the pointer events" "$(printf '%s\n' 'scroll discrete 0/240' \
        'scroll discrete -120/0')" pointer_events
}

run_tests "$@"
