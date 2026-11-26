# List the recipes
default:
    @just --list

# Run every CI check, the fastest to fail first
check: fmt-check clippy test doc semgrep

# Format the code
fmt:
    cargo fmt

# Fail when the code is not formatted
fmt-check:
    cargo fmt --check

# Build with the oldest Rust that Cargo.toml promises (needs rustup)
msrv:
    cargo +1.85 check --all-targets --locked

# Lint with every warning as an error
clippy:
    cargo clippy --all-targets --locked -- -D warnings

# Run the tests
test *args:
    cargo test --locked {{ args }}

# Build the docs with every warning as an error
doc:
    RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --locked

# Test the semgrep rules, then scan the code, as CI does
semgrep:
    ./scripts/semgrep.sh

# Run the end-to-end tests of one environment in a container (`just e2e x11 --reference`)
e2e environment *args:
    ./scripts/e2e.sh {{ environment }} {{ args }}

# Lint the Windows and macOS code from Linux (needs rustup with both targets)
check-cross:
    cargo clippy --all-targets --locked --target x86_64-pc-windows-msvc -- -D warnings
    cargo clippy --all-targets --locked --target aarch64-apple-darwin -- -D warnings

# Run `just check` before every commit
install-hooks:
    hooks="$(git rev-parse --git-path hooks)" && printf '#!/bin/sh\nexec just check\n' > "$hooks/pre-commit" && chmod +x "$hooks/pre-commit"
