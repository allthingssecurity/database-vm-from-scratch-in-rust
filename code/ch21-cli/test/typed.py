"""typed.py (chapter 21): types the lines of a file into a program on a
pseudo-terminal, each after the program's prompt, and prints the session
as the terminal shows it. It is how the shell session in section 21.6
was recorded: the shell sees a terminal, so it edits lines, keeps a
history and prints tables. POSIX only (the pty module).

    PLATODB_HISTORY=/tmp/h python3 test/typed.py session.txt \
        ../platodb/target/release/platodb shell work/shared.db
"""
import fcntl
import os
import pty
import re
import select
import struct
import sys
import termios
import time

PROMPTS = [b"platodb> ", b"   ...> "]
ESCAPE = re.compile(rb"\x1b\[[0-9;?]*[A-Za-z]")


def until_prompt(fd, t=30):
    """What the program printed up to its next prompt, and the prompt."""
    buf, end = b"", time.time() + t
    while time.time() < end:
        if not select.select([fd], [], [], 0.2)[0]:
            continue
        try:
            d = os.read(fd, 65536)
        except OSError:
            break
        if not d:
            break
        buf += d
        c = ESCAPE.sub(b"", buf).replace(b"\r", b"")
        for p in PROMPTS:
            if c.endswith(p):
                return c[: len(c) - len(p)].decode(), p.decode()
    return ESCAPE.sub(b"", buf).replace(b"\r", b"").decode(), None


lines = open(sys.argv[1]).read().splitlines()
pid, fd = pty.fork()
if pid == 0:
    os.execv(sys.argv[2], sys.argv[2:])
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 50, 120, 0, 0))
out, prompt = until_prompt(fd)
sys.stdout.write(out)
for line in lines:
    os.write(fd, line.encode() + b"\r")
    out, next_prompt = until_prompt(fd)
    # The terminal echoes the typed line first: print it after its prompt.
    out = out.split("\n", 1)[1] if "\n" in out else ""
    sys.stdout.write(prompt + line + "\n" + out)
    if next_prompt is None:
        break
    prompt = next_prompt
os.waitpid(pid, 0)
