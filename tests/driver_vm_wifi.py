#!/usr/bin/env python3
"""The shell's `wifi` joins an imitated Wi-Fi network through Linux in the driver VM (docs/DRIVER_VM.md).

    driver_vm_wifi.py <QEMU monitor socket> <serial log> [disk image [plain] | lent]

With the disk (encrypted, password `test`) Toren must remember the network across a restart, and tell nobody the
password (ADR-0048). With `plain` the disk is not encrypted: Toren must say so before it asks, and the password must still
not be on the disk as text.

With `lent` Linux has a network card of the machine from the start (ADR-0067), before anybody asks for Wi-Fi.

The guest has the access point `toren-test` itself (tools/driver-vm/try-ap), with nothing behind it. The monitor gets
the keys. Exit status 0 if all is well; QEMU is stopped at the end in either case.
"""
import re
import socket
import sys
import time
from pathlib import Path

# These programs print when they have something to say, also after the prompt and in the middle of what is typed. If
# the cursor was not at the start of a line, a line break of their own comes first.
NEWS = rb"(?:^(?:net-service|vm-host|acpi-server): [^\n]*\n)+"


def seen(what, screen):
    """Whether `what` is on the screen, as it is or without the news."""
    without = [re.sub(before + NEWS, b"", screen, flags=re.M) for before in (b"", rb"\n+")]
    return any(re.search(what, text) for text in [screen, *without])


KEYS = {" ": "spc", "-": "minus", "/": "slash"}


def main():
    monitor, log = sys.argv[1], Path(sys.argv[2])
    lent = sys.argv[3:] == ["lent"]
    plain = sys.argv[4:] == ["plain"]
    disk = Path(sys.argv[3]) if sys.argv[3:] and not lent else None

    def text():
        data = log.read_bytes() if log.exists() else b""
        # A colour of which only a part is written yet does not count (DOS-337): it would move the places of what comes after it.
        return re.sub(rb"\x1b(\[[0-9;]*m|(\[[0-9;]*)?\Z)", b"", data).replace(b"\r", b"")

    def wait_for(what, start, seconds):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if seen(what, text()[start:]):
                return
            time.sleep(0.05)
        raise TimeoutError(f"no {what} after {seconds} s; the output so far:\n{text()[start:].decode(errors='replace')}")

    wait_for(rb"\nPassword: $" if disk and not plain else rb"toren:/> ", 0, 120)
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(3)
        connection.connect(monitor)

        def send(line):
            for key in [KEYS.get(key, key) for key in line] + ["ret"]:
                connection.sendall(f"sendkey {key} 40\n".encode())
                time.sleep(0.12)

        def join(name, password, answer):
            start = len(text())
            send(f"wifi {name}")
            wait_for(rb"\nPassword[^\n]*: $", start, 10)
            send(password)
            wait_for(rb"\nPassword[^\n]*: " + rb"\*" * len(password) + rb"\n", start, 10)
            wait_for(rb"\n" + answer + rb"\n", start, 60)
            print(f"{name}: the answer matched {answer!r}")

        def in_log(what):
            for _ in range(20):
                start = len(text())
                send("log hw all")
                wait_for(rb"\ntoren:/> $", start, 30)
                if re.search(what, text()[start:]):
                    return
                time.sleep(2)
            raise TimeoutError(f"no {what} in the hardware log:\n{text()[start:].decode(errors='replace')}")

        def shell(line, answer, seconds=10):
            start = len(text())
            send(line)
            wait_for(rb"\n" + answer + rb"\n(?s:.*)toren:/> $", start, seconds)

        def unlock():
            if plain:
                return
            start = len(text())
            send("test")
            wait_for(rb"\nUnlocked\.\n(?s:.*)toren:/> $", start, 60)

        def remembers():
            unlock()
            shell("wifi --list", b"Toren remembers no networks")
            shell("wifi --forget toren-test", b"Toren does not remember a network of that name")
            join("toren-test", "wrong horse", b"Wrong password")
            for key, answer in (("n", rb"n\n"), ("y", rb"y\nRemembered[^\n]*\n")):
                start = len(text())
                join("toren-test", "correct horse", b"Connected")
                told = rb"This disk is not encrypted: [^\n]*\n"
                wait_for(rb"\n" + (told if plain else b"") + rb"Remember this network\? \[y/N\] $", start, 10)
                if not plain and seen(told, text()[start:]):
                    raise AssertionError("an encrypted disk is said not to be")
                start = len(text())
                connection.sendall(f"sendkey {key} 40\n".encode())
                wait_for(answer + rb"(?s:.*)toren:/> $", start, 10)
            shell("wifi --list", b"toren-test")
            for path in ("/system/secrets/wifi", "/config/keys/secrets"):
                shell(f"cat {path}", rb"[^\n]*permission denied[^\n]*")
            start = len(text())
            send("ls /system")
            wait_for(rb"\ntoren:/> $", start, 10)
            if b"secrets" in text()[start:]:
                raise AssertionError("the directory for secrets is listed")

            start = len(text())
            connection.sendall(b"system_reset\n")
            wait_for(rb"\ntoren:/> $" if plain else rb"\nPassword: $", start, 120)
            start = len(text())
            unlock()
            # Nobody asks for it.
            wait_for(rb"net-service: asking for an address", start, 90)
            shell("wifi", b"Connected")
            shell("wifi toren-test", b"Connected", 60)
            if b"Password (" in text()[start:]:
                raise AssertionError("asked for the password of a remembered network")
            shell("wifi --forget toren-test", b"Forgotten")
            shell("wifi --list", b"Toren remembers no networks")
            if b"horse" in log.read_bytes() or b"horse" in disk.read_bytes():
                raise AssertionError("a password is in the log or can be read on the disk")
            print("remembered across a restart, and forgotten; no password in the log or in the clear on the disk")

        def has_a_guest_already():
            wait_for(rb"vm-host: Linux has started", 0, 60)
            deadline = time.monotonic() + 60
            start = 0
            while not seen(rb"\nThe Wi-Fi card is ready", text()[start:]):
                if time.monotonic() > deadline:
                    raise TimeoutError("Linux says nothing of its Wi-Fi card")
                start = len(text())
                send("wifi")
                wait_for(rb"\ntoren:/> $", start, 10)
            start = len(text())
            send("wifi --scan")
            wait_for(rb"\nLooking for networks[^\n]*\n +\d+ %  toren-test\ntoren:/> $", start, 40)
            join("toren-test", "correct horse", b"Connected")
            # The wired card has a cable, and goes before the joined network.
            start = len(text())
            send("wifi")
            wait_for(rb"\nConnected\nThe traffic takes the network cable\n", start, 10)
            print("searched and joined with the guest that was there from the start; the cable is used")

        try:
            if lent:
                has_a_guest_already()
                return 0
            if disk:
                remembers()
                return 0
            # Nothing for the guest to do yet, so it does not run.
            start = len(text())
            send("wifi")
            wait_for(rb"\nThe driver VM finds no Wi-Fi card", start, 10)
            join("toren-test", "short", b"A name has at most [^\n]*")
            if b"Linux has started" in text():
                raise AssertionError("the guest started without a reason")
            join("no-such-network", "correct horse", b"No such network in reach")
            wait_for(rb"\nIf it hides its name: ", 0, 10)
            start = len(text())
            send("wifi --scan")
            # The other network in the guest hides its name.
            wait_for(rb"\nLooking for networks[^\n]*\n +\d+ %  toren-test\ntoren:/> $", start, 40)
            join("toren-hidden", "correct horse", b"No such network in reach")
            join("--hidden toren-hidden", "correct horse", b"Connected")
            if b"linux: " in text():
                raise AssertionError("what Linux says is on the screen")
            # The log has what Linux said before it was turned on.
            send("log hw on")
            in_log(rb"linux: driver-vm: started")
            in_log(rb"linux: [^\n]*AP-ENABLED")
            # Linux asked Toren for a file, and got it whole.
            in_log(rb"linux: try-ap: the firmware is right")
            # The names of the networks around are not for the log, which can be saved and shown to others.
            start = len(text())
            send("log hw all")
            wait_for(rb"\ntoren:/> $", start, 30)
            for name in (b"toren-hidden", b"no-such-network", b"toren-test".hex().encode()):
                if name in text()[start:]:
                    raise AssertionError(f"{name} is in the hardware log")
            join("toren-test", "wrong horse", b"Wrong password")
            start = len(text())
            join("toren-test", "correct horse", b"Connected")
            wait_for(rb"\nNot remembered: Toren runs without a disk[^\n]*\n", start, 10)
            in_log(rb"linux: driver-vm: wifi power saving off")
            # The card is Toren's now. Nobody gives out addresses in that network.
            wait_for(rb"net-service: asking for an address", start, 30)
            start = len(text())
            send("net")
            wait_for(rb"\nConnected, waiting for an address\n", start, 10)
            start = len(text())
            send("wifi --leave")
            send("wifi")
            wait_for(rb"\nThe Wi-Fi card is ready", start, 10)
            if b"horse" in log.read_bytes():
                raise AssertionError("a password is in the log")
            print("left; no password in the log")
        finally:
            connection.sendall(b"quit\n")
            # QEMU drops what it has not read when the connection closes.
            time.sleep(0.5)
    return 0


if __name__ == "__main__":
    sys.exit(main())
