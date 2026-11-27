#!/usr/bin/env bash
# usage: tests/e2e/darling/run.sh cargo <args>
#        tests/e2e/darling/run.sh unit
# letme for macOS, from Linux, in the Darling image. `cargo` runs cargo for x86_64-apple-darwin,
# and `unit` runs the unit and CLI tests under Darling. `scripts/e2e.sh darling` runs the
# end-to-end tests.
set -euo pipefail
cd "$(dirname "$0")/../../.."

image=letme-darling
target=x86_64-apple-darwin
podman build --quiet --tag "$image" tests/e2e/darling >/dev/null

# label=disable: mount the checkout without relabeling its files for SELinux. The Linux build
# keeps target/; the macOS one goes to target/darling.
in_image() {
    podman run --rm --network none --security-opt label=disable \
        --volume "$PWD:/src" --workdir /src --env CARGO_TARGET_DIR=/src/target/darling \
        "$image" "$@"
}

case ${1:?usage: run.sh cargo|unit [args]} in
    cargo)
        shift
        in_image cargo "$@" ;;
    unit)
        # Doc tests are left out: rustdoc runs them on Linux.
        in_image cargo test --workspace --locked --target "$target" --lib --bins --tests --no-run \
            2>&1 | tee target/darling-no-run.log
        binaries=$(sed -n 's/^ *Executable .* (\(.*\))$/\/src\/\1/p' target/darling-no-run.log)
        if [ -z "$binaries" ]; then
            echo "found no test binary in cargo's output: target/darling-no-run.log" >&2
            exit 1
        fi
        # The container of `scripts/e2e.sh darling`, with the checkout for the test binaries.
        # shellcheck disable=SC2086 # one word per test binary
        timeout 900 podman run --rm --init --network none --security-opt label=disable \
            --cap-add SYS_ADMIN --tmpfs /root:rw,exec,size=3g \
            --volume "$PWD/tests/e2e:/e2e:ro" --volume "$PWD:/src:ro" \
            "$image" bash /e2e/darling/unit.sh $binaries ;;
    *)
        echo "usage: run.sh cargo|unit [args]" >&2
        exit 2 ;;
esac
