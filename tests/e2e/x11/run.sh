#!/usr/bin/env bash
# Starts a desktop with no screen, then runs the tests on it.
set -euo pipefail

Xvfb :1 -screen 0 1024x768x24 -nolisten tcp >/tmp/xvfb.log 2>&1 &
export DISPLAY=:1
for _ in $(seq 50); do xprop -root >/dev/null 2>&1 && break; sleep 0.1; done

# openbox runs --startup once it manages windows. It announces itself earlier
# (_NET_SUPPORTING_WM_CHECK), and a window that maps in between is never shown.
openbox --startup 'touch /tmp/openbox-ready' >/tmp/openbox.log 2>&1 &
for _ in $(seq 100); do [ -e /tmp/openbox-ready ] && break; sleep 0.1; done
[ -e /tmp/openbox-ready ] || { echo "openbox did not start" >&2; exit 1; }

exec bash /e2e/x11/tests.sh "$@"
