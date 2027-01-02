#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Start Toren in QEMU with Secure Boot on (docs/BOOT.md "Secure Boot").

Usage: secure_boot.py <iso root of `make iso`> <the unsigned ISO>   (`make test-secure-boot`)

The keys are made here, for this run only, and thrown away with the work folder. The firmware
(OVMF) trusts one of them and nothing else. Then:
  * an ISO signed with it starts Toren, and still starts through BIOS,
  * so does the program behind "Start Toren OS from the disk" on that ISO,
  * an unsigned ISO and one signed with another key are refused by the firmware,
  * with one byte changed in the kernel, in a program or in limine.conf, Limine refuses,
  * a disk as the installer leaves it starts the slot that its menu, or the person, chooses
    (`boot/selector`), and a slot with an unsigned Limine or a changed kernel does not start,
  * the kernel gets `toren/boot.conf` from such a disk, takes only the values it knows from it, and
    starts with the defaults without it.

Environment: OVMF_SECURE (firmware with Secure Boot), OVMF_VARS (its empty variables), TEST_TIMEOUT.
"""
import concurrent.futures
import os
import pathlib
import re
import shutil
import subprocess
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))  # `python3 -I` leaves it out
import gpt_disk  # noqa: E402
import install_by_hand as hand  # noqa: E402

CODE = os.environ.get("OVMF_SECURE", "/usr/share/OVMF/OVMF_CODE_4M.secboot.fd")
VARS = os.environ.get("OVMF_VARS", "/usr/share/OVMF/OVMF_VARS_4M.fd")
TIMEOUT = int(os.environ.get("TEST_TIMEOUT", "120"))
WORK = pathlib.Path("build/test-secure-boot")
OWNER = "7e57ab1e-0000-4000-8000-000000000000"
STARTED = "toren:/>"  # The shell's prompt: kernel and programs are there.
# Every character has its own place on the screen in what Limine and the firmware write.
CONTROL = re.compile(r"\x1b\[[0-9;?=]*[A-Za-z]")
REFUSED = "Access Denied"


SETTINGS = "Boot settings (toren/boot.conf): "
# What nobody signed must not become more than a setting: the kernel knows `test=`, `nosmp` and `lang=`.
EVIL_SETTINGS = b"""lang = "xx"
keymap = "dvorak"
time = "on"
test = "tfsdisk"
nosmp
test=tfs_disk nosmp lang=sv keymap=se
cmdline = "nosmp"
"""


def run(*command):
    done = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if done.returncode:
        sys.exit(f"{' '.join(map(str, command))}\n{done.stdout[-4000:]}")


def new_key(name):
    key, cert = WORK / f"{name}.key", WORK / f"{name}.pem"
    run("openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-sha256", "-days", "2",
        "-subj", f"/CN=TOREN TEST KEY, DO NOT TRUST ({name})", "-keyout", key, "-out", cert)
    return key, cert


def signed_iso(root, name, key, cert):
    """As `make iso` with a key makes it, from the files that are already built."""
    folder, iso = WORK / f"root-{name}", WORK / f"{name}.iso"
    shutil.copytree(root, folder)
    run("make", "--no-print-directory", "pack-iso", f"ISO_ROOT={folder}", f"ISO={iso}",
        f"SECURE_BOOT_KEY={key}", f"SECURE_BOOT_CERT={cert}")
    return folder, iso


def changed(iso, name, file, at, new):
    """A copy of the ISO with one byte of `file` changed where it lies (also in the installer's image)."""
    content, image = file.read_bytes(), iso.read_bytes()
    if content not in image or content[at] == new:
        sys.exit(f"{name}: cannot change one byte of {file}")
    image = image.replace(content, content[:at] + bytes([new]) + content[at + 1:])
    copy = WORK / f"{name}.iso"
    copy.write_bytes(image)
    return copy


def boot(name, image, wanted, bios=False, keys=None, also=(), never=()):
    """Start it until `wanted` is on the serial port. `keys`: a text to wait for, and what to type then.
    `also` must be there by then, `never` must not. Returns what went wrong, or None."""
    variables, log = WORK / f"{name}.vars", WORK / f"{name}.log"
    shutil.copyfile(WORK / "trusted.vars", variables)
    disk = ["-cdrom", image] if image.suffix == ".iso" else [
        "-drive", f"if=none,id=disk,format=raw,snapshot=on,file={image}", "-device", "ide-hd,drive=disk"]
    firmware = [] if bios else [
        "-global", "driver=cfi.pflash01,property=secure,value=on",
        "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={CODE}",
        "-drive", f"if=pflash,format=raw,unit=1,file={variables}"]
    # No display: what Limine says then comes on the serial port, through the firmware.
    qemu = subprocess.Popen(
        ["qemu-system-x86_64", "-M", "q35,smm=on", "-cpu", "max", "-smp", "2", "-m", "1G",
         *firmware, *disk, "-vga", "none", "-display", "none", "-monitor", "none", "-net", "none",
         "-no-reboot", "-chardev", f"stdio,id=serial,signal=off,logfile={log}", "-serial", "chardev:serial"],
        stdin=subprocess.PIPE, stdout=subprocess.DEVNULL)
    try:
        end = time.monotonic() + TIMEOUT
        while True:
            ended = qemu.poll() is not None or time.monotonic() > end
            text = CONTROL.sub("", log.read_text(errors="replace")) if log.exists() else ""
            started = STARTED in text
            if keys and keys[0] in text:
                qemu.stdin.write(keys[1].encode())
                qemu.stdin.flush()
                keys = None
            if wanted in text and (wanted == STARTED or not started):
                wrong = [f"no {part!r}" for part in also if part not in text]
                wrong += [f"{part!r}" for part in never if part in text]
                return f"{', '.join(wrong)}, see {log}" if wrong else None
            if started:
                return "Toren started"
            if ended:
                return f"no {wanted!r}, see {log}"
            time.sleep(0.3)
    finally:
        qemu.kill()
        qemu.wait()


class Disks:
    """Disks as the installer leaves them, made by `make esp-image` with the key."""

    def __init__(self, key, cert):
        self.system, self.selector = WORK / "system.img", WORK / "selector.sparse"
        run("make", "--no-print-directory", "esp-image", f"SECURE_BOOT_KEY={key}", f"SECURE_BOOT_CERT={cert}",
            f"SYSTEM_IMAGE={self.system}", f"SYSTEM_SPARSE={WORK / 'system.sparse'}",
            f"SELECTOR_IMAGE={WORK / 'selector.img'}", f"SELECTOR_SPARSE={self.selector}")
        self.unsigned, self.changed = WORK / "unsigned-slot.img", WORK / "changed-slot.img"
        shutil.copyfile(self.system, self.unsigned)
        run("mcopy", "-o", "-i", self.unsigned, "vendor/limine-12.13.0/BOOTX64.EFI", "::/EFI/BOOT/BOOTX64.EFI")
        kernel = subprocess.run(["mcopy", "-i", self.system, "::/boot/kernel", "-"], check=True, stdout=subprocess.PIPE)
        shutil.copyfile(self.system, self.changed)
        changed_kernel = WORK / "changed-kernel"
        half = len(kernel.stdout) // 2
        changed_kernel.write_bytes(
            kernel.stdout[:half] + bytes([kernel.stdout[half] ^ 1]) + kernel.stdout[half + 1:])
        run("mcopy", "-o", "-i", self.changed, changed_kernel, "::/boot/kernel")

    def make(self, name, menu, slot_a, slot_b=None, settings=None):
        """`menu`: its first lines, as `user/boot-slots.rs` writes it. `settings`: the bytes of
        `toren/boot.conf` instead of the image's own (English, US), or False for no such file."""
        disk = WORK / f"{name}.disk"
        gpt_disk.slots(disk, self.selector, slot_a)
        with open(disk, "r+b") as file:
            if slot_b:
                gpt_disk.copy_bytes(open(slot_b, "rb"), 0, file, gpt_disk.partition(disk, 4)[0] * 512,
                                    slot_b.stat().st_size)
            file.seek(gpt_disk.menu_at(disk))
            file.write(menu.encode().ljust(512, b"\n"))
        if settings is not None:
            run("mdel", "-i", f"{disk}@@1M", "::/toren/boot.conf")
        if settings:
            (WORK / "boot.conf").write_bytes(settings)
            run("mcopy", "-i", f"{disk}@@1M", WORK / "boot.conf", "::/toren/boot.conf")
        return disk


def main(root, unsigned):
    root = pathlib.Path(root)
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    key, cert = new_key("trusted")
    run("virt-fw-vars", "--input", VARS, "--output", WORK / "trusted.vars", "--secure-boot",
        "--set-pk", OWNER, cert, "--add-kek", OWNER, cert, "--add-db", OWNER, cert)
    folder, iso = signed_iso(root, "signed", key, cert)
    _, foreign = signed_iso(root, "foreign-key", *new_key("foreign"))

    def middle(name, file):
        size = file.stat().st_size
        byte = file.read_bytes()[size // 2]
        return changed(iso, name, file, size // 2, byte ^ 1)

    config = folder / "boot/limine/limine.conf"
    timeout = config.read_bytes().index(b"timeout: 5") + len("timeout: ")
    cases = [
        ("signed", iso, STARTED),
        ("signed-bios", iso, STARTED),
        ("unsigned", pathlib.Path(unsigned), REFUSED),
        ("foreign-key", foreign, REFUSED),
        ("changed-kernel", middle("changed-kernel", folder / "boot/kernel"), "does not match"),
        ("changed-program", middle("changed-program", folder / "boot/user/shell"), "does not match"),
        ("changed-config", changed(iso, "changed-config", config, timeout, ord("4")),
         "CHECKSUM MISMATCH FOR CONFIG FILE"),
    ]
    disks = Disks(key, cert)
    # Down to the folder that it is in, Enter to open that, down to it, and Enter.
    menu = hand.entries(config.read_text())
    folder, down = "Install or update", "\x1b[B"
    start_disk = (down * list(menu).index(folder) + "\r"
                  + down * (menu[folder].index("Start Toren OS from the disk") + 1) + "\r")
    good, bad = disks.system, disks.unsigned
    refused, one = "refused by Secure Boot", "# TOREN-SLOTS-1 a none"
    ask, nothing = "Press a number", "No Toren OS on this disk can start"
    cases = [(name, image, wanted, {"bios": name == "signed-bios"}) for name, image, wanted in cases] + [
        ("signed-start-disk", iso, "There is no Toren OS on the disks", {"keys": ("Booting automatically", start_disk)}),
        ("disk", disks.make("disk", one, good), STARTED,
         {"also": [SETTINGS + "lang=en keymap=us time=-"], "never": [ask, refused]}),
        # Shorter than the installer writes it, as after an edit by hand.
        ("disk-settings", disks.make("disk-settings", one, good, settings=b'lang = "sv"\nkeymap = "se"\ntime = "off"'),
         STARTED, {"also": [SETTINGS + "lang=sv keymap=se time=off"]}),
        ("disk-settings-evil", disks.make("disk-settings-evil", one, good, settings=EVIL_SETTINGS), STARTED,
         {"also": [SETTINGS + "lang=- keymap=- time=-"], "never": ["nosmp=true"]}),
        ("disk-settings-broken", disks.make("disk-settings-broken", one, good, settings=bytes(range(256)) * 9), STARTED,
         {"also": [SETTINGS + "lang=- keymap=- time=-"]}),
        ("disk-settings-missing", disks.make("disk-settings-missing", one, good, settings=False), STARTED,
         {"never": [SETTINGS]}),
        # No Windows is in the computer's own list, so Toren starts after all.
        ("disk-windows", disks.make("disk-windows", one + "\n# windows", good), STARTED,
         {"keys": (ask + ".", "3"), "also": ["3  Windows", "Windows: not found"]}),
        # Slot A is refused, so what starts is slot B: by itself, and chosen by a person.
        ("disk-refused", disks.make("disk-refused", "# TOREN-SLOTS-1 a previous", bad, good), STARTED,
         {"also": ["Toren OS: " + refused, "2 starts in 10 seconds"]}),
        ("disk-chosen", disks.make("disk-chosen", "# TOREN-SLOTS-1 a trial", bad, good), STARTED,
         {"keys": (ask, "2"), "also": ["new version (not tried)"], "never": [refused]}),
        ("disk-no-menu", disks.make("disk-no-menu", "path: boot(4):/evil", bad, good), STARTED,
         {"keys": (ask + ".", "2"), "also": ["cannot be read"], "never": [refused]}),
        ("disk-nothing-signed", disks.make("disk-nothing-signed", "# TOREN-SLOTS-1 b none", good, bad), nothing,
         {"also": [refused]}),
        ("disk-empty-slot", disks.make("disk-empty-slot", "# TOREN-SLOTS-1 b none", good), nothing, {}),
        ("disk-changed-kernel", disks.make("disk-changed-kernel", one, disks.changed),
         "does not match", {}),
    ]
    failed = 0
    with concurrent.futures.ThreadPoolExecutor(max(1, (os.cpu_count() or 2) // 2)) as pool:
        tests = [(name, pool.submit(boot, name, image, wanted, **more)) for name, image, wanted, more in cases]
        for name, test in tests:
            problem = test.result()
            failed += problem is not None
            print(f"{'FAIL' if problem else 'OK':5} secure-boot {name}{': ' + problem if problem else ''}", flush=True)
    for image in [*WORK.glob("*.iso"), *WORK.glob("*.disk"), *WORK.glob("*.img"), *WORK.glob("*.sparse")]:
        image.unlink()
    for folder in WORK.glob("root-*"):
        shutil.rmtree(folder)
    return failed


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    sys.exit(1 if main(*sys.argv[1:]) else 0)
