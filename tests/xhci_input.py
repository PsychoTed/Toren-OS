#!/usr/bin/env python3
"""Send input to the xHCI fixture after each interrupt ring is armed."""
import socket
import sys
import time
from pathlib import Path


def wait_for_marker(log, marker):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        if log.exists() and marker in log.read_bytes():
            return
        time.sleep(0.01)
    raise TimeoutError(f"missing xHCI marker {marker!r}")


def main():
    monitor, log, mode = sys.argv[1:]
    log = Path(log)
    if mode == "usb-keyboard-boot":
        wait_for_marker(log, b"USB probe: press and release a key now")
        with socket.socket(socket.AF_UNIX) as connection:
            connection.settimeout(3)
            connection.connect(monitor)
            for _ in range(3):
                connection.sendall(b"sendkey a 20\n")
                time.sleep(0.06)
        return
    # Require both live slots before sending any input. A driver that
    # listens on one device at a time misses the keyboard input.
    wait_for_marker(log, b"root port 3 report ring armed")
    wait_for_marker(log, b"root port 5 report ring armed")
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(3)
        connection.connect(monitor)
        # Wait for the guest acknowledgement. The first move can be lost
        # while QEMU is switching to the USB mouse as its input handler.
        deadline = time.monotonic() + 3
        while b"mouse recovery wait injected" not in log.read_bytes():
            if time.monotonic() >= deadline:
                raise TimeoutError("USB mouse input did not start the recovery probe")
            connection.sendall(b"mouse_move 5 -3\n")
            time.sleep(0.02)
        for _ in range(10):
            connection.sendall(b"sendkey a 20\n")
            time.sleep(0.06)


if __name__ == "__main__":
    main()
