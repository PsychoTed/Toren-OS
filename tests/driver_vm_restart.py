#!/usr/bin/env python3
"""The driver VM is started again when it ends, and brings the network back (docs/DRIVER_VM.md).

    driver_vm_restart.py <QEMU monitor socket> <serial log> <case>

The kernel case `driver_vm_restart` kills `vm-host` for each Enter, which nothing in Toren expects. Every time Toren must say
that there is no network, and be online through the next Linux without help. The fourth time in a row it waits for ten
seconds first, and says so (DOS-344).
With `hub` in the name of the case the USB adapter is behind a hub, and with `pci` the network is a card on PCI, which Toren lends to each Linux in turn (ADR-0067). Exit status 0 if all is well; QEMU is stopped at the end in either case.
"""
import re
import socket
import sys
import time
from pathlib import Path

AT_ONCE = 3
PAUSE = 10


def main():
    monitor, log = sys.argv[1], Path(sys.argv[2])
    device = rb"Driver VM: gets the network card 0000:01:00\.0" if "pci" in sys.argv[3] else rb"handed to the driver VM"
    began = time.monotonic()

    def text():
        data = log.read_bytes() if log.exists() else b""
        # A colour of which only a part is written yet does not count (DOS-337): it would move the places of what comes after it.
        return re.sub(rb"\x1b(\[[0-9;]*m|(\[[0-9;]*)?\Z)", b"", data).replace(b"\r", b"")

    def wait_for(what, start, seconds):
        """Waits for `what` after `start`. Answers where the output ends."""
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            new = text()
            if re.search(what, new[start:]):
                return len(new)
            time.sleep(0.05)
        raise TimeoutError(f"no {what} after {seconds} s; the output so far:\n{text()[start:].decode(errors='replace')}")

    # A USB device still has in it what the last Linux told it (DOS-342): it is reset, and comes as if it had just been plugged in.
    location = rb"(hub port [\d.]+)" if "hub" in sys.argv[3] else rb"(root port \d+)"
    anew = location + rb" is reset for the next driver VM\n[\s\S]*\1 device descriptor [\s\S]*\1 handed to the driver VM"

    def online(start, again=False):
        wait_for(anew if again and "pci" not in sys.argv[3] else device, start, 60)
        wait_for(rb"net-service: online as 10\.0\.2\.15/24", start, 120)

    with_monitor = socket.socket(socket.AF_UNIX)
    while True:
        try:
            with_monitor.connect(monitor)
            break
        except OSError:
            if time.monotonic() - began > 30:
                raise
            time.sleep(0.1)
    with with_monitor as connection:
        try:
            wait_for(rb"driver_vm_restart ready", 0, 120)
            online(0)
            print(f"{time.monotonic() - began:5.1f} s  online", flush=True)
            for ended in range(AT_ONCE + 1):
                start = len(text())
                connection.sendall(b"sendkey ret 40\n")
                wait_for(rb"driver_vm_restart killed=true", start, 30)
                pause = PAUSE if ended == AT_ONCE else 0
                wait_for(rb"Driver VM: ended \(Killed\)" + (b" again; starting it again in %d s\n" % pause if pause else b"; starting it again\n"), start, 30)
                said = time.monotonic()
                wait_for(rb"net-service: no network device", start, 30)
                wait_for(rb"vm-host: started again", start, 60)
                # The guest's clock is not slower than ours, and it can be a little ahead when we see the line.
                if time.monotonic() - said < pause - 1:
                    raise ValueError(f"started again after {time.monotonic() - said:.1f} s, not {pause}")
                online(start, True)
                print(f"{time.monotonic() - began:5.1f} s  online again", flush=True)
        finally:
            connection.sendall(b"quit\n")
            time.sleep(0.5)
    return 0


if __name__ == "__main__":
    sys.exit(main())
