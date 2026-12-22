#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Asks the driver VM's guest to join a Wi-Fi network, as Toren will.

wifi-join.py PORT-SOCKET NAME PASSWORD EXPECTED

Sends the network to the virtio port at the UNIX socket PORT-SOCKET (see init/src/wifi.rs) and
waits for the answer EXPECTED: joined, wrong-password, not-found or bad-request.
"""

import socket
import sys

STATUS = ["idle", "joining", "joined", "wrong-password", "not-found", "bad-request"]


def main():
    path, name, password, expected = sys.argv[1:]
    port = socket.socket(socket.AF_UNIX)
    port.settimeout(30)
    port.connect(path)
    for text in (name.encode(), password.encode()):
        port.sendall(bytes([len(text)]) + text)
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
    print("OK" if good else "FAIL", f"wifi {name}: {', '.join(heard)}")
    return not good


if __name__ == "__main__":
    sys.exit(main())
