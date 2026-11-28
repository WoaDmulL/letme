# The end-to-end runner. A test file defines test_* functions and calls `run_tests "$@"` last; an
# argument runs only the tests whose name contains it.
# Each test runs in its own subshell with `set -eE`; `before_each`, when defined, runs first.
# `after_failure`, when defined, runs after a test fails, while its windows are still open.
# Each test is its own process group, and what it leaves running in the background ends with it.

fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

# Ends a test that this desktop or this letme cannot pass. The runner counts it as pending, not
# failed.
pending() {
    printf '%s\n' "$*" >&2
    exit 77
}

# The reference is a script, and letme a binary. For a test of what the reference's tools lack.
reference_runs() {
    [ "$(head -c 2 /usr/local/bin/letme)" = '#!' ]
}

# Retries a check for up to 3 seconds: the desktop delivers events a little after letme returns.
eventually() {
    within 3 "$@"
}

within() {
    local seconds=$1
    shift
    for _ in $(seq $((seconds * 10))); do
        "$@" && return 0
        sleep 0.1
    done
    return 1
}

# Waits for the events still on their way after a check matched.
settle() {
    sleep 0.3
}

not_running() {
    ! kill -0 "$1" 2>/dev/null
}

expect_eq() {
    local what=$1 actual=$2 expected=$3
    [ "$actual" = "$expected" ] || fail "$what is $(printf %q "$actual"), expected $(printf %q "$expected")"
}

output_is() {
    local expected=$1
    shift
    [ "$("$@")" = "$expected" ]
}

# Runs the command until it prints the expected output, then once more after `settle`, so an extra
# event that trails the expected ones fails the check.
expect_output() {
    local what=$1 expected=$2 actual
    shift 2
    if eventually output_is "$expected" "$@"; then settle; fi
    actual=$("$@") || true
    expect_eq "$what" "$actual" "$expected"
}

run_tests() {
    local filter=${1:-} passed=0 failed=0 pending=0 output status test group
    # Job control gives each background job its own process group.
    set -m
    for test in $(declare -F | awk -v filter="$filter" '$3 ~ /^test_/ && index($3, filter) {print $3}'); do
        # A file, not $( ): the windows a test starts keep a pipe open, and $( ) waits for them.
        (
            set -eE
            trap 'printf "failed: %s\n" "$BASH_COMMAND" >&2' ERR
            if declare -F before_each >/dev/null; then before_each; fi
            "$test"
        ) >"/tmp/$test.output" 2>&1 &
        group=$!
        wait "$group"
        status=$?
        if [ "$status" -ne 0 ] && [ "$status" -ne 77 ] && declare -F after_failure >/dev/null; then
            after_failure "$test" >>"/tmp/$test.output" 2>&1 || true
        fi
        kill -- "-$group" 2>/dev/null || true
        output=$(cat "/tmp/$test.output")
        case $status in
            0) passed=$((passed + 1)); echo "ok       $test" ;;
            77) pending=$((pending + 1)); echo "pending  $test: $output" ;;
            *) failed=$((failed + 1)); echo "FAIL     $test"; printf '%s\n' "$output" | sed 's/^/         /' ;;
        esac
    done
    set +m
    echo
    echo "$passed passed, $failed failed, $pending pending"
    [ $((passed + failed)) -gt 0 ] || fail "no test ran"
    [ "$failed" -eq 0 ]
}
