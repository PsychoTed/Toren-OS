#!/usr/bin/env python3
"""Record QEMU's QMP events until QEMU exits (tests/run.sh, power cases).

Usage: qmp_events.py SOCKET TIMEOUT

Connects to the QMP socket (waiting for QEMU to create it), enables the
protocol and prints every event as one JSON line. The power cases check the
SHUTDOWN event's reason: "guest-shutdown" for ACPI power-off, "guest-reset"
for a restart (QEMU runs with -no-reboot, so a reset ends it too).
"""
import json
import socket
import sys
import time


def main() -> int:
    path, timeout = sys.argv[1], float(sys.argv[2])
    deadline = time.monotonic() + timeout
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    while True:
        try:
            sock.connect(path)
            break
        except OSError:
            if time.monotonic() > deadline:
                print("qmp: no socket", file=sys.stderr)
                return 1
            time.sleep(0.05)
    sock.settimeout(max(1.0, deadline - time.monotonic()))
    reader = sock.makefile("r", encoding="utf-8", errors="replace")
    sock.sendall(b'{"execute": "qmp_capabilities"}\n')
    try:
        for raw in reader:
            try:
                message = json.loads(raw)
            except ValueError:
                continue
            if "event" in message:
                print(json.dumps(message), flush=True)
    except (OSError, socket.timeout):
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
