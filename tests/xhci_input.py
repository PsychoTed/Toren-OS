#!/usr/bin/env python3
"""Send input to the xHCI fixture after each interrupt ring is armed."""
import socket
import sys
import time
from pathlib import Path

# How long to wait for the guest, in seconds. The fixture starts together with QEMU, so the first
# wait covers the whole boot: up to 19 s in passing CI runs, and more on a slow runner (DOS-227).
# tests/run.sh stops the whole case after TEST_TIMEOUT.
LIMIT = 90


def wait_for_marker(log, marker):
    deadline = time.monotonic() + LIMIT
    while time.monotonic() < deadline:
        if log.exists() and marker in log.read_bytes():
            return
        time.sleep(0.01)
    raise TimeoutError(f"missing xHCI marker {marker!r}")


def count(log, marker):
    return log.read_bytes().count(marker) if log.exists() else 0


def wait_for_count(log, marker, n):
    deadline = time.monotonic() + LIMIT
    while time.monotonic() < deadline:
        if count(log, marker) >= n:
            return
        time.sleep(0.01)
    raise TimeoutError(f"missing xHCI marker {marker!r} x{n}")


def point(send, log):
    """Moves the mouse and clicks, for the second half of `usb_keyboard_shell`."""
    # The test now owns the screen. QEMU switches its pointer input
    # to the USB mouse on first use: move until the guest sees it.
    wait_for_marker(log, b"TEST: usb_pointer ready")
    deadline = time.monotonic() + 10
    while b"TEST: usb_pointer moved" not in log.read_bytes():
        if time.monotonic() >= deadline:
            raise TimeoutError("USB mouse motion did not arrive")
        send(b"mouse_move 7 5", 0.05)
    send(b"mouse_button 1", 0.2)
    send(b"mouse_button 0", 0.2)


def type_into_shell(monitor, log, hubs=False):
    """Default-boot keyboard: type, hold a key, replug, type again.

    With `hubs`, the keyboard sits on port 1 of a hub on QEMU's first USB 2
    port (xHCI root port 5) and the mouse behind a second hub
    (usb-hub-shell): the replug goes through the hub's status change
    endpoint.
    """
    armed = b"report ring armed"
    wait_for_marker(log, b"xhci-driver: keyboard input active")
    # Keyboard and mouse rings, and each hub's status change ring. Behind the hubs there are six mice.
    rings = 9 if hubs else 2
    wait_for_count(log, armed, rings)
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(3)
        connection.connect(monitor)

        def send(command, pause=0.15):
            connection.sendall(command + b"\n")
            time.sleep(pause)

        for key in b"toren":
            send(b"sendkey " + bytes([key]) + b" 40")
        send(b"sendkey shift-a 40")
        # Held 1.5 s: the driver repeats k like PS/2 typematic.
        send(b"sendkey k 1500", 2.0)
        # Unplug, then plug a keyboard back in; the driver must find it.
        send(b"device_del usbkbd", 1.0)
        if hubs:
            wait_for_marker(log, b"hub port 5.1 device detached")
            send(b"device_add usb-kbd,bus=xhci.0,port=1.1,id=usbkbd2")
            wait_for_count(log, b"xhci-driver: hub port 5.1 connected", 2)
        else:
            send(b"device_add usb-kbd,bus=xhci.0,port=1,id=usbkbd2")
            wait_for_marker(log, b"(hotplug)")
        wait_for_count(log, armed, rings + 1)
        for key in b"ok":
            send(b"sendkey " + bytes([key]) + b" 40")
        send(b"sendkey ret 40")

        point(send, log)


def main():
    monitor, log, mode = sys.argv[1:]
    log = Path(log)
    if mode in ("usb-keyboard-shell", "usb-hub-shell", "usb-hardware-log"):
        type_into_shell(monitor, log, hubs=mode == "usb-hub-shell")
        return
    if mode == "usb-keyboard-boot":
        wait_for_marker(log, b"USB probe: press and release a key now")
        with socket.socket(socket.AF_UNIX) as connection:
            connection.settimeout(3)
            connection.connect(monitor)
            for _ in range(3):
                connection.sendall(b"sendkey a 20\n")
                time.sleep(0.06)
        return
    # Require both live slots before sending any input. A driver that
    # listens on one device at a time misses the keyboard input.
    wait_for_marker(log, b"root port 3 report ring armed")
    wait_for_marker(log, b"root port 5 report ring armed")
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(3)
        connection.connect(monitor)
        # Wait for the guest acknowledgement. The first move can be lost
        # while QEMU is switching to the USB mouse as its input handler.
        deadline = time.monotonic() + 3
        while b"mouse recovery wait injected" not in log.read_bytes():
            if time.monotonic() >= deadline:
                raise TimeoutError("USB mouse input did not start the recovery probe")
            connection.sendall(b"mouse_move 5 -3\n")
            time.sleep(0.02)
        for _ in range(10):
            connection.sendall(b"sendkey a 20\n")
            time.sleep(0.06)


if __name__ == "__main__":
    main()
