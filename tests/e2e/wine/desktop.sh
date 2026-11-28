# Wine on Xvfb with openbox. Wine's windows are X11 windows that openbox manages, so xdotool sees
# which one is active, and Wine's clipboard is the X11 CLIPBOARD, which xclip reads and writes.

source /e2e/xclip.sh
source /e2e/openbox.sh

start_desktop() {
    start_x11_desktop
    # One wineserver and one set of Wine's services for the whole run. The services outlive the
    # program that starts them and keep its output open, so they start here, writing nowhere.
    wineserver --persistent
    wine cmd.exe /c exit </dev/null >/dev/null 2>&1 || fail "Wine did not start"
}
