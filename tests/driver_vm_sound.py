#!/usr/bin/env python3
"""The sound guest plays on a sound controller that Toren lent it (ADR-0071), and Toren takes the controller back.

    driver_vm_sound.py <QEMU monitor socket> <serial log> [play|linux]

With `play` the shell plays through the sound service instead (docs/SOUND.md), and sets the volume. With `linux` it is
the Linux program `paplay`, which uses PulseAudio: as an app that asks for sound, as one that does not, and as one that
the user has refused it.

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
PLAYED = {
    "the controller is lent": WANTED["the controller is lent"],
    "the service has the controller": r"sound-service: there is a controller, 480 frames at a time",
    "the first volume": r"Volume 60 %\n",
    "the volume is set": r"Volume 100 %\n",
    "a wrong volume is refused": r"Say how loud from 0 to 100",
    "sound is turned off": r"Volume 100 %, off\n",
    "the guest rests after the tone": r"vm-host: sound rests: \d+ played, .*",
}
LINUX = {what: PLAYED[what] for what in [
    "the controller is lent", "the service has the controller", "the volume is set", "the guest rests after the tone"]} | {
    "an app that does not ask for sound has none": r"Connection failure: Connection refused"}
TYPED = {
    "play": ["sound", "sound 100", "sound 101", "sound test", "sound off"],
    # The user has refused the third one its sound (ADR-0065, "What an app may do"). Its tone is short: if it is heard, the recording
    # begins with it and has a gap after it.
    "linux": ["sound 100", "apps run org.example.silent /app/tone.wav", "mkdir /user/apps/linux/org.example.refused",
              "write /user/apps/linux/org.example.refused/rights 4", "apps run org.example.refused /app/tone.wav",
              "apps run org.example.loud /app/tone.wav"],
}
KEYS = {" ": "spc", "\n": "ret", ".": "dot", "/": "slash"}


def type_all(monitor, lines):
    """The service keeps what is played before Linux is ready."""
    with socket.socket(socket.AF_UNIX) as connection:
        connection.connect(monitor)
        for line in lines:
            for key in line + "\n":
                connection.sendall(f"sendkey {KEYS.get(key, key)} 40\n".encode())
                time.sleep(0.12)
            time.sleep(1)


def main():
    monitor, log = sys.argv[1], Path(sys.argv[2])
    lines = TYPED.get(*sys.argv[3:]) if sys.argv[3:] else None
    wanted = WANTED if lines is None else LINUX if sys.argv[3] == "linux" else PLAYED
    typed = lines is None
    missing = wanted
    text = ""
    deadline = time.monotonic() + 100
    while missing and time.monotonic() < deadline and "vm-host: FAIL" not in text:
        time.sleep(0.2)
        text = re.sub(rb"\x1b\[[0-9;]*m|\r", b"", log.read_bytes() if log.exists() else b"").decode(errors="replace")
        if not typed and re.search(PLAYED["the service has the controller"], text) and "toren:/>" in text:
            typed = True
            type_all(monitor, lines)
        missing = {what: line for what, line in wanted.items() if not re.search(line, text)}
    with socket.socket(socket.AF_UNIX) as connection:
        connection.connect(monitor)
        connection.sendall(b"quit\n")
        time.sleep(1)
    for line in re.findall(r"vm-host: (?:FAIL|sound in|sound rests).*", text):
        print(line)
    for what in missing:
        print(f"not seen: {what}")
    strays = re.findall(r"IOMMU: (?:stopped|0000).*", text)
    for line in strays:
        print(line)
    return 1 if missing or strays else 0


if __name__ == "__main__":
    sys.exit(main())
