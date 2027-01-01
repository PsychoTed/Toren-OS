#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Lay out the system image for a system slot from a folder (`make esp-image`): a FAT32 file system with everything in it.

There are two sizes of slots (docs/INSTALLER.md, "Two system slots"), and the last MiB of a slot is not for the system. The
image is made for the small one as long as the system fits there, so that every disk can have it. A system that is too large
for that gets an image for the large one. A disk with small slots then refuses it before anything is written.

Usage: slot_image.py <folder> <image> [--large]     --large: as if it did not fit, to try that
"""
import os
import pathlib
import subprocess
import sys

MIB = 1 << 20
SECTOR = 512
SMALL, LARGE = 109 * MIB, 255 * MIB
CLUSTER = 2 * SECTOR
RESERVED = 32 * SECTOR
# For a folder's own list of names: long ones take up to 20 entries of 32 bytes each.
NAME = 21 * 32


def whole(size, unit):
    return -(-size // unit) * unit


def needed(folder):
    """The most bytes that the files and the lists of their names take in clusters."""
    total = 0
    for at in [folder, *folder.rglob("*")]:
        if at.is_dir():
            total += whole(len(list(at.iterdir())) * NAME + 64, CLUSTER)
        else:
            total += whole(at.stat().st_size, CLUSTER)
    return total


def room(image):
    """What an image of this size has for files: two FATs with 4 bytes for each cluster come off."""
    return image - RESERVED - 2 * whole(image // CLUSTER * 4 + 8, SECTOR)


def main(folder, image, large=False):
    size = needed(folder)
    image_size = LARGE if large or size > room(SMALL) else SMALL
    limit = room(image_size)
    print(f"slot_image: the system: {size / MIB:.1f} MiB, for a slot of {image_size // MIB + 1} MiB")
    if size > limit:
        sys.exit(f"slot_image: a system slot has room for {limit / MIB:.1f} MiB. See docs/INSTALLER.md, \"Two system slots\".")
    if image_size == LARGE:
        mark = "::warning::" if os.environ.get("GITHUB_ACTIONS") == "true" else "WARNING: "
        print(f"{mark}This system is for large slots only: a disk from before the slots cannot be updated to it any more.")
    image.unlink(missing_ok=True)

    def run(*command):
        subprocess.run([str(part) for part in command], check=True)

    run("mformat", "-C", "-i", image, "-T", image_size // SECTOR, "-h", 64, "-s", 32, "-c", CLUSTER // SECTOR, "-F", "-v", "TOREN-SYS", "::")
    run("mcopy", "-s", "-i", image, *sorted(folder.iterdir()), "::/")


if __name__ == "__main__":
    arguments = sys.argv[1:]
    large = "--large" in arguments
    if large:
        arguments.remove("--large")
    if len(arguments) != 2:
        sys.exit(__doc__)
    main(pathlib.Path(arguments[0]), pathlib.Path(arguments[1]), large)
