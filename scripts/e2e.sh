#!/usr/bin/env bash
# usage: scripts/e2e.sh <desktop> [--reference] [--watch | --shell] [name]
# Runs the end-to-end tests on a desktop (x11, sway, ei, gnome, kde, darling) in a container,
# against the letme built from this checkout, or with --reference against
# tests/e2e/reference/<desktop>, x11's for darling. ei is libei's demo EIS server; it and darling
# have no screen to show, and gnome and kde have no reference and no screen either. A name runs
# only the tests whose name contains it. Each failed test leaves the screen in
# target/e2e/<desktop>/<test>.png. --watch shows the screen in a VNC viewer while the tests run;
# --shell starts the desktop with a shell on it instead, to run letme by hand.
set -euo pipefail
cd "$(dirname "$0")/.."

desktop=${1:?usage: scripts/e2e.sh <desktop> [--reference] [--watch | --shell] [name]}
shift
use_reference=false
mode=test
while [ $# -gt 0 ]; do
    case $1 in
        --reference) use_reference=true ;;
        --watch) mode=watch ;;
        --shell) mode=shell ;;
        *) break ;;
    esac
    shift
done

case $desktop in
    darling)
        if [ "$mode" != test ]; then
            echo "darling has no screen to show" >&2
            exit 2
        fi
        image=letme-darling
        context=tests/e2e/darling
        reference=x11
        build=(tests/e2e/darling/run.sh cargo build --locked --quiet --target x86_64-apple-darwin)
        letme=target/darling/x86_64-apple-darwin/debug/letme
        # Darling unshares namespaces, and its prefix in /root is an overlay whose upper and work
        # directories must share a filesystem.
        options=(--cap-add SYS_ADMIN --tmpfs /root:rw,exec,size=3g)
        tests=(/e2e/darling/tests.sh)
        ;;
    ei)
        if [ "$mode" != test ]; then
            echo "ei has no screen to show" >&2
            exit 2
        fi
        image=letme-ei
        context=tests/e2e/ei
        reference=ei
        build=(cargo build --locked --quiet)
        letme=target/debug/letme
        options=()
        tests=(/e2e/ei/tests.sh)
        ;;
    gnome | kde)
        if [ "$mode" != test ] || $use_reference; then
            echo "$desktop has no screen to show and no reference" >&2
            exit 2
        fi
        image=letme-$desktop
        context=tests/e2e/$desktop
        build=(cargo build --locked --quiet)
        letme=target/debug/letme
        options=()
        tests=(/e2e/tests.sh "$desktop")
        ;;
    *)
        if [ ! -e "tests/e2e/reference/$desktop" ]; then
            echo "no desktop $desktop: x11, sway, ei, gnome, kde or darling" >&2
            exit 2
        fi
        image=letme-e2e
        context=tests/e2e
        reference=$desktop
        build=(cargo build --locked --quiet)
        letme=target/debug/letme
        options=()
        tests=(/e2e/tests.sh "$desktop")
        ;;
esac

if $use_reference; then
    mounts=(--volume "$PWD/tests/e2e/reference/$reference:/usr/local/bin/letme:ro")
else
    "${build[@]}"
    if [ "$mode" = shell ]; then
        # cargo replaces the file on each build, and a mounted file would stay the old one.
        mounts=(--volume "$PWD/$(dirname "$letme"):/opt/letme:ro")
    else
        mounts=(--volume "$PWD/$letme:/usr/local/bin/letme:ro")
    fi
fi

out=target/e2e/$desktop
mkdir -p "$out"
find "$out" -maxdepth 1 \( -name '*.png' -o -name vnc.sock \) -delete

podman build --quiet --tag "$image" "$context" >/dev/null

# The viewer reaches the desktop through a socket, so the container needs no network.
open_viewer() {
    local socket=$PWD/$out/vnc.sock
    if ! command -v vncviewer >/dev/null; then
        echo "no vncviewer: connect a VNC viewer to $socket" >&2
        return
    fi
    (
        for _ in $(seq 300); do
            if [ -S "$socket" ]; then exec vncviewer "$socket" >/dev/null 2>&1; fi
            sleep 0.1
        done
    ) &
    viewer=$!
}

# label=disable: mount tests/e2e, letme and target/e2e without relabeling them for SELinux.
# --init: bash as the container's first process would ignore the timeout's signal.
run=(podman run --rm --init --network none --security-opt label=disable "${options[@]}"
    --volume "$PWD/tests/e2e:/e2e:ro" --volume "$PWD/$out:/out" "${mounts[@]}")

viewer=
status=0
case $mode in
    # timeout: a test that waits on something that never comes must not hang the run.
    test) timeout 300 "${run[@]}" "$image" bash "${tests[@]}" "$@" || status=$? ;;
    # An hour, to look at the desktop after the tests.
    watch)
        open_viewer
        timeout 3600 "${run[@]}" "$image" bash "${tests[@]}" --watch "$@" || status=$?
        ;;
    shell)
        open_viewer
        "${run[@]}" -it --env DESKTOP="$desktop" "$image" bash --rcfile /e2e/shell.sh -i || status=$?
        ;;
esac
if [ -n "$viewer" ]; then kill "$viewer" 2>/dev/null || true; fi

screens=$(find "$out" -maxdepth 1 -name '*.png' | sort)
if [ -n "$screens" ]; then printf 'the screen when each test failed:\n%s\n' "$screens"; fi
exit "$status"
