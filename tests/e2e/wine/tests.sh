# usage: tests.sh [name]
# letme for Windows, under Wine on Xvfb. letme.exe sends its input into Wine, which never passes it
# to X11, so the windows are Wine's notepad and WineMine. A test reads notepad's text from the X11
# side: xdotool activates notepad and presses Ctrl+A, Ctrl+C, and xclip reads the clipboard. Wine
# 9.0 does not ask the window manager to activate the window letme brings forward, so focus is
# checked by where the keys typed next arrive, not by the active X11 window.

source /e2e/lib.sh
source /e2e/wine/desktop.sh
source /e2e/clipboard.sh
start_desktop

letme() {
    wine /opt/letme/letme.exe "$@"
}

no_windows() {
    ! xdotool search --onlyvisible --name 'Notepad$|^WineMine$' >/dev/null 2>&1
}

empty_clipboard() {
    printf 'x' | clipboard_set >/dev/null 2>&1
    pkill -x xclip || true
}

after_failure() {
    echo "active window: $(xdotool getactivewindow getwindowname 2>&1)"
    echo "notepad: $(notepad_text | head -c 300)"
}

before_each() {
    pkill -f 'notepad.exe|winemine.exe' || true
    within 5 no_windows || fail "the windows of the last test did not close"
    empty_clipboard
    settle
}

window_id() {
    xdotool search --onlyvisible --limit 1 --name "$1"
}

# The left edge and the size of the window: "x WIDTHxHEIGHT". openbox's frame puts the window a
# little right of and below where it is moved.
geometry() {
    xdotool getwindowgeometry "$1" | awk '/Position/ {split($2, at, ","); x = at[1]} /Geometry/ {size = $2} END {print x, size}'
}

# notepad at the top left, 500 by 400, and WineMine right of it, so the pointer can be put on one
# of them. The window opened last is the active one, once Wine has heard from X11 that it is.
open_notepad() {
    local id
    wine notepad >/dev/null 2>&1 &
    within 10 window_id 'Notepad$' >/dev/null || fail "notepad did not open"
    id=$(window_id 'Notepad$')
    xdotool windowsize "$id" 500 400
    xdotool windowmove "$id" 0 0
    within 5 placed "$id" '^[0-9] 500x400$' || fail "notepad is at $(geometry "$id")"
    xdotool windowactivate --sync "$id"
    settle
}

open_winemine() {
    local id
    wine winemine >/dev/null 2>&1 &
    within 10 window_id '^WineMine$' >/dev/null || fail "WineMine did not open"
    id=$(window_id '^WineMine$')
    xdotool windowmove "$id" 600 0
    within 5 placed "$id" '^6[0-9][0-9] ' || fail "WineMine is at $(geometry "$id")"
    xdotool windowactivate --sync "$id"
    settle
}

placed() {
    geometry "$1" | grep -q -- "$2"
}

activate_notepad() {
    xdotool windowactivate --sync "$(window_id 'Notepad$')"
}

NOTHING_COPIED='notepad copied nothing'

copied() {
    [ "$(clipboard_get 2>/dev/null)" != "$NOTHING_COPIED" ]
}

# Notepad's text, copied out with Ctrl+A, Ctrl+C. Empty, notepad copies nothing, so the clipboard
# first holds a mark that a copy replaces. Wine hears of the mark a moment after xclip takes the
# clipboard, and hearing it after the copy would replace the copy. The xclip serving the mark
# writes nowhere: it outlives a copy of nothing, and $( ) would wait for it.
notepad_text() {
    printf '%s' "$NOTHING_COPIED" | clipboard_set >/dev/null 2>&1
    settle
    activate_notepad
    xdotool key --clearmodifiers ctrl+a ctrl+c
    within 1 copied || return 0
    clipboard_get 2>/dev/null | tr -d '\r' || true
}

expect_notepad() {
    expect_output "the text in notepad" "$1" notepad_text
}

expect_failure() {
    local expected=$1 message status=0
    shift
    message=$(letme "$@" 2>&1 >/dev/null) || status=$?
    expect_eq "the exit code of letme $*" "$status" 1
    expect_eq "the message of letme $*" "$message" "letme: $expected"
}

pointer_position() {
    xdotool getmouselocation | cut -d' ' -f1-2
}

notepad_pid() {
    wine tasklist 2>/dev/null | awk '$1 == "notepad.exe" {print $2}'
}

test_type_writes_any_character() {
    open_notepad
    letme type 'héllo wörld ñ € 🎉'
    expect_notepad 'héllo wörld ñ € 🎉'
}

test_type_writes_shifted_characters() {
    open_notepad
    letme type 'Hello World! @#$ ABC'
    expect_notepad 'Hello World! @#$ ABC'
}

test_type_presses_enter_and_tab() {
    open_notepad
    letme type $'one\ttwo\nthree'
    expect_notepad $'one\ttwo\nthree'
}

# Ctrl+A selects all, so what is typed after replaces the text. Typing after waits for held
# modifiers, so the text arrives only if Ctrl and Shift came up.
test_press_holds_the_modifiers_then_releases_every_key() {
    open_notepad
    letme type 'replaced'
    letme press ctrl+a
    letme press shift+x
    letme type 'y'
    expect_notepad 'Xy'
}

test_press_a_shifted_character() {
    open_notepad
    letme press '!'
    letme press '@'
    expect_notepad '!@'
}

test_press_a_character_the_layout_lacks() {
    open_notepad
    letme press 'é'
    letme press '🎉'
    expect_notepad 'é🎉'
}

test_press_refuses_a_shortcut_on_a_character_the_layout_lacks() {
    open_notepad
    expect_failure "the keyboard layout lacks é, and letme has no key to put it on" press ctrl+é
    expect_notepad ''
}

test_keys_wait_for_a_held_modifier_to_be_released() {
    open_notepad
    xdotool keydown shift
    (sleep 0.5; xdotool keyup shift) &
    letme type 'after'
    expect_notepad 'after'
}

test_keys_fail_while_a_modifier_stays_held() {
    open_notepad
    xdotool keydown shift
    expect_failure "a modifier key is held down, and it would change what letme sends; release it" type 'x'
    xdotool keyup shift
    expect_notepad ''
}

test_paste_puts_text_in_the_window() {
    open_notepad
    letme paste 'pasted ü 🎉'
    expect_notepad 'pasted ü 🎉'
}

# A program reading the clipboard holds it open, and letme must wait for it to close the clipboard.
test_paste_waits_for_the_window_while_a_clipboard_manager_reads() {
    open_notepad
    while true; do clipboard_get >/dev/null 2>&1 || true; sleep 0.005; done &
    letme paste 'pasted past a manager'
    kill $!
    expect_notepad 'pasted past a manager'
}

test_focus_by_class() {
    open_notepad
    open_winemine
    letme focus --class notepad
    letme type 'focused'
    expect_notepad 'focused'
}

test_focus_by_title() {
    open_notepad
    open_winemine
    letme focus --title Untitled
    letme type 'focused'
    expect_notepad 'focused'
}

test_focus_by_pid() {
    open_notepad
    open_winemine
    letme focus --pid "$(notepad_pid)"
    letme type 'focused'
    expect_notepad 'focused'
}

test_focus_restores_a_minimized_window() {
    open_notepad
    open_winemine
    xdotool windowminimize --sync "$(window_id 'Notepad$')"
    letme focus --class notepad.exe
    xprop -id "$(window_id 'Notepad$')" WM_STATE | grep -q 'window state: Normal' \
        || fail "notepad is still minimized"
    letme type 'restored'
    expect_notepad 'restored'
}

test_focus_fails_when_no_window_matches() {
    open_notepad
    expect_failure 'no window has the class "note"' focus --class note
    expect_failure 'no window title contains "Nothing like it"' focus --title 'Nothing like it'
    expect_failure 'no window belongs to process 99999' focus --pid 99999
}

test_move_puts_the_pointer_at_a_position() {
    letme move 100 200
    expect_output "the pointer" "x:100 y:200" pointer_position
}

test_move_by_moves_from_where_the_pointer_is() {
    xdotool mousemove 100 200
    letme move --by 10 -5
    expect_output "the pointer" "x:110 y:195" pointer_position
}

test_move_refuses_a_point_on_no_monitor() {
    xdotool mousemove 100 200
    expect_failure "the desktop cannot place the pointer at 1024, 0" move 1024 0
    expect_failure "the desktop cannot place the pointer at -1, 0" move -1 0
    expect_eq "the pointer" "$(pointer_position)" "x:100 y:200"
}

# A hundred numbered lines in notepad, with the caret and the view on the first.
fill_notepad() {
    seq 100 | clipboard_set
    activate_notepad
    xdotool key --clearmodifiers ctrl+v ctrl+Home
}

# The lines that hold each of the letters, in order.
marked_lines() {
    notepad_text | awk -v marks="$1" 'BEGIN {count = split(marks, mark, "")}
        {for (i = 1; i <= count; i++) if (index($0, mark[i])) line[i] = NR}
        END {for (i = 1; i <= count; i++) {if (!line[i]) exit 1; printf "%s%s", line[i], (i < count ? " " : "\n")}}'
}

# Under Wine a click on a window in the back does not bring it forward: openbox never sees the
# click, and Wine leaves that to the window manager. So the click puts the caret in notepad, in
# front, on the line under the pointer.
test_click_lands_where_the_pointer_is() {
    open_notepad
    fill_notepad
    letme move 250 200
    letme click
    letme type 'here'
    eventually marked_lines h >/dev/null || fail "the text did not arrive"
    local line
    line=$(marked_lines h)
    [ "$line" -gt 5 ] || fail "the click put the caret on line $line, not on one below the top"
}

# A click puts the caret on the line under the pointer, and each click marks its line with a
# letter. The wheel moves the text three lines a step, so after ten steps down the click lands 30
# lines further, and after ten up back where it was. Under Wine a wheel turned right after keys can
# reach notepad after the click that follows it, hence the pause after typing. The pointer moves a
# little between clicks, which would otherwise make a double click.
test_scroll_turns_the_wheel_by_steps() {
    open_notepad
    fill_notepad
    letme move 200 200
    letme click
    letme type a
    settle
    letme scroll 0 10
    letme move --by 20 0
    letme click
    letme type b
    settle
    letme scroll 0 -10
    letme move --by 20 0
    letme click
    letme type c
    eventually marked_lines abc >/dev/null || fail "the marks did not arrive: $(notepad_text | grep '[abc]')"
    local first scrolled back
    read -r first scrolled back < <(marked_lines abc)
    expect_eq "the line 10 steps down from line $first" "$scrolled" $((first + 30))
    expect_eq "the line 10 steps back up" "$back" "$first"
}

test_copy_in_the_foreground_runs_until_another_program_copies() {
    pending "Windows keeps the clipboard itself, so copy --foreground returns at once"
}

test_copy_puts_an_image_on_the_clipboard() {
    base64 -d >/tmp/pixel.png <<<'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg=='
    letme copy --mime image/png </tmp/pixel.png
    xclip -selection clipboard -t image/png -o >/tmp/copied.png
    cmp /tmp/pixel.png /tmp/copied.png || fail "the image on the clipboard differs from the one copied"
}

test_read_returns_a_type_by_its_mime_name() {
    printf 'custom data' | clipboard_set application/x-letme
    expect_eq "the data read" "$(letme read --mime application/x-letme)" 'custom data'
}

# The HTML Format on the clipboard, from the offset its header gives for one name to the offset it
# gives for another. Wine offers the format to X11 under its own name, byte for byte.
html_format_between() {
    local data=/tmp/html_format start end
    xclip -selection clipboard -t 'HTML Format' -o >"$data"
    start=$(grep -a -m1 -o "^$1:[0-9]*" "$data" | cut -d: -f2)
    end=$(grep -a -m1 -o "^$2:[0-9]*" "$data" | cut -d: -f2)
    tail -c "+$((10#$start + 1))" "$data" | head -c "$((10#$end - 10#$start))"
}

# Wine gives X11 the fragment, cut out by the header's offsets, as text/html. The offsets count
# bytes, so the non-ASCII characters check them.
test_copy_puts_html_on_the_clipboard_as_html_format() {
    local html='<b>héllo</b> wörld 🎉'
    printf '%s' "$html" | letme copy --mime text/html
    expect_eq "text/html" "$(xclip -selection clipboard -t text/html -o)" "$html"
    expect_eq "the fragment" "$(html_format_between StartFragment EndFragment)" "$html"
    expect_eq "the document" "$(html_format_between StartHTML EndHTML)" \
        $'<html>\r\n<body>\r\n<!--StartFragment-->'"$html"$'<!--EndFragment-->\r\n</body>\r\n</html>'
}

# Wine wraps an X11 text/html in markers, without the <html> and <body> Windows apps write, and
# ends the fragment with a \n of its own.
test_read_returns_the_document_of_html_format() {
    printf '<b>héllo</b>' | clipboard_set text/html
    expect_eq "the HTML read" "$(letme read --mime text/html)" \
        $'<!--StartFragment--><b>héllo</b>\n<!--EndFragment-->'
}

# Wine offers Rich Text Format to X11 as text/rtf and text/richtext.
test_copy_puts_rtf_on_the_clipboard_as_rich_text_format() {
    local rtf='{\rtf1 {\b bold} plain}'
    printf '%s' "$rtf" | letme copy --mime text/rtf
    expect_eq "text/rtf" "$(xclip -selection clipboard -t text/rtf -o)" "$rtf"
    expect_eq "text/richtext" "$(xclip -selection clipboard -t text/richtext -o)" "$rtf"
}

test_read_returns_rich_text_format_by_either_rtf_mime_type() {
    local rtf='{\rtf1 {\b bold} plain}'
    printf '%s' "$rtf" | clipboard_set text/rtf
    expect_eq "text/rtf read" "$(letme read --mime text/rtf)" "$rtf"
    expect_eq "application/rtf read" "$(letme read --mime application/rtf)" "$rtf"
}

run_tests "$@"
