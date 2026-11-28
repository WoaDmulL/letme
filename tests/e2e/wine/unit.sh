# usage: unit.sh <cargo test options>
# Runs the unit and CLI tests for Windows under Wine (cargo's runner), then the ignored tests,
# which need a desktop: here it is Wine's, on its own display.

source /e2e/lib.sh
source /e2e/wine/desktop.sh
start_desktop

status=0
cargo test --workspace --locked --lib --bins --tests "$@" || status=1
# The clipboard is one per desktop, so these run one at a time.
cargo test --workspace --locked --lib --bins --tests "$@" -- --ignored --test-threads=1 || status=1
exit $status
