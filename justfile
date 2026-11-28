# List the recipes
default:
    @just --list

# Run every CI check, the fastest to fail first
check: fmt-check clippy test doc semgrep

# Format the code
fmt:
    cargo fmt --all

# Fail when the code is not formatted
fmt-check:
    cargo fmt --all --check

# Build with the oldest Rust that Cargo.toml promises (needs rustup)
msrv:
    cargo +1.85 check --workspace --all-targets --locked

# Lint with every warning as an error
clippy:
    cargo clippy --workspace --all-targets --locked -- -D warnings

# Run the tests
test *args:
    cargo test --workspace --locked {{ args }}

# Build the docs with every warning as an error
doc:
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked

# Test the semgrep rules, then scan the code, as CI does
semgrep:
    ./scripts/semgrep.sh

# Run the end-to-end tests on one desktop (x11, sway, ei, gnome, kde, darling) in a container (`just e2e sway --reference`, `--watch`, `--shell`)
e2e desktop *args:
    ./scripts/e2e.sh {{ desktop }} {{ args }}

# Lint the macOS code for x86_64-apple-darwin in the Darling image
clippy-macos:
    ./tests/e2e/darling/run.sh cargo clippy --workspace --all-targets --locked --target x86_64-apple-darwin -- -D warnings

# Run the unit and CLI tests for macOS under Darling, in a container
test-macos:
    ./tests/e2e/darling/run.sh unit

# Lint the Windows code for x86_64-pc-windows-gnu in the Wine image
clippy-windows:
    ./tests/e2e/wine/run.sh cargo clippy --workspace --all-targets --locked --target x86_64-pc-windows-gnu -- -D warnings

# Run the unit and CLI tests for Windows under Wine, then the ignored ones that need a desktop, in a container
test-windows:
    ./tests/e2e/wine/run.sh unit

# Run the end-to-end tests for Windows under Wine, against its notepad, in a container (`just e2e-windows paste`: only the tests whose name contains `paste`)
e2e-windows *args:
    ./tests/e2e/wine/run.sh e2e {{ args }}

# Lint the Windows and macOS code from Linux (needs rustup with both targets)
check-cross:
    cargo clippy --workspace --all-targets --locked --target x86_64-pc-windows-msvc -- -D warnings
    cargo clippy --workspace --all-targets --locked --target aarch64-apple-darwin -- -D warnings

# Run `just check` before every commit
install-hooks:
    hooks="$(git rev-parse --git-path hooks)" && printf '#!/bin/sh\nexec just check\n' > "$hooks/pre-commit" && chmod +x "$hooks/pre-commit"
