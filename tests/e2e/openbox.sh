# Xvfb on :1 with openbox, for X11 and for Wine, whose windows are X11 windows.

start_x11_desktop() {
    export DISPLAY=:1
    Xvfb :1 -screen 0 1024x768x24 -nolisten tcp >/tmp/xvfb.log 2>&1 &
    within 5 xprop -root >/dev/null 2>&1 || fail "Xvfb did not start"
    # openbox runs --startup once it manages windows. It announces itself earlier
    # (_NET_SUPPORTING_WM_CHECK), and a window that maps in between is never shown.
    openbox --startup 'touch /tmp/openbox-ready' >/tmp/openbox.log 2>&1 &
    within 10 test -e /tmp/openbox-ready || fail "openbox did not start"
}
