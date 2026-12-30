#!/usr/bin/env python3
"""Changes what a running QEMU logs (`-d`).

Usage: qemu_log.py <monitor-socket> <items>
"""
import socket
import sys

with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as monitor:
    monitor.settimeout(30)
    monitor.connect(sys.argv[1])
    monitor.sendall(f"log {sys.argv[2]}\n".encode())
    # The second prompt comes when it is done.
    text = b""
    while text.count(b"(qemu)") < 2:
        part = monitor.recv(4096)
        if not part:
            break
        text += part
