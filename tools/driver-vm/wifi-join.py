#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Asks the driver VM's guest to join a Wi-Fi network or what networks there are, as Toren will.

wifi-join.py PORT-SOCKET [--hidden] NAME PASSWORD EXPECTED
wifi-join.py PORT-SOCKET --look NAME

The first sends the network to the virtio port at the UNIX socket PORT-SOCKET (see init/src/wifi.rs)
and waits for the answer EXPECTED: joined, wrong-password, not-found or bad-request. The second
wants NAME to be the only network that shows its name, with a password.
"""

import socket
import sys

STATUS = ["idle", "joining", "joined", "wrong-password", "not-found", "bad-request", "no-card"]
HIDDEN = 0x80
LOOK = 0xFF
NETWORKS = 0x80
WITH_PASSWORD = 1


def join(port, hidden, name, password, expected):
    first, second = name.encode(), password.encode()
    port.sendall(bytes([len(first) | (HIDDEN if hidden else 0)]) + first + bytes([len(second)]) + second)
    heard = []
    try:
        while expected not in heard:
            status = port.recv(1)
            if not status:
                break
            heard.append(STATUS[status[0]])
    except TimeoutError:
        pass
    good = expected in heard
    print("OK" if good else "FAIL", f"wifi {name}{' (hidden)' if hidden else ''}: {', '.join(heard)}")
    return good


def look(port, name):
    port.sendall(bytes([LOOK]))
    answer = port.makefile("rb")
    # A status may come first.
    while (kind := answer.read(1)) and kind[0] != NETWORKS:
        pass
    networks = []
    for _ in range(answer.read(1)[0]):
        found = answer.read(answer.read(1)[0]).decode(errors="replace")
        networks.append((found, *answer.read(2)))
    good = [network[:2] for network in networks] == [(name, WITH_PASSWORD)] and 0 < networks[0][2] <= 100
    print("OK" if good else "FAIL", f"wifi networks: {networks}")
    return good


def main():
    path, *what = sys.argv[1:]
    port = socket.socket(socket.AF_UNIX)
    port.settimeout(30)
    port.connect(path)
    if what[0] == "--look":
        return not look(port, *what[1:])
    hidden = what[0] == "--hidden"
    return not join(port, hidden, *what[hidden:])


if __name__ == "__main__":
    sys.exit(main())
