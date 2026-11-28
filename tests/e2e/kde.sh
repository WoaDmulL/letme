# KDE: kwin_wayland on a virtual output, with xdg-desktop-portal and xdg-desktop-portal-kde.
# letme reaches input through the RemoteDesktop portal, the clipboard through ext-data-control-v1,
# and focus through KWin's scripting. The tests reach KWin through its scripting with gdbus, its
# log, wl-clipboard, a pointer of their own through KWin's EIS interface, and the windows' own
# record of when they are active.
#
# Nobody answers the portal's dialog here, so the permission store authorizes host apps for remote
# desktop, as KDE's settings let a user do for a headless machine.

TOKEN_FILE=/root/.local/state/letme/restore-token
KEYMAP=keysyms

start_desktop() {
    unset DISPLAY
    export HOME=/root XDG_RUNTIME_DIR=/tmp/runtime XDG_CURRENT_DESKTOP=KDE XDG_SESSION_TYPE=wayland
    export KDE_FULL_SESSION=true GDK_BACKEND=wayland QT_QPA_PLATFORM=wayland WAYLAND_DISPLAY=wayland-0
    mkdir -p -m 0700 "$XDG_RUNTIME_DIR"
    # The portals start on demand, with the bus's environment: it must name the desktop and the
    # Wayland socket.
    dbus-daemon --session --fork --address="unix:path=$XDG_RUNTIME_DIR/bus"
    export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus
    # KWin logs to the journal unless told otherwise; its EIS log shows each new client.
    QT_FORCE_STDERR_LOGGING=1 QT_LOGGING_RULES='kwin_libeis*=true' \
        kwin_wayland --virtual --no-lockscreen --width 1024 --height 768 >/tmp/kwin.log 2>&1 &
    within 10 test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" || fail "KWin did not start: $(tail -5 /tmp/kwin.log)"
    within 10 kwin_has_scripting || fail "KWin offers no scripting: $(tail -5 /tmp/kwin.log)"
    # A real desktop has a pointer; KWin on a virtual output has none.
    python3 /e2e/kwin-pointer.py hold >/tmp/pointer.ready &
    within 5 grep -q ready /tmp/pointer.ready || fail "the pointer did not appear: $(tail -5 /tmp/kwin.log)"
    gdbus call --session --dest org.freedesktop.impl.portal.PermissionStore \
        --object-path /org/freedesktop/impl/portal/PermissionStore \
        --method org.freedesktop.impl.portal.PermissionStore.Set kde-authorized true remote-desktop \
        "{'': ['yes']}" "<''>" >/dev/null
}

kwin_has_scripting() {
    gdbus introspect --session --dest org.kde.KWin --object-path /Scripting 2>/dev/null | grep -q loadScript
}

# Loads and runs a KWin script; the next call unloads it. KWin reads the file after `run`.
kwin_script() {
    local name=letme-e2e-script id
    gdbus call --session --dest org.kde.KWin --object-path /Scripting \
        --method org.kde.kwin.Scripting.unloadScript "$name" >/dev/null
    printf '%s\n' "$1" >"/tmp/$name.js"
    id=$(gdbus call --session --dest org.kde.KWin --object-path /Scripting \
        --method org.kde.kwin.Scripting.loadScript "/tmp/$name.js" "$name" | tr -dc 0-9)
    gdbus call --session --dest org.kde.KWin --object-path "/Scripting/Script$id" \
        --method org.kde.kwin.Script.run >/dev/null
}

serve_vnc() {
    echo "the virtual KWin serves no VNC here" >&2
}

vnc_viewers() {
    echo 0
}

screenshot() {
    :
}

# letme leaves a process that keeps the clipboard, in a process group of its own.
reset_desktop() {
    pkill -x wl-copy || true
    pkill -x letme || true
}

no_windows() {
    ! pgrep -f /e2e/recorder.py >/dev/null
}

window_exists() {
    grep -q 'xdg_toplevel#[0-9]*\.configure' "/tmp/$1.log.wayland" 2>/dev/null
}

# The window says when KWin activates it.
is_active() {
    [ "$(awk '$1 == "active" {state = $2} END {print state}' "/tmp/$1.log" 2>/dev/null)" = 1 ]
}

activate() {
    kwin_script "for (const w of workspace.windowList()) if (w.resourceClass === '$1') workspace.activeWindow = w;"
    within 5 is_active "$1" || fail "KWin did not activate $1"
}

active_window() {
    local log
    for log in /tmp/*.log; do
        is_active "$(basename "$log" .log)" && basename "$log" .log
    done
}

put_pointer() {
    python3 /e2e/kwin-pointer.py put "$1" "$2"
}

# KWin finds no render device in the container, so it never draws and never answers a window's
# frame callback. GTK holds pointer motion until its next frame, so the window logs only the
# pointer entering: the position comes from the protocol log, in the window's own pixels.
pointer_position() {
    sed -n -e 's/.*wl_pointer#[0-9]*\.enter([0-9]*, wl_surface#[0-9]*, \([-0-9.]*\), \([-0-9.]*\)).*/\1 \2/p' \
        -e 's/.*wl_pointer#[0-9]*\.motion([0-9]*, \([-0-9.]*\), \([-0-9.]*\)).*/\1 \2/p' "/tmp/$1.log.wayland" |
        awk '{x = sprintf("%.0f", $1); y = sprintf("%.0f", $2)} END {print "x:" x " y:" y}'
}

wheel_steps() {
    sed -n 's/.*wl_pointer#[0-9]*\.axis([0-9]*, \([01]\), \(-\{0,1\}[0-9.]*\)).*/\1 \2/p' "/tmp/$1.log.wayland" |
        awk '{steps[$1] += $2 / 15} END {print steps[1] + 0, steps[0] + 0}'
}

clipboard_set() {
    wl-copy ${1:+--type "$1"}
}

clipboard_get() {
    wl-paste --no-newline
}

kwin_log_mark() {
    wc -l </tmp/kwin.log
}

# The lines KWin logged since the mark.
kwin_log_since() {
    tail -n +"$(($1 + 1))" /tmp/kwin.log
}

test_portal_input_starts_a_session_that_hands_over_eis() {
    local mark
    mark=$(kwin_log_mark)
    letme press a || true
    eventually grep -q 'eis_handshake' <(kwin_log_since "$mark") ||
        fail "KWin saw no EIS client: $(kwin_log_since "$mark" | tail -5)"
}

test_portal_input_starts_a_session_and_keeps_its_token() {
    rm -f "$TOKEN_FILE"
    letme press a || true
    [ -s "$TOKEN_FILE" ] || fail "the portal gave no restore token"
    expect_eq "the token file's mode" "$(stat -c %a "$TOKEN_FILE")" 600
}

test_focus_by_pid() {
    open_window first First
    open_window second Second
    activate second
    letme focus --pid "$(cat /tmp/first.pid)"
    expect_output "the active window" first active_window
}

test_focus_fails_when_no_window_matches() {
    open_window first First
    local status=0 message
    message=$(letme focus --title Nothing 2>&1) || status=$?
    expect_eq "the exit code" "$status" 1
    expect_eq "the message" "$message" 'letme: no window title contains "Nothing"'
}
