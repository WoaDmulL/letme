#!/usr/bin/env bash
# usage: tests/e2e/wine/run.sh cargo <args>
#        tests/e2e/wine/run.sh unit
#        tests/e2e/wine/run.sh e2e [name]
# letme for Windows, from Linux, in the Wine image. `cargo` runs cargo for x86_64-pc-windows-gnu,
# `unit` runs the unit and CLI tests under Wine, and `e2e` runs the end-to-end tests: letme.exe
# against Wine's notepad on Xvfb.
set -euo pipefail
cd "$(dirname "$0")/../../.."

image=letme-wine
target=x86_64-pc-windows-gnu
podman build --quiet --tag "$image" tests/e2e/wine >/dev/null

# The Linux build keeps target/; the Windows one goes to target/wine.
checkout=(--volume "$PWD:/src" --workdir /src --env CARGO_TARGET_DIR=/src/target/wine)
tests=(--volume "$PWD/tests/e2e:/e2e:ro")

# usage: in_image [podman run options] -- <command>
# label=disable: mount the checkout without relabeling its files for SELinux. --init: bash as the
# container's first process would ignore the signals podman passes on, such as Ctrl+C's.
in_image() {
    local options=()
    while [ "$1" != -- ]; do
        options+=("$1")
        shift
    done
    shift
    podman run --rm --init --network none --security-opt label=disable "${options[@]}" \
        "$image" "$@"
}

case ${1:?usage: run.sh cargo|unit|e2e [args]} in
    cargo)
        shift
        in_image "${checkout[@]}" -- cargo "$@" ;;
    unit)
        # Doc tests are left out: rustdoc runs them on Linux.
        in_image --timeout 900 "${checkout[@]}" "${tests[@]}" -- \
            bash /e2e/wine/unit.sh --target "$target" ;;
    e2e)
        shift
        in_image "${checkout[@]}" -- cargo build --locked --quiet --target "$target"
        in_image --timeout 300 "${tests[@]}" \
            --volume "$PWD/target/wine/$target/debug/letme.exe:/opt/letme/letme.exe:ro" -- \
            bash /e2e/wine/tests.sh "$@" ;;
    *)
        echo "usage: run.sh cargo|unit|e2e [args]" >&2
        exit 2 ;;
esac
