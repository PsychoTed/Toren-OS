#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Make a system that UEFI Secure Boot accepts (docs/BOOT.md "Secure Boot").

Every file that `limine.conf` starts or loads gets its BLAKE2b hash in `limine.conf`, the hash of
`limine.conf` goes into Limine, and Limine is signed. So the signature covers all of them.
A signed Limine without that hash would start anything, so this tool never makes one, and it stops
at everything in `limine.conf` that it does not know.

Usage (`make iso` with SECURE_BOOT_KEY does it):
  secure_boot.py iso <iso root> <key.pem> <certificate.pem>
  secure_boot.py slot <folder with boot/ and EFI/> <key.pem> <certificate.pem>
  secure_boot.py program <program.efi> <signed.efi> <key.pem> <certificate.pem>

Needs sbsigntool and mtools.
"""
import hashlib
import pathlib
import subprocess
import sys
import tempfile

# Limine 12.13.0, the version that was read and tested for this. Nothing else gets a signature.
LIMINE_SHA256 = "a5a5aef72101cf90707ffac97c99e55b66a574920d27f789b25f7bf0af319709"
# The place for the hash in Limine (its `CONFIG_B2SUM_SIGNATURE`), then 128 hexadecimal digits.
HASH_PLACE = b"++CONFIG_B2SUM_SIGNATURE++"
NO_HASH = b"0" * 128
GLOBAL_OPTIONS = {"default_entry", "quiet", "timeout"}
# The one program that Limine may start by the protocol `efi`, for which the firmware checks the signature
# (boot/selector). It gets one here.
START_DISK = "EFI/toren/start-disk.efi"
ENTRY_OPTIONS = {"protocol", "path", "kaslr", "randomise_hhdm_base", "cmdline", "module_path"}


def fail(text):
    sys.exit(f"secure_boot: {text}")


def b2sum(data):
    return hashlib.blake2b(data).hexdigest()


def add_hashes(config, root):
    """`limine.conf` with a hash after every path. Stops at anything that is not known to be safe."""
    root = root.resolve()
    hashes = {}
    entry = protocol = None
    kernels = 0
    out = []
    for number, line in enumerate(config.split("\n"), 1):
        text = line.strip()
        where = f"limine.conf line {number}"
        if not text or text.startswith("#"):
            out.append(line)
            continue
        if text.startswith("/"):
            entry, protocol = text, None
            out.append(line)
            continue
        if "${" in text:
            fail(f"{where}: macros are not supported")
        option, colon, value = text.partition(":")
        option, value = option.strip().lower(), value.strip()
        if not colon or option not in (ENTRY_OPTIONS if entry else GLOBAL_OPTIONS):
            fail(f"{where}: not known to be safe under Secure Boot: {text}")
        if option == "protocol":
            protocol = value
            if value not in ("limine", "efi"):
                fail(f"{where}: neither hashes nor signatures are checked: {text}")
        if option in ("path", "module_path"):
            prefix = "boot():/"
            if not value.startswith(prefix) or "#" in value:
                fail(f"{where}: expected {prefix}<file> without a hash: {text}")
            if value not in hashes:
                file = (root / value[len(prefix):]).resolve()
                if not file.is_relative_to(root) or not file.is_file():
                    fail(f"{where}: no such file in the boot folder: {value}")
                hashes[value] = b2sum(file.read_bytes())
            line = f"{line.rstrip()}#{hashes[value]}"
            if option == "path" and (protocol == "efi") != (value == prefix + START_DISK):
                fail(f"{where}: the protocol `efi` is for {START_DISK} and nothing else: {text}")
            kernels += option == "path" and protocol == "limine"
        out.append(line)
    if not kernels:
        fail("limine.conf starts no kernel")
    return "\n".join(out)


def with_config_hash(limine, config):
    """Limine with the hash of its configuration in it."""
    if hashlib.sha256(limine).hexdigest() != LIMINE_SHA256:
        fail("this is not the Limine 12.13.0 that was tested for Secure Boot")
    place = HASH_PLACE + NO_HASH
    if limine.count(HASH_PLACE) != 1 or limine.count(place) != 1:
        fail("no single place for the hash in Limine")
    return limine.replace(place, HASH_PLACE + b2sum(config).encode())


def run(*command):
    done = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if done.returncode:
        fail(f"{command[0]} failed:\n{done.stdout}")


def signed(program, key, certificate):
    """The program with a signature. Never a Limine that would start anything."""
    if HASH_PLACE + NO_HASH in program:
        fail("Limine without the hash of its configuration must not be signed")
    with tempfile.TemporaryDirectory() as work:
        before, after = pathlib.Path(work, "before.efi"), pathlib.Path(work, "after.efi")
        before.write_bytes(program)
        run("sbsign", "--key", key, "--cert", certificate, "--output", after, before)
        run("sbverify", "--cert", certificate, after)
        return after.read_bytes()


def sign_system(root, key, certificate):
    place, limine = root / "boot/limine/limine.conf", root / "EFI/BOOT/BOOTX64.EFI"
    # Limine looks for a configuration beside itself first.
    others = [p for p in root.rglob("*") if p.name.lower() == "limine.conf" and p != place]
    if others:
        fail(f"more than one limine.conf: {others[0]}")
    start_disk = root / START_DISK
    if start_disk.exists():
        start_disk.write_bytes(signed(start_disk.read_bytes(), key, certificate))
    config = add_hashes(place.read_text(), root).encode()
    ready = signed(with_config_hash(limine.read_bytes(), config), key, certificate)
    place.write_bytes(config)
    limine.write_bytes(ready)


def make_cd_image(root):
    """The FAT image that firmware starts from a CD, or from a stick with the ISO on it."""
    image = root / "boot/limine/limine-uefi-cd.bin"
    image.unlink(missing_ok=True)
    run("mformat", "-C", "-i", image, "-f", "2880", "::")
    run("mmd", "-i", image, "::/EFI", "::/EFI/BOOT")
    run("mcopy", "-i", image, root / "EFI/BOOT/BOOTX64.EFI", "::/EFI/BOOT/BOOTX64.EFI")


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["iso", root, key, certificate]:
            sign_system(pathlib.Path(root), key, certificate)
            make_cd_image(pathlib.Path(root))
        case ["slot", root, key, certificate]:
            sign_system(pathlib.Path(root), key, certificate)
        case ["program", program, out, key, certificate]:
            data = pathlib.Path(program).read_bytes()
            pathlib.Path(out).write_bytes(signed(data, key, certificate))
        case _:
            sys.exit(__doc__)
