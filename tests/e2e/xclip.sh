# The X11 CLIPBOARD through xclip, for X11 and for Darling, whose pasteboard it is.

clipboard_set() {
    xclip -selection clipboard ${1:+-t "$1"} -i
}

clipboard_get() {
    xclip -selection clipboard -o
}
