#!/usr/bin/env python3
"""The sound guest plays on a sound controller that Toren lent it (ADR-0071), and Toren takes the controller back.

    driver_vm_sound.py <QEMU monitor socket> <serial log>

Exit status 0 if all is well; QEMU is stopped at the end in either case, in the orderly way that ends its recording. How late
the guest was says nothing here: no hardware virtualization, and other tests beside it.
"""
import re
import socket
import sys
import time
from pathlib import Path

STREAM = r"vm-host: sound in periods of {} frames: \d+ played, .*"
WANTED = {
    "the controller is lent": r"Driver VM: gets the sound controller 0000:00:1f\.6\n",
    "sound in periods of 21 ms": STREAM.format(1024),
    "sound in periods of 11 ms": STREAM.format(512),
    "the guest ends": r"vm-host: the sound test has ended",
    "the controller is taken back": r"PCI 0000:00:1f\.6: Sound taken back: halted=true bus_master_off=true irq_off=true",
    "the controller is reset": r"PCI 0000:00:1f\.6: reset ok",
    "Toren goes on": r"toren:/>",
}


def main():
    monitor, log = sys.argv[1], Path(sys.argv[2])
    missing = WANTED
    text = ""
    deadline = time.monotonic() + 100
    while missing and time.monotonic() < deadline and "vm-host: FAIL" not in text:
        time.sleep(0.2)
        text = re.sub(rb"\x1b\[[0-9;]*m|\r", b"", log.read_bytes() if log.exists() else b"").decode(errors="replace")
        missing = {what: line for what, line in WANTED.items() if not re.search(line, text)}
    with socket.socket(socket.AF_UNIX) as connection:
        connection.connect(monitor)
        connection.sendall(b"quit\n")
        time.sleep(1)
    for line in re.findall(r"vm-host: (?:FAIL|sound in).*", text):
        print(line)
    for what in missing:
        print(f"not seen: {what}")
    strays = re.findall(r"IOMMU: (?:stopped|0000).*", text)
    for line in strays:
        print(line)
    return 1 if missing or strays else 0


if __name__ == "__main__":
    sys.exit(main())
