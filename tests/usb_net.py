#!/usr/bin/env python3
"""A USB network adapter brings Toren online, also after it was unplugged and plugged in again.

    usb_net.py <QEMU monitor socket> <serial log> [driver-vm-usb]

With the last argument the adapter must reach Toren through Linux in the driver VM (docs/DRIVER_VM.md), and not through
Toren's own driver.

QEMU's `usb-net` (CDC-ECM), id `adapter` on network `net0`, leads to a small network inside QEMU, which nothing
outside sees. The monitor gets the keys. Exit status 0 if all is well; QEMU is stopped at the end in either case.
"""
import re
import socket
import sys
import time
from pathlib import Path

PROMPT = b"toren:/>"
ONLINE = b"net-service: online as 10.0.2.15/24"
ROUTER = "10.0.2.2"
KEYS = {" ": "spc", ".": "dot"}


def main():
    monitor, log = sys.argv[1], Path(sys.argv[2])
    guest = sys.argv[3:] == ["driver-vm-usb"]

    def text():
        data = log.read_bytes() if log.exists() else b""
        return re.sub(rb"\x1b\[[0-9;]*m", b"", data).replace(b"\r", b"")

    def wait_for(what, start, seconds):
        """Waits for `what` after `start`. Answers where the output ends."""
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            new = text()
            if re.search(what, new[start:]):
                return len(new)
            time.sleep(0.05)
        raise TimeoutError(f"no {what} after {seconds} s; the output so far:\n{text()[start:].decode(errors='replace')}")

    wait_for(PROMPT, 0, 120)
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(3)
        connection.connect(monitor)

        def send(command):
            connection.sendall(command.encode() + b"\n")
            time.sleep(0.12)

        def ping():
            start = len(text())
            for key in f"ping {ROUTER}":
                send(f"sendkey {KEYS.get(key, key)} 40")
            send("sendkey ret 40")
            # Four answers, each with its time.
            for number in range(1, 5):
                wait_for(rf"\n{re.escape(ROUTER)} +{number} +[0-9.]+ ms".encode(), start, 30)

        def online(start):
            if guest:
                wait_for(rb"\nlinux: driver-vm: carrier 1", start, 180)
            wait_for(re.escape(ONLINE), start, 60)

        try:
            online(0)
            ping()
            print("online, four answers")
            start = len(text())
            send("device_del adapter")
            start = wait_for(b"net-service: no network device", start, 30)
            send("device_add usb-net,id=adapter,netdev=net0,bus=xhci.0")
            online(start)
            ping()
            print("online again after unplugging, four answers")
            if not guest:
                # `log save` ends the USB driver and starts it again (tests/log_save.py).
                start = len(text())
                for key in "log save":
                    send(f"sendkey {KEYS.get(key, key)} 40")
                send("sendkey ret 40")
                wait_for(rb"\nNot saved: no USB stick has a partition named TOREN-LOGS\n", start, 60)
                online(start)
                ping()
                print("online again after `log save`")
        finally:
            send("quit")
    return 0


if __name__ == "__main__":
    sys.exit(main())
