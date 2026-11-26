"""A window that writes down everything it receives.

usage: recorder.py <name> <title> <log>

Writes one event per line to <log>, and the text in the window to <log>.text.
"""

import os
import sys
import tkinter

name, title, log_path = sys.argv[1:4]

root = tkinter.Tk(className=name)
root.title(title)
root.geometry("400x300+50+50")
text = tkinter.Text(root)
text.pack(fill="both", expand=True)
text.focus_set()

log = open(log_path, "w", buffering=1, encoding="utf-8")


def record(*fields):
    log.write(" ".join(str(field) for field in fields) + "\n")


text.bind("<KeyPress>", lambda event: record("key-down", event.keycode, event.keysym, event.state))
text.bind("<KeyRelease>", lambda event: record("key-up", event.keycode, event.keysym, event.state))
text.bind("<ButtonPress>", lambda event: record("button-down", event.num))
text.bind("<ButtonRelease>", lambda event: record("button-up", event.num))


# A check reads the file while the window writes it, so it must never see half a file.
def save_text():
    with open(log_path + ".text.new", "w", encoding="utf-8") as file:
        file.write(text.get("1.0", "end-1c"))
    os.replace(log_path + ".text.new", log_path + ".text")
    root.after(50, save_text)


save_text()
root.mainloop()
