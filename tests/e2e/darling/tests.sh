# usage: tests.sh [name]
# letme for macOS, under Darling. The shared tests need windows that record keys and the pointer,
# and Darling has neither a window server that delivers posted events (its CGEventPost does
# nothing) nor Accessibility (its functions are stubs that report no permission). So these tests
# run the clipboard tests on Darling's pasteboard, which is the X11 CLIPBOARD, and check that
# keys, the pointer and focus fail with the error that names the missing permission.

source /e2e/lib.sh
source /e2e/darling/desktop.sh
source /e2e/clipboard.sh
start_desktop

NOT_TRUSTED="letme: macOS has not given the Accessibility permission to the app that runs letme; \
allow it in System Settings, Privacy & Security, Accessibility"

before_each() {
    pkill -x xclip || true
    pkill -x letme || true
}

# The reference is a Linux script; letme for macOS runs under Darling.
letme() {
    if is_mach_o /usr/local/bin/letme; then
        darling /usr/local/bin/letme "$@" 2> >(without_darling_noise >&2)
    else
        /usr/local/bin/letme "$@"
    fi
}

needs_letme() {
    is_mach_o /usr/local/bin/letme || pending "the reference has no Accessibility permission to miss"
}

expect_failure() {
    local message status=0
    message=$(letme "$@" 2>&1 >/dev/null) || status=$?
    expect_eq "the exit code of letme $*" "$status" 1
    expect_eq "the message of letme $*" "$message" "$NOT_TRUSTED"
}

# These replace the clipboard tests that Darling's pasteboard fails.

test_read_returns_a_large_clipboard_whole() {
    pending "Darling's pasteboard reads no data that comes in pieces: it logs \"Unimplemented: INCR support\""
}

test_read_fails_when_the_clipboard_lacks_the_type() {
    pending "Darling's pasteboard asks for the type without checking TARGETS, and xclip answers any type with its data"
}

test_copy_keeps_serving_after_letme_exits() {
    pending "Darling's pasteboard is an X11 selection that the copying process owns, and letme for macOS leaves the pasteboard to the system and exits"
}

test_copy_serves_a_large_clipboard_whole() {
    pending "Darling's pasteboard is an X11 selection that the copying process owns, and letme for macOS leaves the pasteboard to the system and exits"
}

test_copy_in_the_foreground_runs_until_another_program_copies() {
    pending "letme for macOS leaves the pasteboard to the system, so copy --foreground returns at once"
}

test_keys_report_the_missing_accessibility_permission() {
    needs_letme
    expect_failure type 'hello'
    expect_failure press ctrl+shift+t
    expect_failure paste 'pasted'
}

test_the_pointer_reports_the_missing_accessibility_permission() {
    needs_letme
    expect_failure move 100 200
    expect_failure move --by 10 -5
    expect_failure click right
    expect_failure scroll 0 2
}

test_focus_reports_the_missing_accessibility_permission() {
    needs_letme
    expect_failure focus --class com.apple.Terminal
    expect_failure focus --title Terminal
    expect_failure focus --pid 1
}

run_tests "$@"
