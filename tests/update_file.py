#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""A running Toren installs a signed update file from a USB stick (ADR-0058 step 3), and nothing else.

    update_file.py <directory for its files> <TEST_UPDATER> <NEXT_UPDATER> <NEXT_CHECK> <TEST_SHELL> <TEST_FILES> <signing tool>
        <test key> <other key> <secret notice key> <QEMU and its options...>

Every boot is one from an installed disk, whose `updater` trusts the test key (`make test-updater`). The update that it
installs changes the key: the `updater` in it trusts the other one, and its `update-check` a notice key and the server in
tests/http_answer.py, for `update get`. Then a boot has the `updater` that is released, and a `tfs-server` of a later security version (TEST_FILES). In the last one the user has gone back. Every key goes through a USB keyboard, the only one there is. The keys
are made for this run (tests/run.sh), with the passphrase in `PASSPHRASE`. Exit status 0 if all is well.
"""
import os
import re
import shutil
import socket
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))  # `python3 -I` leaves it out
import gpt_disk  # noqa: E402
from install_by_hand import text_first  # noqa: E402

PASSPHRASE = b"only for this test run\n"
KEYS = {" ": "spc", "/": "slash", ".": "dot"}
MIB = gpt_disk.MIB
# Of an update file (user/toren-update): the head, and a byte in each of its two signatures.
HEAD = 9 * 4096
SIGNATURES = {"slh-dsa-wrong": 600, "ml-dsa-wrong": 512 + 29_792 + 100}
ESP, TFS, SLOT_A, SLOT_B = 1, 2, 3, 4
WRITING = rb"updater: writing the new version"
START = time.monotonic()
# Nothing but the server of the test.
NET = ",restrict=on,guestfwd=tcp:10.0.2.100:443-cmd:python3 -I tests/http_answer.py p256"
TRIES = rb"the start menu offers the new version for a try"


def say(text):
    print(f"[{time.monotonic() - START:4.0f} s] {text}", flush=True)


def run(*args, **more):
    return subprocess.run([str(a) for a in args], check=True, stdout=subprocess.PIPE, **more).stdout


class Files:
    """The update files, each on a stick of its own."""

    def __init__(self, out, updater, next_programs, tool, key, other_key, notice_secret):
        self.out, self.tool, self.key, self.other_key = out, tool, key, other_key
        self.env = {**os.environ, "MTOOLS_SKIP_CHECK": "1"}
        # The system that is on the disk, and the one in the update: each with its `updater` for this test.
        self.first, self.system = out / "first.img", out / "system.img"
        for image, its_updater in ((self.first, updater), (self.system, next_programs["updater"])):
            shutil.copy("build/system.img", image)
            self.put(image, "updater", its_updater)
            text_first(image)
        for name, program in next_programs.items():
            self.put(self.system, name, program)
        whole = self.signed("whole", self.system, "0.99.0")
        # A small one for what is refused, or not written.
        small_image = out / "small.img"
        run("mformat", "-C", "-i", small_image, "-T", 40 * MIB // 512, "-h", "64", "-s", "32", "-F", "::")
        run("mmd", "-i", small_image, "::/boot", "::/boot/limine")
        run("mcopy", "-i", small_image, "build/limine-disk.conf", "::/boot/limine/limine.conf")
        small = self.signed("small", small_image, "0.99.0")
        # An image that needs the slot's last MiB too.
        large_image = out / "large.img"
        run("mformat", "-C", "-i", large_image, "-T", 256 * MIB // 512, "-h", "64", "-s", "32", "-F", "::")
        run("mmd", "-i", large_image, "::/boot", "::/boot/limine")
        run("mcopy", "-i", large_image, "build/limine-disk.conf", "::/boot/limine/limine.conf")
        other = self.signed("other-key", small_image, "0.99.0", key=other_key)
        self.files = {
            "whole": whole,
            "small": small,
            "other-key": other,
            "large": self.signed("large", large_image, "0.99.0"),
            "older": self.signed("older", small_image, "0.0.1"),
            "cut": whole[: len(whole) - 3 * MIB],
        }
        for name, at in SIGNATURES.items():
            self.files[name] = small[:at] + bytes([small[at] ^ 1]) + small[at + 1:]
        for name, data in self.files.items():
            self.stick(name, data)
        # What the server has.
        update, notice = (Path(os.environ[name]) for name in ("TOREN_TEST_UPDATE", "TOREN_TEST_NOTICE"))
        update.write_bytes(other)
        notice.unlink(missing_ok=True)
        run(tool, "sign-notice", other_key.with_suffix(".pub"), notice, update, env={**os.environ, "TOREN_NOTICE_KEY": notice_secret.read_text()})

    def put(self, image, name, program, at=""):
        run("mcopy", "-o", "-i", f"{image}{at}", program, f"::/boot/user/{name}", env=self.env)

    def signed(self, name, image, version, key=None):
        sparse, packed, done = (self.out / f"{name}.{kind}" for kind in ("sparse", "packed", "update"))
        run(sys.executable, "-I", "tools/esp_sparse.py", image, sparse)
        run(self.tool, "pack", sparse, packed, version, "0123456789ab", "2000000000")
        run(self.tool, "--secret-stdin", "sign", key or self.key, packed, done, input=PASSPHRASE)
        data = done.read_bytes()
        for file in (sparse, packed, done):
            file.unlink()
        return data

    def stick(self, name, data):
        fat, file = self.out / "fat.img", self.out / "file"
        file.write_bytes(data)
        size = max(40 * MIB, (len(data) // MIB + 8) * MIB)
        fat.unlink(missing_ok=True)
        run("mformat", "-C", "-i", fat, "-T", size // 512, "-h", "64", "-s", "32", "-F", "-v", "STICK", "::")
        run("mcopy", "-i", fat, file, "::/toren.update", env=self.env)
        gpt_disk.stick(str(self.stick_path(name)), str(fat))
        fat.unlink()
        file.unlink()

    def stick_path(self, name):
        return self.out / f"stick-{name}.raw"


class Machine:
    """One boot of the disk."""

    def __init__(self, out, name, qemu, disk, files, prompt=rb"toren:/>", net=NET):
        self.log, monitor = out / f"{name}.log", out / f"{name}.mon"
        say(f"boot: {name}")
        # OVMF keeps its boot order in this file; without it the disk is always found.
        subprocess.run(["mdel", "-i", f"{disk}@@1M", "::/NvVars"], capture_output=True)
        self.files = files
        self.qemu = subprocess.Popen([
            *qemu, "-serial", f"file:{self.log}", "-monitor", f"unix:{monitor},server,nowait",
            "-device", "qemu-xhci,id=xhci,p2=8,p3=8", "-device", "usb-kbd,bus=xhci.0,port=1",
            "-drive", f"if=none,id=disk,format=raw,file={disk}", "-device", "pcie-root-port,id=disk-port",
            "-device", "virtio-blk-pci,bus=disk-port,drive=disk,disable-legacy=on,disable-modern=off",
            "-netdev", f"user,id=net0{net}",
            "-device", "usb-net,netdev=net0,bus=xhci.0,port=2",
        ])
        try:
            if files:
                self.wait(prompt, 0, 150)
                self.files_on_disk(first=name == "refused")
                self.keyboard(0)
            else:
                self.wait(prompt, 0, 150)
            self.monitor = socket.socket(socket.AF_UNIX)
            self.monitor.settimeout(3)
            self.monitor.connect(str(monitor))
        except BaseException:
            self.qemu.kill()
            raise

    def __enter__(self):
        return self

    def __exit__(self, *_):
        """The power goes."""
        self.qemu.kill()
        self.qemu.wait()
        self.monitor.close()

    def text(self):
        data = self.log.read_bytes() if self.log.exists() else b""
        # A colour of which only a part is written yet does not count (DOS-337): it would move the places of what comes after it.
        return re.sub(rb"\x1b(\[[0-9;]*[A-Za-z]|(\[[0-9;]*)?\Z)", b"", data).replace(b"\r", b"")

    def wait(self, what, start, seconds):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if found := re.search(what, self.text()[start:]):
                return found
            time.sleep(0.05)
        # The reason last: tests/run.sh shows only the end.
        raise SystemExit(f"{self.text()[start:].decode(errors='replace')[-6000:]}\n"
                         f"FAIL no {what} after {seconds} s; the output from there is above")

    def keyboard(self, start):
        self.wait(rb"(?s)xhci-driver: keyboard input active.*report ring armed", start, 60)

    def files_on_disk(self, first):
        """The first boot makes the pool, the later ones mount it. Files in RAM or a new pool would lose /a.txt."""
        expected = b"volume 'home' created on disk" if first else b"mounted TFS volume 'home' from disk"
        lines = [line for line in self.text().split(b"\n") if re.match(rb"tfs-server: |part-server|Disk: |virtio-blk", line)]
        if not any(expected in line for line in lines):
            raise SystemExit(f"FAIL the log does not say \"{expected.decode()}\"; what it says of the disk:\n"
                             f"{b'\n'.join(lines).decode(errors='replace')}")

    def command(self, command, pause=0.12):
        self.monitor.sendall(command.encode() + b"\n")
        time.sleep(pause)

    def type(self, line):
        """Type the line; what comes after it in the log starts at the result."""
        start = len(self.text())
        for key in [KEYS.get(key, key) for key in line] + ["ret"]:
            self.command(f"sendkey {key} 40")
        return start

    def plug(self, name):
        # Unplugging takes the drive away too.
        self.command(f"drive_add 0 if=none,id={name},format=raw,file={self.files.stick_path(name)}")
        self.command(f"device_add usb-storage,bus=xhci.0,id={name}-stick,drive={name}", 0.5)

    def unplug(self, name):
        self.command(f"device_del {name}-stick", 0.5)

    def refuse(self, stick, why):
        """`update` with this stick asks nothing, writes nothing and says `why`."""
        if stick:
            self.plug(stick)
        start = self.type("update")
        self.wait(why, start, 120)
        self.keyboard(start)
        assert b"to install it" not in self.text()[start:], "it asked"
        if stick:
            self.unplug(stick)
        say(f"{stick}: {why.decode()}")

    def ask(self, stick, answer):
        """`update` with this stick, up to the answer to its question (`None`: the right one)."""
        self.plug(stick)
        start = self.type("update")
        began = time.monotonic()
        self.answer(start, answer, from_stick=True)
        say(f"{stick}: {time.monotonic() - began:.0f} s to the answer")
        self.unplug(stick)
        return start

    def answer(self, start, answer, from_stick=False):
        """Answer the question for the code (`None`: the right one). Only for a stick does the keyboard go away."""
        code = self.wait(rb"Type ([A-Z2-9]{4}) to install it|Not updated|nothing was written", start, 300)[1]
        if not code:
            raise SystemExit(f"it did not ask:\n{self.text()[start:].decode(errors='replace')[-3000:]}")
        code = code.decode().lower()
        if from_stick:
            self.keyboard(start)
        self.type(code if answer is None else answer)
        return start


def menu(disk):
    with open(disk, "rb") as f:
        f.seek(gpt_disk.menu_at(disk))
        return f.read(512).split(b"\n")[0].removeprefix(b"# TOREN-SLOTS-1 ").decode()


def partition_bytes(disk, n):
    first, last, _ = gpt_disk.partition(disk, n)
    with open(disk, "rb") as f:
        f.seek(first * 512)
        return f.read((last + 1 - first) * 512)


def wait_until_written(disk, system, start):
    """Until the first block with data after `start` is in slot B: about a third of the system."""
    with open(system, "rb") as image, open(disk, "rb") as f:
        image.seek(start)
        while not any(data := image.read(4096)):
            start += 4096
        at = gpt_disk.partition(disk, SLOT_B)[0] * 512 + start
        for _ in range(6000):
            if os.pread(f.fileno(), 4096, at) == data:
                return
            time.sleep(0.01)
    raise SystemExit("the new version is not being written")


def check(what, right):
    if not right:
        raise SystemExit(f"FAIL {what}")
    say(f"ok: {what}")


def main():
    out, updater, next_updater, next_check, shell, later_files, tool, key, other_key, secret = (Path(a) for a in sys.argv[1:11])
    qemu = sys.argv[11:]
    files = Files(out, updater, {"updater": next_updater, "update-check": next_check, "shell": shell}, tool, key, other_key, secret)
    disk = str(out / "disk.raw")
    gpt_disk.slots(disk, "build/selector.sparse", str(files.first))

    with Machine(out, "refused", qemu, disk, files) as pc:
        start = pc.type("write /a.txt kept")
        pc.wait(rb"\ntoren:/> ", start, 30)
        # So that a lost key here and a file lost later look different (DOS-271).
        start = pc.type("cat /a.txt")
        pc.wait(rb"\nkept\n", start, 30)
        say("ok: the file is written")
        before = gpt_disk.outside_sha(disk, TFS)
        pc.refuse(None, rb"No USB stick has a file named toren\.update")
        pc.refuse("other-key", rb"the file is not signed with a key")
        for stick in SIGNATURES:
            pc.refuse(stick, rb"the file is not signed with a key")
        pc.refuse("older", rb"the file has an older version")
        pc.wait(rb"the lowest security version for updates is now 1", 0, 120)
        pc.refuse("large", rb"the new system is too large for this disk's system partitions")
        pc.refuse("cut", rb"the file is damaged or cut off")
        pc.plug("small")
        pc.refuse("whole", rb"more than one file named toren\.update")
        pc.unplug("small")
        start = pc.ask("small", "no")
        pc.wait(rb"updater: nothing was written", start, 20)
        check("nothing outside the Toren partition was written", gpt_disk.outside_sha(disk, TFS) == before)

        others = gpt_disk.outside_sha(disk, [ESP, TFS, SLOT_B])
        esp = partition_bytes(disk, ESP)
        start = pc.ask("whole", None)
        pc.wait(WRITING, start, 30)
        wait_until_written(disk, files.system, start=20 * MIB)
    data = partition_bytes(disk, SLOT_B)
    check("the power went in the middle of the write", any(data) and TRIES not in re.sub(rb"\r", b"", pc.log.read_bytes()))
    check("the menu does not offer what is half-written", menu(disk) == "a none" and not any(data[:4096]))

    with Machine(out, "installed", qemu, disk, files) as pc:
        start = pc.ask("whole", None)
        pc.wait(rb"updater: done\.", start, 300)
    check("slot A and the tables are as they were", gpt_disk.outside_sha(disk, [ESP, TFS, SLOT_B]) == others)
    check("the start partition changed only in the menu", same_files(out, esp, partition_bytes(disk, ESP)))
    check("the menu offers the new version", menu(disk) == "a trial")
    data = partition_bytes(disk, SLOT_B)
    # As the image, but for the locator that tools/esp_sparse.py puts in the reserved sector 16.
    system = bytearray(files.system.read_bytes())
    system[16 * 512:17 * 512] = data[16 * 512:17 * 512]
    check("the locator is in slot B", data[16 * 512:].startswith(b"TOREN-SYSTEM-001"))
    check("slot B holds the system", data[: len(system)] == system)
    check("and the signed head", data[-MIB:][:HEAD] == files.files["whole"][:HEAD])

    gpt_disk.choose(disk)
    with Machine(out, "trial", qemu, disk, files) as pc:
        start = pc.ask("other-key", None)
        pc.wait(rb"the version that is running is new itself", start, 20)
        check("a version on trial writes nothing over the old one", menu(disk) == "a trial")
        pc.wait(rb"the new version works and is the usual one", 0, 120)
        check("it took over", menu(disk) == "b previous")
        # The update changed the key: the file that the version before it refused is now the right one.
        pc.refuse("small", rb"the file is not signed with a key")
        start = pc.ask("other-key", None)
        pc.wait(rb"updater: done\.", start, 300)
        check("an update signed with the new key is installed", menu(disk) == "b trial")
        # The same file from the network. The code is asked for as with a stick, and nothing is written without it.
        pc.wait(rb"net-service: online", 0, 60)
        before = gpt_disk.outside_sha(disk, TFS)
        start = pc.answer(pc.type("update get"), "no")
        pc.wait(rb"updater: nothing was written", start, 20)
        check("a downloaded update is not installed without the code", gpt_disk.outside_sha(disk, TFS) == before)
        start = pc.answer(pc.type("update get"), None)
        pc.wait(rb"updater: done\.", start, 300)
        check("a downloaded update is installed", menu(disk) == "b trial")
        update = Path(os.environ["TOREN_TEST_UPDATE"])
        data = update.read_bytes()
        update.write_bytes(data[:-1] + bytes([data[-1] ^ 1]))
        start = pc.type("update get")
        pc.wait(rb"updater: the file is damaged or cut off", start, 60)
        check("a changed one is refused", b"to install it" not in pc.text()[start:])

    slot = f"@@{slot_at(disk, SLOT_B)}"
    files.put(disk, "updater", Path("user/target/x86_64-unknown-none/release/updater"), slot)
    files.put(disk, "tfs-server", later_files, slot)
    with Machine(out, "released", qemu, disk, files) as pc:
        start = pc.type("cat /a.txt")
        pc.wait(rb"\nkept\n", start, 30)
        pc.refuse("small", rb"the file is not signed with a key")
        pc.refuse("other-key", rb"the file is not signed with a key")
        check("a released updater does not trust the test keys", menu(disk) == "b trial")
        pc.wait(rb"the lowest security version for updates is now 2", 0, 120)

    # As if the user started the previous version from the menu: it is not what decides any more.
    files.put(disk, "updater", next_updater, slot)
    files.put(disk, "tfs-server", Path("user/target/x86_64-unknown-linux-musl/release/tfs-server"), slot)
    with Machine(out, "back", qemu, disk, files) as pc:
        pc.refuse("other-key", rb"security")
        check("a version with a hole that a later one closed is not installed", menu(disk) == "b trial")
    return 0


def slot_at(disk, n):
    return gpt_disk.partition(disk, n)[0] * 512


def same_files(out, before, after):
    """The same files but for the menu and what OVMF keeps there."""
    found = []
    for data in (before, after):
        image, folder = out / "esp.img", out / "esp"
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir()
        image.write_bytes(data)
        run("mcopy", "-s", "-i", image, "::/", folder)
        found.append({
            str(f.relative_to(folder)): f.read_bytes()
            for f in folder.rglob("*") if f.is_file() and f.name not in ("NvVars", "limine.conf")
        })
    return found[0] == found[1]


if __name__ == "__main__":
    sys.exit(main())
