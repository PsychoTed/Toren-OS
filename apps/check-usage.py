#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Open Performance as a user does, on the real kernel's numbers.

Needs an ISO built with `make iso TEXT_FIRST=1 APP_FEATURES=usage/test-trace
USER_FEATURES=gui-control-server/test-menu-trace` (tools/app-ci.py runs it).

1. From the Apps menu it has the grant `usage`: both cores of the computer, its memory, and the programs that run,
   itself among them, using some of the processor.
2. A click selects a program, whose share is then under the graphs.
3. A program that the shell runs turns up with its name, but not as one of Toren's own, and is gone when it has
   ended, and a second shell is a second copy in the
   same row.
4. Started from the shell it has no such grant, and the window says so instead of showing anything.
5. The desktop's bar shows the same two numbers. A click on them opens the app with its grant, and a second click
   brings up the window that is there, also when it is minimized. Under a full-screen window they are not drawn.
6. Beside the start button is the name of the app that has the focus, with a padlock that opens its Permissions page:
   a system dialog, so the screen is dark behind it. The terminal is part of the system and has none (ADR-0070).

Usage: check-usage.py ISO [--screenshot PNG]
"""
import argparse
import re
import subprocess
import tempfile
import time
from pathlib import Path

from toren_qemu import LAUNCHED, Toren


def rows(nodes):
    """Program, type, processor, memory, threads and copies of every row in view."""
    return [n.name.split(", ") for n in nodes if n.role == "ListItem"]


def program(nodes, name):
    return next((row for row in rows(nodes) if row[0] == name), None)


def graph(nodes, starts):
    """The number that a graph's name ends in."""
    name = next(n.name for n in nodes if n.role == "Canvas" and n.name.startswith(starts))
    return int(re.search(r"(\d+)(?: %)?$", name).group(1))


class Bar:
    """The processor and memory numbers in the desktop's bar, from the compositor's trace."""

    LINE = re.compile(rb"gui-usage: (\d+) (\d+) CPU +(--|<1%|\d+%) RAM +(--|<1%|\d+%)\r?\n")

    def __init__(self, toren):
        self.toren = toren

    def drawn(self, after=0):
        return self.LINE.findall(bytes(self.toren.transcript), after)

    def wait(self, check, after=0, timeout=60):
        deadline = time.monotonic() + timeout
        while not (seen := self.drawn(after)) or not check(*(text.decode() for text in seen[-1][2:])):
            assert time.monotonic() < deadline, f"the bar: {seen[-5:]}"
            self.toren.pump()
        return seen[-1]

    def click(self):
        toren = self.toren
        x, y = (int(text) for text in self.drawn()[-1][:2])
        toren.home()
        toren.move(x, y)
        toren.button(True)
        toren.button(False)


def last_names_first(toren):
    """Sort by name, from the end: the list shows nine rows, and this app and the shell are among the last names."""
    toren.click(toren.find("Button", "Program"))
    toren.wait(lambda nodes: any(n.name == "Smallest first" for n in nodes))
    toren.click(toren.find("Button", "Program"))
    return toren.wait(lambda nodes: any(n.name == "Largest first" for n in nodes))


def check_bar(iso, picture):
    with Toren(iso) as toren:
        toren.app = "usage"
        toren.shell("session --desktop gui-control-server")
        toren.wait_serial(b"gui-launcher: ready", timeout=90)
        bar = Bar(toren)
        bar.wait(lambda cpu, ram: cpu.endswith("%") and ram.endswith("%"))
        assert toren.tree() is None
        bar.click()
        # With its grant, or there would be no graphs.
        nodes = toren.wait(lambda nodes: any(n.role == "Canvas" for n in nodes) and program(nodes, "usage"), timeout=120)
        memory = lambda ram: abs(int(ram.strip("%")) - graph(toren.tree(), "Memory use")) <= 1
        ram = bar.wait(lambda cpu, ram: memory(ram))[3].decode()
        print(f"usage: the bar and the app agree on the memory: {ram}")

        def pump_for(seconds):
            end = time.monotonic() + seconds
            while time.monotonic() < end:
                toren.pump()

        def alone_and_in_front(name):
            """The one window takes a click where a window that was opened from the menu has its content."""
            toren.content = LAUNCHED
            if name == "Program":
                last_names_first(toren)
            else:
                toren.click(toren.find("Button", name))
                toren.wait(lambda nodes: any(n.name == "Largest first" for n in nodes))
            assert program(toren.tree(), "usage")[-1] == "1", rows(toren.tree())

        alone_and_in_front("Program")
        bar.click()
        alone_and_in_front("Memory")
        # The third button from the right minimizes. Nothing takes a click there then.
        window = next(n for n in toren.tree() if n.role == "Window")
        toren.point(window.width - 91, -20)
        toren.button(True)
        toren.button(False)
        toren.click(toren.find("Button", "Threads"))
        pump_for(2)
        assert toren.focused().name == "Memory", toren.focused()
        bar.click()
        alone_and_in_front("Program")
        print("usage: a click on the bar's numbers opens the app once, and brings its window back")

        toren.key("f11")
        toren.wait(lambda nodes: nodes[0].height == 800)
        pump_for(2)
        mark = len(toren.transcript)
        pump_for(6)
        assert not bar.drawn(mark), bar.drawn(mark)
        toren.key("f11")
        bar.wait(lambda cpu, ram: cpu.endswith("%"), after=mark)
        print("usage: the bar is not drawn under a full-screen window, and goes on after it")
        check_permissions(toren, picture)


def check_permissions(toren, picture):
    """The padlock beside the start button, with Performance's window in front."""
    shown = re.compile(rb"gui-permissions: (?:(\d+) (\d+) ([^\r\n]+)|none)\r?\n")

    def wait_for(name):
        deadline = time.monotonic() + 30
        while not (seen := shown.findall(bytes(toren.transcript))) or seen[-1][2] != name:
            assert time.monotonic() < deadline, f"beside the start button: {seen[-3:]}"
            toren.pump()
        return seen[-1]

    def light(wanted):
        """Whether the bottom rows, with the wallpaper and the dock, have their light."""
        deadline = time.monotonic() + 30
        while True:
            width, pixels = toren.picture()
            if (max(pixels[-40 * 3 * width:]) > 60) == wanted:
                return
            assert time.monotonic() < deadline, f"light {wanted} expected"
            time.sleep(0.5)

    x, y, _ = wait_for(b"Performance")
    light(True)
    if picture:
        screenshot(toren, picture)
    toren.home()
    toren.move(int(x), int(y))
    toren.button(True)
    toren.button(False)
    light(False)
    # As new as any dialog: it hears no key for half a second.
    time.sleep(1)
    toren.key("esc")
    light(True)
    print("usage: the padlock beside the start button opens the app's permissions")

    mark = len(toren.transcript)
    toren.key("meta_l")
    toren.wait_menu(after=mark)
    toren.key("ret")
    wait_for(b"")
    print("usage: the terminal has no padlock")


def screenshot(toren, path):
    with tempfile.TemporaryDirectory() as folder:
        dump = Path(folder) / "screen.png"
        toren.qmp("screendump", {"filename": str(dump), "format": "png"})
        subprocess.run(["cp", str(dump), path], check=True)


def check(iso, picture):
    with Toren(iso) as toren:
        toren.launch("usage", timeout=120)
        # Its first reading has nothing to compare with; drawing the window is work.
        nodes = toren.wait(lambda nodes: graph(nodes, "Processor use") > 0 and program(nodes, "usage"), timeout=60)
        cores = [n.name for n in nodes if n.role == "Canvas" and re.match(r"Core \d: \d+ %$", n.name)]
        assert len(cores) == 2, cores
        assert 0 < graph(nodes, "Memory use") < 100, nodes
        assert graph(nodes, "Threads in") >= len(rows(nodes)), nodes
        own = program(nodes, "usage")
        assert own[1] == "Toren" and own[-1] == "1" and int(own[-2]) >= 1, own
        assert program(nodes, "gui-control-server"), rows(nodes)
        print(f"usage: two cores, the memory and the programs are there; its own row: {own}")

        # By name, so that no row moves before the click.
        toren.home()
        nodes = last_names_first(toren)
        toren.click(next(n for n in nodes if n.role == "ListItem" and n.name.startswith("usage,")))
        toren.wait(lambda nodes: any(n.role == "Label" and re.match(r"Chosen program: \d+ %$", n.name) for n in nodes))
        print("usage: a selected program has its share under the graphs")

        toren.shell("run ticker")
        started = lambda nodes: [row for row in rows(nodes) if row[:2] == ["ticker", "Program"]]
        toren.wait(started, timeout=60)
        toren.wait(lambda nodes: not started(nodes), timeout=60)
        print("usage: a program is there while it runs")
        if picture:
            for _ in range(3):
                toren.shell("log system")
                time.sleep(6)
                toren.pump()
            screenshot(toren, picture)

        # The Apps menu opens on the terminal, whose window has a shell of its own.
        assert program(toren.tree(), "shell")[-1] == "1"
        mark = len(toren.transcript)
        toren.key("meta_l")
        toren.wait_menu(after=mark)
        toren.key("ret")
        nodes = toren.wait(lambda nodes: program(nodes, "terminal") and program(nodes, "shell")[-1] == "2", timeout=60)
        print(f"usage: two shells in one row: {program(nodes, 'shell')}")

    with Toren(iso) as toren:
        nodes = toren.start("usage")
        assert any(n.name == "The numbers cannot be read" for n in nodes) and not rows(nodes), nodes
        print("usage: without the grant there is nothing to see")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("iso")
    parser.add_argument("--screenshot")
    args = parser.parse_args()
    check(args.iso, args.screenshot)
    check_bar(args.iso, args.screenshot)


if __name__ == "__main__":
    main()
