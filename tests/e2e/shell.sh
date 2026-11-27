# A shell on a desktop, to run letme by hand while a VNC viewer shows the screen.
# scripts/e2e.sh <desktop> --shell runs it as `bash --rcfile /e2e/shell.sh -i`, with DESKTOP set.

source /e2e/lib.sh
source "/e2e/$DESKTOP.sh"
start_desktop
serve_vnc /out/vnc.sock
python3 /e2e/recorder.py scratch Scratch /tmp/scratch.log >/dev/null 2>&1 &
# cargo replaces target/debug/letme on each build, and only the directory's mount sees the new one.
if [ -d /opt/letme ]; then PATH=/opt/letme:$PATH; fi
PS1="$DESKTOP \\$ "
cat <<HELP
$DESKTOP is running, with a recorder window open: /tmp/scratch.log holds its events and
/tmp/scratch.log.text its text. letme is $(command -v letme). Exit the shell to stop the desktop.
HELP
