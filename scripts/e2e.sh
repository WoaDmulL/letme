#!/usr/bin/env bash
# usage: scripts/e2e.sh <environment> [--reference] [name]
# Runs the end-to-end tests of tests/e2e/<environment> in a container, against the letme built
# from this checkout, or with --reference against tests/e2e/<environment>/reference/letme. A name
# runs only the tests whose name contains it.
set -euo pipefail
cd "$(dirname "$0")/.."

environment=${1:?usage: scripts/e2e.sh <environment> [--reference] [name]}
shift
image="letme-e2e-$environment"

if [ "${1:-}" = --reference ]; then
    shift
    binary="$PWD/tests/e2e/$environment/reference/letme"
else
    cargo build --locked --quiet
    binary="$PWD/target/debug/letme"
fi

podman build --quiet --tag "$image" "tests/e2e/$environment" >/dev/null

# label=disable: mount the checkout without relabeling its files for SELinux.
# timeout: a test that waits on something that never comes must not hang the run.
timeout 300 podman run --rm --network none --security-opt label=disable \
    --volume "$PWD/tests/e2e:/e2e:ro" \
    --volume "$binary:/usr/local/bin/letme:ro" \
    "$image" "/e2e/$environment/run.sh" "$@"
