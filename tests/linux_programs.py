#!/usr/bin/env python3
"""Type `linux <program>` for real Linux programs and compare what they print with Linux itself.

    linux_programs.py <QEMU monitor socket> <serial log> <folder with the programs>

Every program is started here on the host too, and its lines must come out the same on Toren, in
one piece. The monitor gets the keys. Exit status 0 if all programs agreed; QEMU is stopped at the
end in either case.
"""
import os
import re
import socket
import subprocess
import sys
import time
from pathlib import Path

RUNS = [
    # Program, arguments, seconds it may take on Toren, and what the runtime says about calls that it
    # does not know.
    ("linux-hello", ["one", "two"], 30, ""),
    ("linux-hello-pie", [], 30, ""),
    ("linux-edges", [], 60, "linux: system call 5000 is not supported\n"),
]
PROMPT = b"toren:/>"
KEYS = {" ": "spc", "-": "minus"}


def text(log):
    data = log.read_bytes() if log.exists() else b""
    return re.sub(rb"\x1b\[[0-9;]*m", b"", data).replace(b"\r", b"")


def wait_for_prompt(log, start, seconds):
    """The output after `start`, up to the next prompt."""
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        new = text(log)[start:]
        if PROMPT in new:
            return new[: new.index(PROMPT)]
        time.sleep(0.05)
    raise TimeoutError(f"no prompt after {seconds} s; the output so far:\n{text(log)[start:].decode(errors='replace')}")


def main():
    monitor, log, programs = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3])
    wait_for_prompt(log, 0, 120)
    # The drivers write to the log for a moment after the first prompt.
    size = -1
    while size != len(text(log)):
        size = len(text(log))
        time.sleep(2)
    failed = 0
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(3)
        connection.connect(monitor)

        def send(command):
            connection.sendall(command.encode() + b"\n")
            time.sleep(0.12)

        try:
            for name, arguments, seconds, note in RUNS:
                native = subprocess.run(
                    [name, *arguments], executable=programs / name, env={}, stdin=subprocess.DEVNULL,
                    stdout=subprocess.PIPE, timeout=30, check=False,
                    # Programs on Toren are never root.
                    user="nobody" if os.geteuid() == 0 else None)
                line = " ".join(["linux", name, *arguments])
                start = len(text(log))
                for key in line:
                    send(f"sendkey {KEYS.get(key, key)} 40")
                send("sendkey ret 40")
                output = wait_for_prompt(log, start, seconds)
                expected = native.stdout + note.encode()
                if native.returncode != 0:
                    expected += f"The program ended: Exited({native.returncode})\n".encode()
                if output == line.encode() + b"\n" + expected:
                    print(f"{line}: {len(native.stdout)} bytes and status {native.returncode}, the same as on Linux")
                else:
                    failed += 1
                    print(f"{line}: differs\n--- Linux\n{expected.decode(errors='replace')}\n--- Toren\n{output.decode(errors='replace')}")
        finally:
            send("quit")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
