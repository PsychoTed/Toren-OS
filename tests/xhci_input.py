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
    monitor, log = sys.argv[1:]
    log = Path(log)
    # Require both live slots before sending any input. A driver that
    # listens on one device at a time misses the keyboard input.
    wait_for_marker(log, b"root port 3 report ring armed")
    wait_for_marker(log, b"root port 5 report ring armed")
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(3)
        connection.connect(monitor)
        connection.sendall(b"mouse_move 5 -3\n")
        wait_for_marker(log, b"mouse recovery wait injected")
        for _ in range(10):
            connection.sendall(b"sendkey a 20\n")
            time.sleep(0.06)


if __name__ == "__main__":
    main()
