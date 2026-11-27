# Darling on Xvfb. Darling's AppKit is an X11 client: its general pasteboard is the X11 CLIPBOARD,
# which xclip reads and writes from the Linux side.

source /e2e/xclip.sh

start_desktop() {
    export DISPLAY=:1
    Xvfb :1 -screen 0 1024x768x24 -nolisten tcp >/tmp/xvfb.log 2>&1 &
    within 5 xdpyinfo >/dev/null 2>&1 || fail "Xvfb did not start"
    # The first command makes the prefix and starts Darling's server, which later commands reuse.
    darling shell true >/tmp/darling-setup.log 2>&1 || fail "Darling did not start: $(tail -3 /tmp/darling-setup.log)"
    # Inside Darling the Linux root is /Volumes/SystemRoot. The link keeps /src, where the checkout
    # is mounted, at the same path on both sides, so the paths cargo builds into tests resolve.
    if [ -d /src ]; then darling shell ln -sfn /Volumes/SystemRoot/src /src; fi
}

is_mach_o() {
    [ "$(head -c 4 "$1" | od -An -tx1 | tr -d ' ')" = cffaedfe ]
}

# Darling logs that it finds no GPU, no host UUID and no Launch Services database.
without_darling_noise() {
    grep -v -e '^libEGL warning' -e '_CFGetHostUUIDString' -e 'launchservices.db' -e 'error opening!' || true
}
