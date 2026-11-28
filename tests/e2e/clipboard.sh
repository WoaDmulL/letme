# The clipboard tests, for every desktop and for Darling.

test_read_returns_the_clipboard_text() {
    printf 'from the desktop ü 🎉' | clipboard_set
    expect_eq "the text read" "$(letme read)" 'from the desktop ü 🎉'
}

test_read_returns_an_image_byte_for_byte() {
    base64 -d >/tmp/pixel.png <<<'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg=='
    clipboard_set image/png </tmp/pixel.png
    letme read --mime image/png >/tmp/read.png
    cmp /tmp/pixel.png /tmp/read.png || fail "the image read differs from the one copied"
}

# On X11, data too large for one request comes in pieces (INCR).
test_read_returns_a_large_clipboard_whole() {
    head -c 3000000 /dev/urandom | base64 -w0 >/tmp/large.txt
    clipboard_set </tmp/large.txt
    letme read >/tmp/large.read
    cmp /tmp/large.txt /tmp/large.read || fail "read $(wc -c </tmp/large.read) bytes that differ from the $(wc -c </tmp/large.txt) copied"
}

test_read_fails_when_nothing_owns_the_clipboard() {
    local status=0 message
    message=$(letme read 2>&1 >/dev/null) || status=$?
    expect_eq "the exit code" "$status" 1
    expect_eq "the message" "$message" "letme: the clipboard holds no text/plain;charset=utf-8"
}

test_read_fails_when_the_clipboard_lacks_the_type() {
    printf 'only text' | clipboard_set
    local status=0 message
    message=$(letme read --mime image/png 2>&1 >/dev/null) || status=$?
    expect_eq "the exit code" "$status" 1
    expect_eq "the message" "$message" "letme: the clipboard holds no image/png"
}

test_copy_keeps_serving_after_letme_exits() {
    printf 'copied ü' | letme copy
    expect_eq "the clipboard" "$(clipboard_get)" 'copied ü'
}

# On X11, data too large for one request goes in pieces (INCR).
test_copy_serves_a_large_clipboard_whole() {
    head -c 3000000 /dev/urandom | base64 -w0 >/tmp/large.txt
    letme copy </tmp/large.txt
    clipboard_get >/tmp/large.read
    cmp /tmp/large.txt /tmp/large.read || fail "read $(wc -c </tmp/large.read) bytes that differ from the $(wc -c </tmp/large.txt) copied"
}

test_copy_in_the_foreground_runs_until_another_program_copies() {
    printf 'held' | letme copy --foreground &
    local copier=$!
    eventually output_is held clipboard_get || fail "the clipboard never held the text"
    kill -0 "$copier" 2>/dev/null || fail "letme copy --foreground exited while it owned the clipboard"
    printf 'taken' | clipboard_set
    within 3 not_running "$copier" || fail "letme copy --foreground kept running after another program copied"
}
