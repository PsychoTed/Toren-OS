#!/usr/bin/env python3
"""End QEMU's log of every interrupt when the self-tests begin.

It is there for a fault before the kernel has printed anything (DOS-035). In
the self-tests it grew to 200 MB and made them run out of time (DOS-312).

Usage: qemu_log_start.py <monitor-socket> <serial-log>
"""
import pathlib
import socket
import sys
import time

path, log = sys.argv[1], pathlib.Path(sys.argv[2])
while not log.exists() or b"TEST: selftest " not in log.read_bytes():
    time.sleep(0.1)
with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
    s.settimeout(60)
    s.connect(path)
    # The second prompt comes when the command is done.
    s.sendall(b"log cpu_reset,guest_errors\n")
    answer = b""
    while answer.count(b"(qemu)") < 2:
        part = s.recv(4096)
        if not part:
            break
        answer += part
