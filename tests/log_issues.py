#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""The boot entry "Log issues" of the ISO that people get, from a USB stick.

    log_issues.py <directory for its files> <ISO> <QEMU and its options...>

The ISO of `make iso` is the stick. The entry must write a log by itself, and one more at `shutdown`, to the partition
TOREN-LOGS, and nothing else on the stick may change. Without that partition it must say so, and the shell must work.
Exit status 0 if all is well.
"""
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))  # `python3 -I` leaves it out
import gpt_disk  # noqa: E402
from install_by_hand import PROMPT, Machine, entries, menu, say, usb  # noqa: E402

ENTRY = "Log issues"
LOGS = 4
DONE = rb"Do what goes wrong, and write 'log save'"


def result(pc, what):
    """What came of the save is said at once, and again when the USB drivers are back, whose lines push it off the screen."""
    pc.wait(rb"Saving\.", 90)
    saving = pc.read
    pc.wait(what, 90)
    pc.wait(what, 60)
    # The keyboard and the mouse were away while the stick was written.
    if (back := pc.text()[saving:pc.read].count(b"report ring armed")) != 2:
        raise SystemExit(f"FAIL {pc.name}: {back} of the keyboard and the mouse were back when the result was said again")


def start(out, name, qemu, stick, names):
    pc = Machine(out, name, qemu, usb(stick))
    pc.choose(names, ENTRY)
    pc.wait(rb"This start is written to the USB stick", 150)
    return pc


def main():
    out, iso, qemu = Path(sys.argv[1]), sys.argv[2], sys.argv[3:]
    names = entries(menu(iso, out))
    stick = out / "stick.raw"
    shutil.copyfile(iso, stick)
    first = gpt_disk.partition(stick, LOGS)[0]
    before = gpt_disk.outside_sha(stick, LOGS)

    with start(out, "logs", qemu, stick, names) as pc:
        result(pc, rb"Saved: TOREN-LOGS")
        pc.wait(DONE)
        pc.wait(PROMPT)
        pc.type("shutdown")
        pc.wait(rb"Saved: TOREN-LOGS", 90)
        if pc.qemu.wait(60) != 0:
            raise SystemExit("FAIL logs: QEMU did not end well")
    image = f"{stick}@@{first * 512}"
    saved = out / "saved"
    shutil.rmtree(saved, ignore_errors=True)
    saved.mkdir()
    subprocess.run(["mcopy", "-s", "-n", "-i", image, "::/*", saved], check=True)
    logs = sorted(path for path in saved.rglob("*") if path.is_file())
    if len(logs) != 2:
        raise SystemExit(f"FAIL {len(logs)} files on the stick, not 2: {logs}")
    for log in logs:
        text = log.read_text(errors="replace")
        for part in ("Toren OS", "== log system ==", "== log hw ==", "xhci"):
            if part not in text:
                raise SystemExit(f"FAIL {log.name} has no {part!r}")
    if gpt_disk.outside_sha(stick, LOGS) != before:
        raise SystemExit("FAIL the stick changed outside TOREN-LOGS")
    say("ok: two logs on the stick, and nothing else changed")

    subprocess.run(["sgdisk", "-d", str(LOGS), stick], check=True, capture_output=True)
    with start(out, "no-partition", qemu, stick, names) as pc:
        result(pc, rb"Not saved")
        pc.wait(PROMPT)
        pc.type("ver")
        pc.wait(rb"Toren OS")
    say("ok: without the partition it says so, and the shell works")
    stick.unlink()


main()
