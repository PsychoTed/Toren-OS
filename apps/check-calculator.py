#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Boot the ISO and check the calculator in a Toren window.

Needs an ISO built with `make iso TEXT_FIRST=1 APP_FEATURES=calculator/test-trace`: the
app then prints its semantic tree (`calculator: semantics [Role "name"
x,y,width,height] ...`) after every frame that changed it.

1. `session --desktop gui-control-server calculator` opens it.
2. A click on its title bar focuses it; keypad 7 + 5 Enter must show 12.
3. `lang sv` in the shell switches `locale.language`: the open window must
   follow at once (title, decimal key `,`, the number `1,5`).
4. Window states (ADR-0033 section 8): F11 makes it full screen, Esc does
   not leave (the calculator uses Esc), F11 does; a double click on the
   title bar maximizes it to the work area and a second one restores it.

Without --scale it runs twice, at display.scale 100 and 125 (what CI runs
through tools/app-ci.py); --scale N checks one scale.

Usage: check-calculator.py ISO [--scale N] [--qemu qemu-system-x86_64] [--screenshot PNG]
"""

import argparse
import json
import os
import re
import selectors
import socket
import subprocess
import sys
import tempfile
import time

# The managed desktop opens the first window 16 px below the 40 px top row
# (user/check-gui-control.py), with the pointer at the top left corner.
WINDOW_TOP = 40 + 16
# Bounds may be followed by flags (` focused`, ` selected`, ` disabled`).
TRACE = re.compile(rb"calculator: semantics((?: \[[A-Za-z]+ \"[^\"]*\" [0-9,]+[a-z ]*\])+)\r?\n")
NODE = re.compile(r'\[([A-Za-z]+) "([^"]*)" ([0-9]+),([0-9]+),([0-9]+),([0-9]+)[a-z ]*\]')


def qmp(path, command, arguments=None):
    with socket.socket(socket.AF_UNIX) as monitor:
        monitor.settimeout(3)
        monitor.connect(path)
        with monitor.makefile("rwb") as stream:
            json.loads(stream.readline())

            def execute(command, arguments=None):
                request = {"execute": command}
                if arguments is not None:
                    request["arguments"] = arguments
                stream.write(json.dumps(request).encode() + b"\n")
                stream.flush()
                while True:
                    response = json.loads(stream.readline())
                    if "event" in response:
                        continue
                    if "return" not in response:
                        raise ValueError(f"QMP {command} failed: {response}")
                    return response["return"]

            execute("qmp_capabilities")
            return execute(command, arguments)


def key(monitor, name):
    qmp(monitor, "send-key", {"keys": [{"type": "qcode", "data": name}]})
    time.sleep(0.05)


def move(monitor, dx, dy):
    # PS/2 reports signed byte deltas: keep each step within that range.
    while dx or dy:
        sx, sy = max(-100, min(100, dx)), max(-100, min(100, dy))
        qmp(monitor, "input-send-event", {"events": [
            {"type": "rel", "data": {"axis": axis, "value": delta}}
            for axis, delta in (("x", sx), ("y", sy)) if delta
        ]})
        dx, dy = dx - sx, dy - sy
        time.sleep(0.04)


def screen(monitor):
    """The output's size, from a screen dump."""
    with tempfile.TemporaryDirectory() as directory:
        path = os.path.join(directory, "screen.ppm")
        qmp(monitor, "screendump", {"filename": path, "format": "ppm"})
        with open(path, "rb") as dump:
            dump.readline()
            width, height = map(int, dump.readline().split())
    return width, height


def click(monitor):
    for down in (True, False):
        qmp(monitor, "input-send-event", {"events": [
            {"type": "btn", "data": {"button": "left", "down": down}},
        ]})
        time.sleep(0.12)


class Guest:
    def __init__(self, qemu, transcript):
        self.qemu = qemu
        self.transcript = transcript
        self.selector = selectors.DefaultSelector()
        self.selector.register(qemu.stdout, selectors.EVENT_READ)

    def pump(self):
        if self.selector.select(timeout=0.1):
            chunk = os.read(self.qemu.stdout.fileno(), 4096)
            if not chunk:
                raise ValueError("QEMU exited")
            self.transcript.extend(chunk)
        if b"calculator: FAIL" in self.transcript:
            raise ValueError("the calculator failed")

    def wait(self, what, timeout=60):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.pump()
            found = what(self.transcript)
            if found:
                return found
        raise ValueError(f"timed out waiting for {what.__doc__ or what}")

    def send(self, line):
        self.qemu.stdin.write(line + b"\r")
        self.qemu.stdin.flush()


def tree(transcript):
    """the newest semantic tree"""
    found = TRACE.findall(transcript)
    if not found:
        return None
    return [(role, name, tuple(map(int, rest)))
            for role, name, *rest in NODE.findall(found[-1].decode())]


def status(nodes):
    return next(name for role, name, _ in nodes if role == "Status")


def check(args, monitor):
    with subprocess.Popen(
        [
            args.qemu, "-M", "q35", "-cpu", "max", "-m", "512M", "-smp", "2",
            "-nic", "none", "-cdrom", args.iso, "-display", "none",
            "-serial", "stdio", "-monitor", "none",
            "-qmp", f"unix:{monitor},server,nowait", "-no-reboot",
        ],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    ) as qemu:
        transcript = bytearray()
        guest = Guest(qemu, transcript)
        try:
            guest.wait(lambda t: b"toren:/>" in t)
            if args.scale != 100:
                # ADR-0033 section 8: the app lays out in logical pixels, so
                # every size below stays the same; only the buffer grows.
                guest.send(b"settings set display.scale %d" % args.scale)
                guest.wait(lambda t: b"display.scale = %d" % args.scale in t)
            guest.send(b"session --desktop gui-control-server calculator")
            nodes = guest.wait(tree, timeout=90)
            if nodes[0][:2] != ("Window", "Calculator") or status(nodes) != "0":
                raise ValueError(f"unexpected first frame: {nodes[:3]}")
            buttons = [name for role, name, _ in nodes if role == "Button"]
            if len(buttons) != 20 or "." not in buttons:
                raise ValueError(f"unexpected buttons: {buttons}")
            # The compositor honours the calculator's size wish (ADR-0033
            # section 8): 320 x 440 logical pixels at every scale.
            if nodes[0][2][2:] != (320, 440):
                raise ValueError(f"window not opened at 320x440: {nodes[0]}")
            print("Calculator: first frame at 320x440, 20 buttons, display 0")

            # Focus the window by its title bar, then type on the keypad.
            move(monitor, 24, WINDOW_TOP + 6)
            click(monitor)
            for name in ("kp_7", "kp_add", "kp_5", "kp_enter"):
                key(monitor, name)

            def twelve(t):
                """display 12 after keypad 7 + 5 Enter"""
                nodes = tree(t)
                return nodes and status(nodes) == "12"
            guest.wait(twelve, timeout=20)
            print("Calculator: keypad 7 + 5 Enter shows 12")

            for name in ("esc", "1", "dot", "5"):
                key(monitor, name)
            guest.wait(lambda t: (n := tree(t)) and status(n) == "1.5", timeout=20)

            guest.send(b"lang sv")

            def swedish(t):
                """the window in Swedish"""
                nodes = tree(t)
                names = {name for _, name, _ in nodes or []}
                return (nodes and nodes[0][1] == "Kalkylator" and "," in names
                        and "." not in names and status(nodes) == "1,5")
            guest.wait(swedish, timeout=20)
            print("Calculator: lang sv relabels the open window (Kalkylator, 1,5)")

            width, height = screen(monitor)
            if args.screenshot:
                qmp(monitor, "screendump", {"filename": os.path.abspath(args.screenshot),
                                            "format": "png"})
            width, height = width * 100 // args.scale, height * 100 // args.scale

            def size_is(size):
                def check(t):
                    nodes = tree(t)
                    return nodes and nodes[0][2][2:] == size
                check.__doc__ = f"the window at {size[0]}x{size[1]}"
                return check

            key(monitor, "f11")
            guest.wait(size_is((width, height)), timeout=20)
            key(monitor, "esc")
            guest.wait(lambda t: (n := tree(t)) and status(n) == "0", timeout=20)
            if tree(transcript)[0][2][2:] != (width, height):
                raise ValueError("Esc left full screen although the calculator uses it")
            key(monitor, "f11")
            guest.wait(size_is((320, 440)), timeout=20)
            print(f"Calculator: F11 full screen at {width}x{height}, Esc stays with the app, F11 leaves")

            # The pointer still rests on the title bar from the first click.
            click(monitor)
            click(monitor)
            guest.wait(size_is((width, height - 40 - 40 - 40)), timeout=20)
            click(monitor)
            click(monitor)
            guest.wait(size_is((320, 440)), timeout=20)
            print("Calculator: double click on the title maximizes and restores")
            return True
        except ValueError:
            sys.stderr.buffer.write(bytes(transcript[-4000:]))
            raise
        finally:
            qemu.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso")
    parser.add_argument("--qemu", default="qemu-system-x86_64")
    parser.add_argument("--scale", type=int, choices=(100, 125, 150, 175, 200),
                        help="check at this display.scale only (default: 100, then 125)")
    parser.add_argument("--screenshot", help="save a PNG of the Swedish window here")
    args = parser.parse_args()
    for scale in [args.scale] if args.scale else [100, 125]:
        args.scale = scale
        print(f"Calculator: display.scale {scale}", flush=True)
        with tempfile.TemporaryDirectory(prefix="toren-calc-") as directory:
            try:
                check(args, os.path.join(directory, "monitor"))
            except ValueError as error:
                print(f"FAIL: {error}")
                return 1
    print("Calculator: Apps menu, then F11", flush=True)
    try:
        menu_fullscreen(args)
    except (ValueError, TimeoutError, RuntimeError, LookupError) as error:
        print(f"FAIL: {error}")
        return 1
    print("OK")
    return 0


def menu_fullscreen(args):
    """Opened through the Apps menu, as a user does, F11 fills the output
    (ADR-0033 section 8). GUI-121: an ISO with the compositor's full
    `test-trace` turns F11 into an injected input fault; the CI ISO has only
    `test-menu-trace`, so this fails if the two get mixed up again."""
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from toren_qemu import Toren
    with Toren(args.iso, qemu=args.qemu) as toren:
        window = toren.launch("calculator")[0]
        toren.key("f11")
        full = toren.wait(lambda nodes: (nodes[0].width, nodes[0].height)
                          != (window.width, window.height), timeout=60)[0]
        if b"gui-control-server: input" in toren.transcript:
            raise ValueError("F11 reached the compositor as an input fault")
        print(f"Calculator: F11 after a menu launch: {window.width}x{window.height} -> "
              f"{full.width}x{full.height}", flush=True)


if __name__ == "__main__":
    sys.exit(main())
