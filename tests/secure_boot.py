#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Start Toren in QEMU with Secure Boot on (docs/BOOT.md "Secure Boot").

Usage: secure_boot.py <iso root of `make iso`> <the unsigned ISO>   (`make test-secure-boot`)

The keys are made here, for this run only, and thrown away with the work folder. The firmware
(OVMF) trusts one of them and nothing else. Then:
  * an ISO signed with it starts Toren, and still starts through BIOS,
  * an unsigned ISO and one signed with another key are refused by the firmware,
  * with one byte changed in the kernel, in a program or in limine.conf, Limine refuses.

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

CODE = os.environ.get("OVMF_SECURE", "/usr/share/OVMF/OVMF_CODE_4M.secboot.fd")
VARS = os.environ.get("OVMF_VARS", "/usr/share/OVMF/OVMF_VARS_4M.fd")
TIMEOUT = int(os.environ.get("TEST_TIMEOUT", "120"))
WORK = pathlib.Path("build/test-secure-boot")
OWNER = "7e57ab1e-0000-4000-8000-000000000000"
STARTED = "toren:/>"  # The shell's prompt: kernel and programs are there.
# Every character has its own place on the screen in what Limine and the firmware write.
CONTROL = re.compile(r"\x1b\[[0-9;?=]*[A-Za-z]")
REFUSED = "Access Denied"


def run(*command):
    done = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if done.returncode:
        sys.exit(f"{' '.join(map(str, command))}\n{done.stdout}")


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


def boot(name, iso, wanted, bios=False):
    """Start it until `wanted` is on the serial port. Returns what went wrong, or None."""
    variables, log = WORK / f"{name}.vars", WORK / f"{name}.log"
    shutil.copyfile(WORK / "trusted.vars", variables)
    firmware = [] if bios else [
        "-global", "driver=cfi.pflash01,property=secure,value=on",
        "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={CODE}",
        "-drive", f"if=pflash,format=raw,unit=1,file={variables}"]
    # No display: what Limine says then comes on the serial port, through the firmware.
    qemu = subprocess.Popen(
        ["qemu-system-x86_64", "-M", "q35,smm=on", "-cpu", "max", "-smp", "2", "-m", "1G",
         *firmware, "-cdrom", iso, "-vga", "none", "-display", "none", "-monitor", "none", "-net", "none",
         "-no-reboot", "-serial", f"file:{log}"],
        stdin=subprocess.DEVNULL)
    try:
        end = time.monotonic() + TIMEOUT
        while True:
            ended = qemu.poll() is not None or time.monotonic() > end
            text = CONTROL.sub("", log.read_text(errors="replace")) if log.exists() else ""
            started = STARTED in text
            if wanted in text and (wanted == STARTED or not started):
                return None
            if started:
                return "Toren started"
            if ended:
                return f"no {wanted!r}, see {log}"
            time.sleep(0.3)
    finally:
        qemu.kill()
        qemu.wait()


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
    failed = 0
    with concurrent.futures.ThreadPoolExecutor(max(1, (os.cpu_count() or 2) // 2)) as pool:
        tests = [(name, pool.submit(boot, name, image, wanted, name == "signed-bios")) for name, image, wanted in cases]
        for name, test in tests:
            problem = test.result()
            failed += problem is not None
            print(f"{'FAIL' if problem else 'OK':5} secure-boot {name}{': ' + problem if problem else ''}", flush=True)
    for image in WORK.glob("*.iso"):
        image.unlink()
    for folder in WORK.glob("root-*"):
        shutil.rmtree(folder)
    return failed


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    sys.exit(1 if main(*sys.argv[1:]) else 0)
