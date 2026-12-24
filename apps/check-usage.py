#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Open Performance as a user does, on the real kernel's numbers.

Needs an ISO built with `make iso APP_FEATURES=usage/test-trace
USER_FEATURES=gui-control-server/test-menu-trace` (tools/app-ci.py runs it).

1. From the Apps menu it has the grant `usage`: both cores of the computer, its memory, and the programs that run,
   itself among them, using some of the processor.
2. A click selects a program, whose share is then under the graphs.
3. A program that the shell runs turns up with its name, but not as one of Toren's own, and is gone when it has
   ended, and a second shell is a second copy in the
   same row.
4. Started from the shell it has no such grant, and the window says so instead of showing anything.

Usage: check-usage.py ISO [--screenshot PNG]
"""
import argparse
import re
import subprocess
import tempfile
import time
from pathlib import Path

from toren_qemu import Toren


def rows(nodes):
    """Program, type, processor, memory, threads and copies of every row in view."""
    return [n.name.split(", ") for n in nodes if n.role == "ListItem"]


def program(nodes, name):
    return next((row for row in rows(nodes) if row[0] == name), None)


def graph(nodes, starts):
    """The number that a graph's name ends in."""
    name = next(n.name for n in nodes if n.role == "Canvas" and n.name.startswith(starts))
    return int(re.search(r"(\d+)(?: %)?$", name).group(1))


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
        toren.click(toren.find("Button", "Program"))
        nodes = toren.wait(lambda nodes: any(n.name == "Smallest first" for n in nodes))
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


if __name__ == "__main__":
    main()
