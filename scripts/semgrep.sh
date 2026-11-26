#!/usr/bin/env bash
set -uo pipefail
cd "$(dirname "$0")/.."

version=1.182.1  # keep in sync with .github/workflows/ci.yml
if [ "$(semgrep --version 2>/dev/null)" = "$version" ]; then sg=(semgrep); else sg=(uvx --from "semgrep==$version" semgrep); fi
scan=("${sg[@]}" scan --metrics off --quiet --error)

status=0
run() { "$@" || status=1; }
run "${sg[@]}" --test --metrics off semgrep
run "${scan[@]}" --config semgrep/letme.yml src
run "${scan[@]}" --config semgrep/placement.yml src
exit $status
