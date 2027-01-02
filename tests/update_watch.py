#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""The desktop looks for updates by itself (ADR-0058 section 8), and only when the user wants it.

    update_watch.py <directory for its files> <TEST_UPDATE_CHECK> <NOTICES> <QEMU and its options...>

Every boot is one from an installed disk that is not encrypted, with an `update-check` that trusts the test's keys, begins at once and says what
it found (`make test-updater`). The server is tests/http_answer.py, at an address that counts as the internet, in a network of the
test's own (apps/own_network.py). Exit status 0 if all is well.
"""
import os
import re
import shutil
import socket
import subprocess
import sys
import threading
import time
from datetime import datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))  # `python3 -I` leaves it out
sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "apps"))
import gpt_disk  # noqa: E402
from install_by_hand import text_first  # noqa: E402
from own_network import SERVER, in_own_network  # noqa: E402
import update_file  # noqa: E402

# The file service has the disk.
DISK = rb"volume 'home'"
ONLINE = rb"net-service: online"


class Machine(update_file.Machine):
    """One boot of the disk, `days` from now."""

    def __init__(self, out, name, qemu, disk, prompt, days=0):
        today = datetime.now(timezone.utc) + timedelta(days=days)
        super().__init__(out, name, [*qemu, "-rtc", f"base={today:%Y-%m-%dT%H:%M:%S}"], disk, None, prompt, net="")

    def says(self, what, before=rb""):
        """What the program says after the line `before`. It asks again and again, and has no network at first."""
        start = self.wait(before, 0, 150).end()
        self.wait(rb"update-check: TEST " + what + rb"\n", start, 60)
        update_file.say(f"ok: {what.decode()}")

    def tells(self, message):
        """The line that the user sees. The desktop asks half a minute after its start, and then less and less often."""
        self.wait(rb"gui-desktop: says " + message + rb"\r?\n", 0, 120)
        update_file.say(f"ok: the desktop says {message.decode()}")
        # For a human: a picture of it.
        if pictures := os.environ.get("UPDATE_PICTURES"):
            time.sleep(1)
            self.command(f"screendump {pictures}/{message.decode()}.ppm")
            time.sleep(1)


def serve(answer):
    """tests/http_answer.py for every connection to the server's address, as QEMU does it in the other cases."""
    env = {**os.environ, "TOREN_TEST_SERVER": SERVER, "TOREN_TEST_NOTICE": str(answer)}
    server = socket.create_server((SERVER, 443))
    while True:
        client, _ = server.accept()
        with client:
            subprocess.Popen([sys.executable, "-I", "tests/http_answer.py", "p256"], stdin=client, stdout=client, stderr=subprocess.DEVNULL, env=env)


def check(out, program, notices, *qemu):
    out, program, notices = Path(out), Path(program), Path(notices)
    answer = out / "answer"
    threading.Thread(target=serve, args=(answer,), daemon=True).start()
    system, disk = out / "system.img", str(out / "disk.raw")
    shutil.copy("build/system.img", system)
    subprocess.run(["mcopy", "-o", "-i", system, program, "::/boot/user/update-check"], check=True, env={**os.environ, "MTOOLS_SKIP_CHECK": "1"})
    gpt_disk.slots(disk, "build/selector.sparse", str(system))
    text = str(out / "text.raw")

    shutil.copy(notices / "newer", answer)
    with Machine(out, "off", qemu, disk, DISK) as pc:
        pc.says(rb"on false")
        pc.wait(ONLINE, 0, 60)
        time.sleep(5)
        update_file.check("it asks nobody", not re.search(rb"TEST (right|not believed|no answer)", pc.text()))

    # The same disk, but it starts with the shell.
    with open(disk, "r+b") as file:
        at, slot = gpt_disk.partition(disk, update_file.SLOT_A)[0] * 512, system.stat().st_size
        shutil.copy(system, text)
        text_first(text)
        gpt_disk.copy_bytes(open(text, "rb"), 0, file, at, slot)
    with Machine(out, "turn-on", qemu, disk, rb"toren:/>") as pc:
        pc.keyboard(0)
        start = pc.type("settings set updates.check true")
        pc.wait(rb"\ntoren:/> ", start, 30)
    with open(disk, "r+b") as file:
        gpt_disk.copy_bytes(open(system, "rb"), 0, file, at, slot)

    with Machine(out, "newer", qemu, disk, DISK) as pc:
        pc.says(rb"right, Newer\(Version\(\[0, 99, 0\]\)\)")
        pc.wait(rb"update-check: there is a newer version, Toren OS 0\.99\.0", 0, 10)
        pc.tells(rb"update-found")
    # A right notice, but from before the one that it has seen: somebody may be hiding the newer version.
    shutil.copy(notices / "before", answer)
    with Machine(out, "older-notice", qemu, disk, DISK) as pc:
        pc.says(rb"not believed, Quiet")
    # No answer. It says nothing of that until thirty days have gone.
    answer.unlink()
    with Machine(out, "silent", qemu, disk, DISK, days=29) as pc:
        pc.says(rb"no answer, Quiet", before=ONLINE)
    with Machine(out, "blind", qemu, disk, DISK, days=31) as pc:
        pc.says(rb"no answer, Blind\(31\)", before=ONLINE)
        pc.tells(rb"update-blind")
    return 0


if __name__ == "__main__":
    sys.exit(in_own_network(check))
