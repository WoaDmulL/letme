# usage: unit.sh <test binary>...
# Runs test binaries built for x86_64-apple-darwin under Darling. Each binary runs its tests, then
# each ignored test in a process of its own: those use the pasteboard, and under Darling two
# pasteboard tests in one process end in an Objective-C exception that aborts it.
# Darling's CoreGraphics lacks CGEventSetFlags, so the tests that make key events are skipped.

source /e2e/lib.sh
[ $# -gt 0 ] || fail "no test binaries"
source /e2e/darling/desktop.sh
start_desktop

skipped=(--skip a_key_event_carries --skip a_character_event_carries)
status=0
for binary in "$@"; do
    echo "== $binary"
    darling "$binary" "${skipped[@]}" 2>&1 | without_darling_noise
    [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    for test in $(darling "$binary" --ignored --list 2>/dev/null | sed -n 's/: test$//p'); do
        darling "$binary" --ignored --exact "$test" 2>&1 | without_darling_noise |
            grep -v -e '^running 1 test' -e '^test result' -e '^$'
        [ "${PIPESTATUS[0]}" -eq 0 ] || status=1
    done
done
exit $status
