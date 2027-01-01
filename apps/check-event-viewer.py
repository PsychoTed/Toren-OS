#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Open the Event Viewer as a user does, on the real kernel's logs.

Needs an ISO built with `make iso TEXT_FIRST=1 APP_FEATURES=calculator/test-trace,event-viewer/test-trace
USER_FEATURES=gui-control-server/test-menu-trace` (tools/app-ci.py runs it).

1. A calculator that crashes is a crash among the programs, with the file and the line, and not one among the
   system services.
2. The lines of the kernel, the services and the hardware are there, each under its own choice, newest first or last.
3. What happens meanwhile is shown when the user asks for it.
4. Started from the shell it has no right to read anything, and says so.

Usage: check-event-viewer.py ISO [--screenshot PNG]
"""
import argparse
import re
import subprocess
import tempfile
import time
from pathlib import Path

from toren_qemu import Toren

APP = "event-viewer"


def rows(nodes):
    return [n.name for n in nodes if n.role == "ListItem"]


def tab(nodes, name):
    """The button of a source, whose name ends in how many entries it has, and that number."""
    for node in nodes:
        found = re.fullmatch(re.escape(name) + r" \((\d+)\)", node.name)
        if node.role == "Button" and found:
            return node, int(found.group(1))
    raise LookupError(name)


def choose(toren, name):
    toren.click(tab(toren.tree(), name)[0])
    return toren.wait(lambda nodes: "selected" in tab(nodes, name)[0].flags)


def screenshot(toren, path):
    with tempfile.TemporaryDirectory() as folder:
        dump = Path(folder) / "screen.png"
        toren.qmp("screendump", {"filename": str(dump), "format": "png"})
        subprocess.run(["cp", str(dump), path], check=True)


def crash(toren, times):
    """Let the calculator crash for the `times`th time. Its window has to be there: an earlier one's tree does not count."""
    ready, stopped = b"calculator: ready", b"gui-desktop: app stopped unexpectedly: calculator"
    wait_times(toren, ready, times)
    toren.wait(lambda nodes: toren.transcript.rfind(b"calculator: semantics") > toren.transcript.rfind(ready))
    toren.key("f12")
    wait_times(toren, stopped, times)


def wait_times(toren, text, times, timeout=60):
    until = time.monotonic() + timeout
    while toren.transcript.count(text) < times:
        assert time.monotonic() < until, f"{text!r} not {times} times on the serial port"
        toren.pump()


def check(iso, picture):
    with Toren(iso) as toren:
        toren.launch("calculator", timeout=120)
        crash(toren, 1)
        nodes = toren.open(APP, timeout=120)
        toren.home()
        for name in ("System services", "Kernel", "Hardware"):
            assert tab(nodes, name)[1] > 0, nodes
        assert tab(nodes, "Programs")[1] == 1, nodes
        if picture:
            screenshot(toren, picture)
        print(f"event-viewer: {tab(nodes, 'All')[1]} entries from the kernel, services, hardware and programs")

        nodes = choose(toren, "Kernel")
        newest = rows(nodes)[0]
        toren.click(toren.find("CheckBox", "Newest first"))
        nodes = toren.wait(lambda nodes: rows(nodes)[0] != newest)
        assert all(", Kernel, " in row for row in rows(nodes)), rows(nodes)
        toren.click(toren.find("CheckBox", "Newest first"))
        toren.wait(lambda nodes: rows(nodes)[0] == newest)
        print("event-viewer: the order can be turned")

        toren.click(toren.find("Button", "Crashes and errors"))
        toren.wait(lambda nodes: "selected" in next(n for n in nodes if n.name == "Crashes and errors").flags)
        assert not rows(choose(toren, "System services")), toren.tree()
        nodes = choose(toren, "Programs")
        assert len(rows(nodes)) == 1 and re.search(r", calculator, Crashed: .*\.rs line \d+\.$", rows(nodes)[0]), nodes
        toren.click(next(n for n in nodes if n.role == "ListItem"))
        toren.wait(lambda nodes: any(n.name.startswith("PROGRAM_PANICKED pid=") for n in nodes))
        print(f"event-viewer: {rows(nodes)[0]}")
        if picture:
            screenshot(toren, picture.replace(".png", "-crash.png"))

        content = toren.content
        toren.open("calculator", timeout=120)
        crash(toren, 2)
        # Back to this window, which draws its title bar itself.
        toren.app, toren.content = APP, content
        new = lambda nodes: next((n for n in nodes if n.role == "Button" and n.name.startswith("Show ")), None)
        nodes = toren.wait(new, timeout=60)
        assert len(rows(nodes)) == 1, rows(nodes)
        toren.home()
        toren.click(new(nodes))
        toren.wait(lambda nodes: len(rows(nodes)) == 2, timeout=30)
        print("event-viewer: a new crash is shown when it is asked for")

    with Toren(iso) as toren:
        nodes = toren.start(APP)
        assert any(n.name == "The logs cannot be read" for n in nodes) and not rows(nodes), nodes
        print("event-viewer: without the grant there is nothing to see")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("iso")
    parser.add_argument("--screenshot")
    args = parser.parse_args()
    check(args.iso, args.screenshot)


if __name__ == "__main__":
    main()
