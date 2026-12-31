#!/usr/bin/env python3
"""`log save` writes to the USB stick with a partition named TOREN-LOGS, and to nothing else (ADR-0046).

    log_save.py <QEMU monitor socket> <serial log>

Every key goes through a USB keyboard, the only one there is: that the shell answers after each try shows that the
keyboard came back. tests/run.sh gives QEMU the drives `other` (no such partition), `logs` and `logs2` (one each),
`twice` (two on one stick) and `slow` (one, on a stick that writes slowly), and checks them afterwards. Exit status 0 if
all is well; QEMU is stopped at the end in either case.
"""
import re
import socket
import sys
import time
from pathlib import Path

PROMPT = rb"\ntoren:/> $"
KEYS = {" ": "spc"}


def main():
    monitor, log = sys.argv[1], Path(sys.argv[2])

    def text():
        data = log.read_bytes() if log.exists() else b""
        # A colour of which only a part is written yet does not count (DOS-337): it would move the places of what comes after it.
        return re.sub(rb"\x1b(\[[0-9;]*[A-Za-z]|(\[[0-9;]*)?\Z)", b"", data).replace(b"\r", b"")

    def wait_for(what, start, seconds):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if re.search(what, text()[start:]):
                return
            time.sleep(0.05)
        raise TimeoutError(f"no {what} after {seconds} s; the output so far:\n{text()[start:].decode(errors='replace')}")

    wait_for(rb"toren:/>", 0, 120)
    wait_for(rb"xhci-driver: keyboard input active", 0, 60)
    wait_for(rb"report ring armed", 0, 60)
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(3)
        connection.connect(monitor)

        def monitor_command(command, pause=0.12):
            connection.sendall(command.encode() + b"\n")
            time.sleep(pause)

        def type_line(line):
            for key in [KEYS.get(key, key) for key in line] + ["ret"]:
                monitor_command(f"sendkey {key} 40")

        def plug(*names):
            for name in names:
                monitor_command(f"device_add usb-storage,bus=xhci.0,id={name}-stick,drive={name}", 0.5)

        def unplug(*names):
            for name in names:
                monitor_command(f"device_del {name}-stick", 0.5)

        def save(answer, during=None):
            start = len(text())
            type_line("log save")
            wait_for(rb"\nThe file is not encrypted: ", start, 20)
            if during:
                during(start)
            wait_for(rb"\n" + answer + rb"\n", start, 120)
            # The keyboard is back.
            wait_for(rb"report ring armed", text().rfind(b"USB: keyboard driver"), 60)
            start = len(text())
            type_line("ver")
            wait_for(rb"ver\n(.*\n)*.*Toren OS", start, 30)
            print(f"the answer matched {answer!r}, and the keyboard works")

        def pull_out(start):
            # The first time the driver has the stick it is only looked at, the second time written to.
            wait_for(rb"(?s)USB storage \".*USB storage \"", start, 60)
            time.sleep(1.0)
            unplug("slow")

        try:
            # An ordinary boot has no installer, and says where to find it (DOS-231).
            start = len(text())
            type_line("install")
            wait_for(rb'choose "Install Toren OS" in the boot menu', start, 30)
            save(rb"Not saved: no USB stick has a partition named TOREN-LOGS")
            plug("other", "logs")
            save(rb"Saved: TOREN-LOGS\\[A-Za-z0-9.-]+-[0-9]{8}-[0-9]{6}\.txt")
            plug("logs2")
            save(rb"Not saved: two partitions are named TOREN-LOGS")
            unplug("logs", "logs2")
            plug("twice")
            save(rb"Not saved: two partitions are named TOREN-LOGS")
            unplug("twice", "other")
            plug("slow")
            save(rb"Not saved: the USB stick could not be used[^\n]*", during=pull_out)
        finally:
            connection.sendall(b"quit\n")
            # QEMU drops what it has not read when the connection closes.
            time.sleep(0.5)
    return 0


if __name__ == "__main__":
    sys.exit(main())
