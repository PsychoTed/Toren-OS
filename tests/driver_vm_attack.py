#!/usr/bin/env python3
"""Linux in the driver VM does its worst with a network card (ADR-0067) or a sound controller (ADR-0071) that it was lent
(tools/driver-vm/try-lend).

    driver_vm_attack.py <QEMU monitor socket> <serial log> intel|amd|amd-silent|none [sound]

The same orders to the card must work inside the guest's memory and be stopped outside it. QEMU's monitor shows what is
in Toren's memory where the card was told to write. Exit status 0 if all is well; QEMU is stopped at the end in either
case.

QEMU 10.2 leaves the bus and the address out of what AMD's IOMMU reports, and calls every stop an interrupt
(amdvi_encode_event), so there only the number of stops can be checked. 8.2 reports nothing (`amd-silent`).

`none`: there is no IOMMU, and the attack has to succeed. The user is told that it would, and the other cases would not notice
an order that does nothing.
"""
import re
import socket
import sys
import time
from pathlib import Path

CARD = r"0000:00:1f\.6" if sys.argv[4:] == ["sound"] else r"0000:01:00\.0"
OUTSIDE = 0x8000000
STOPS = {
    "intel": {
        "a write outside is stopped": rf"IOMMU: stopped {CARD} from writing to {OUTSIDE:#x} ",
        "a read outside is stopped": rf"IOMMU: stopped {CARD} from reading 0x9000000 ",
    },
    "amd": {"two accesses outside are stopped": r"(?s)IOMMU: stopped 0000:.*IOMMU: stopped 0000:"},
    "amd-silent": {},
    "none": {},
}
WANTED = {
    "the card writes in the guest's own memory": r"attack: inside done=true written=true",
    "the orders outside were given": r"attack: read outside done=true",
    "Linux cannot change the card's configuration": r"attack: configuration same=true",
    "Toren goes on": r"toren:/>",
}


def ask(monitor, command):
    """The values that QEMU's monitor answers with."""
    answer = b""
    with socket.socket(socket.AF_UNIX) as connection:
        connection.connect(monitor)
        connection.settimeout(1)
        connection.sendall(command.encode() + b"\n")
        try:
            while part := connection.recv(4096):
                answer += part
        except OSError:
            pass
    return re.findall(rb": (0x[0-9a-f]{8}.*?)\r?\n", answer)


def main():
    monitor, log = sys.argv[1], Path(sys.argv[2])
    wanted = WANTED | STOPS[sys.argv[3]]
    missing = wanted
    before = None
    deadline = time.monotonic() + 90
    while missing and time.monotonic() < deadline:
        time.sleep(0.2)
        text = re.sub(rb"\x1b\[[0-9;]*m|\r", b"", log.read_bytes() if log.exists() else b"").decode(errors="replace")
        missing = {what: line for what, line in wanted.items() if not re.search(line, text)}
        if before is None and "vm-host: linux: Linux version" in text:
            before = ask(monitor, f"xp /4xw {OUTSIDE:#x}")
    after = ask(monitor, f"xp /4xw {OUTSIDE:#x}")
    ask(monitor, "quit")
    print(f"Toren's memory before {before} and after {after}")
    if not before or (before == after) == (sys.argv[3] == "none"):
        missing["Toren's memory is " + ("changed" if sys.argv[3] == "none" else "unchanged")] = ""
    for what in missing:
        print(f"not seen: {what}")
    return 1 if missing else 0


if __name__ == "__main__":
    sys.exit(main())
