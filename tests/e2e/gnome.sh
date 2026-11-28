# GNOME: headless mutter with xdg-desktop-portal and xdg-desktop-portal-gnome. letme reaches it
# through the RemoteDesktop and Clipboard portals. The tests reach it through mutter's own remote
# desktop interface (the clipboard, a keyboard and a pointer), its log, and the permission store.
#
# Nobody answers the portal's dialog here, so the permission store holds a restore token before
# the tests start, as if a user had allowed letme once: the GNOME portal then starts the session
# without a dialog, through the same restore path a real desktop takes.

FOCUS=unsupported
KEYMAP=compositor
TOKEN=letme_e2e
TOKEN_FILE=/root/.local/state/letme/restore-token

start_desktop() {
    unset DISPLAY
    export HOME=/root XDG_RUNTIME_DIR=/tmp/runtime XDG_CURRENT_DESKTOP=GNOME XDG_SESSION_TYPE=wayland
    export GDK_BACKEND=wayland WAYLAND_DISPLAY=wayland-0
    mkdir -p -m 0700 "$XDG_RUNTIME_DIR"
    # The portals start on demand, with the bus's environment: it must name the desktop.
    dbus-daemon --session --fork --address="unix:path=$XDG_RUNTIME_DIR/bus"
    export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus
    # Mutter maps a window at half its size and scales it up over 250 ms, and pointer positions in
    # the window are scaled with it until then.
    MUTTER_DEBUG=backend,eis MUTTER_DEBUG_DISABLE_ANIMATIONS=1 \
        mutter --headless --wayland --no-x11 --virtual-monitor 1024x768 >/tmp/mutter.log 2>&1 &
    within 10 test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" || fail "mutter did not start: $(tail -5 /tmp/mutter.log)"
    within 10 mutter_has_remote_desktop || fail "mutter offers no remote desktop: $(tail -5 /tmp/mutter.log)"
    # A real desktop has a keyboard and a pointer; headless mutter has neither.
    python3 /e2e/mutter-input.py hold >/tmp/devices.ready &
    within 5 grep -q ready /tmp/devices.ready || fail "the keyboard and pointer did not appear"
    allow_remote_desktop
}

mutter_has_remote_desktop() {
    gdbus introspect --session --dest org.gnome.Mutter.RemoteDesktop \
        --object-path /org/gnome/Mutter/RemoteDesktop >/dev/null 2>&1
}

# The restore data the GNOME portal saves for a session with keyboard, pointer and clipboard:
# (creation time, last use, device types, clipboard, screen cast streams).
allow_remote_desktop() {
    gdbus call --session --dest org.freedesktop.impl.portal.PermissionStore \
        --object-path /org/freedesktop/impl/portal/PermissionStore \
        --method org.freedesktop.impl.portal.PermissionStore.Set remote-desktop true "$TOKEN" \
        "{'': ['yes']}" "<('GNOME', uint32 1, <(int64 0, int64 0, uint32 3, true, @a(uuv) [])>)>" \
        >/dev/null
    mkdir -p "$(dirname "$TOKEN_FILE")"
    printf %s "$TOKEN" >"$TOKEN_FILE"
}

serve_vnc() {
    echo "headless mutter serves no VNC here" >&2
}

vnc_viewers() {
    echo 0
}

screenshot() {
    :
}

# letme leaves a process that keeps the clipboard, in a process group of its own. Mutter's
# clipboard manager keeps the text after its owner exits.
reset_desktop() {
    pkill -f mutter-clipboard.py || true
    pkill -x letme || true
    python3 /e2e/mutter-clipboard.py clear
}

no_windows() {
    ! pgrep -f /e2e/recorder.py >/dev/null
}

# Mutter configures a window before it maps and places it, and keys sent in between reach no
# window. It activates each new window once it has placed it, and the window says so. The window
# learns where the pointer is only when the pointer moves, so this puts it at 0,0, as reset_desktop
# does on X11 and sway.
window_exists() {
    is_active "$1" || return 1
    put_pointer 0 0
    echo "$1" >/tmp/newest-window
}

is_active() {
    [ "$(awk '$1 == "active" {state = $2} END {print state}' "/tmp/$1.log" 2>/dev/null)" = 1 ]
}

activate() {
    [ "$(cat /tmp/newest-window 2>/dev/null)" = "$1" ] ||
        pending "mutter alone offers no way to activate a window; the newest is active"
}

active_window() {
    local log
    for log in /tmp/*.log; do
        is_active "$(basename "$log" .log)" && basename "$log" .log
    done
}

put_pointer() {
    python3 /e2e/mutter-input.py put "$1" "$2"
}

# Mutter scrolls 10 units a wheel step, and says each step in wl_pointer.axis_value120, 120 a step.
wheel_steps() {
    sed -n 's/.*wl_pointer#[0-9]*\.axis_value120(\([01]\), \(-\{0,1\}[0-9]*\)).*/\1 \2/p' "/tmp/$1.log.wayland" |
        awk '{steps[$1] += $2 / 120} END {print steps[1] + 0, steps[0] + 0}'
}

# A GNOME session has no data control, so the clipboard goes through mutter's remote desktop
# interface, the one the portal uses too. `<&0`: without job control, bash gives a background
# command /dev/null for its input. The background command empties the file only once it runs, so
# the last owner's "ready" would pass for its own.
clipboard_set() {
    rm -f /tmp/clipboard-owner.ready
    python3 /e2e/mutter-clipboard.py set "${1:-text/plain;charset=utf-8}" <&0 >/tmp/clipboard-owner.ready &
    within 5 grep -q ready /tmp/clipboard-owner.ready || fail "mutter-clipboard.py did not take the clipboard"
}

clipboard_get() {
    python3 /e2e/mutter-clipboard.py get
}

# The lines mutter logged since the mark.
mutter_log_since() {
    tail -n +"$(($1 + 1))" /tmp/mutter.log
}

mutter_log_mark() {
    wc -l </tmp/mutter.log
}

test_portal_input_starts_a_session_that_hands_over_eis() {
    local mark
    mark=$(mutter_log_mark)
    letme press a || true
    eventually grep -q 'eis_handshake' <(mutter_log_since "$mark") ||
        fail "mutter saw no EIS client: $(mutter_log_since "$mark" | tail -5)"
}

test_portal_keeps_the_restore_token_private() {
    letme press a || true
    expect_eq "the restore token" "$(cat "$TOKEN_FILE")" "$TOKEN"
    expect_eq "the token file's mode" "$(stat -c %a "$TOKEN_FILE")" 600
    local stored
    stored=$(gdbus call --session --dest org.freedesktop.impl.portal.PermissionStore \
        --object-path /org/freedesktop/impl/portal/PermissionStore \
        --method org.freedesktop.impl.portal.PermissionStore.List remote-desktop)
    expect_eq "the tokens the portal keeps" "$stored" "(['$TOKEN'],)"
}

# A read that would open the dialog fails instead, and starts no session. Nobody answers the
# dialog here, so a read that opened it would run into the timeout.
expect_read_refused() {
    local status=0 message mark
    mark=$(mutter_log_mark)
    message=$(timeout 10 letme read 2>&1 >/dev/null) || status=$?
    allow_remote_desktop
    expect_eq "the exit code" "$status" 1
    expect_eq "the message" "$message" "letme: the desktop has not allowed remote control; allow it in the dialog the desktop shows the first time input or the clipboard is used"
    if mutter_log_since "$mark" | grep -q 'Enable clipboard'; then
        fail "the read started a remote desktop session"
    fi
}

test_portal_read_without_a_restore_token_opens_no_dialog() {
    rm "$TOKEN_FILE"
    expect_read_refused
}

# The portal opens its dialog for a token the permission store no longer holds, as after the
# user revoked it.
test_portal_read_with_a_revoked_token_opens_no_dialog() {
    gdbus call --session --dest org.freedesktop.impl.portal.PermissionStore \
        --object-path /org/freedesktop/impl/portal/PermissionStore \
        --method org.freedesktop.impl.portal.PermissionStore.Delete remote-desktop "$TOKEN" >/dev/null
    expect_read_refused
}

test_focus_is_unsupported() {
    local status=0 message
    message=$(letme focus --class nothing 2>&1) || status=$?
    expect_eq "the exit code" "$status" 1
    expect_eq "the message" "$message" "letme: this desktop offers no way to control the window focus"
}
