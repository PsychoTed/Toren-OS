#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Check that the system still fits where it has to (make installer).

The installer (user/installer) writes the system, which is a file of its own beside it (`system.image`). Two limits:

* the kernel starts no program image above IMAGE_MAX (`MAX_IMAGE_PAGES` in kernel/src/process.rs);
* the system has to fit in the image for a system slot (`tools/slot_image.py` chooses between two sizes).

Above a limit the build stops here, instead of making an installer that cannot start. From 90 % it
warns. Usage: system_size.py <system image> <sparse system image> <installer>
"""

import os
import struct
import sys

MIB = 1 << 20
PAGE = 4096
IMAGE_MAX = 128 * MIB
# The first stack and the startup page count too.
BESIDES = MIB
WARN_PERCENT = 90


def loaded(path):
    """Bytes in memory of the PT_LOAD segments of an ELF64 file, in whole pages."""
    with open(path, "rb") as file:
        head = file.read(64)
        if head[:6] != b"\x7fELF\x02\x01":
            sys.exit(f"system_size: {path} is not a little-endian ELF64 file")
        offset = struct.unpack_from("<Q", head, 32)[0]
        size, count = struct.unpack_from("<HH", head, 54)
        file.seek(offset)
        table = file.read(size * count)
    total = 0
    for at in range(0, size * count, size):
        kind, _, _, start, _, _, length = struct.unpack_from("<IIQQQQQ", table, at)
        if kind == 1:
            total += (start + length + PAGE - 1) // PAGE * PAGE - start // PAGE * PAGE
    return total


def check(what, used, limit, advice):
    percent = used * 100 / limit
    print(f"system_size: {what}: {used / MIB:.1f} of {limit / MIB:.0f} MiB ({percent:.0f} %)")
    if used > limit:
        sys.exit(f"system_size: {what} is too large. {advice}")
    if percent >= WARN_PERCENT:
        mark = "::warning::" if os.environ.get("GITHUB_ACTIONS") == "true" else "WARNING: "
        print(f"{mark}{what} is at {percent:.0f} % of its limit. {advice}")


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    image, sparse, installer = sys.argv[1:]
    check(
        "the installer",
        loaded(installer) + BESIDES,
        IMAGE_MAX,
        "Toren could not be installed or updated from a stick: see MAX_IMAGE_PAGES in kernel/src/process.rs.",
    )
    check(
        "the system in its slot",
        os.path.getsize(sparse),
        os.path.getsize(image),
        "Above that, tools/slot_image.py makes it for large slots only, or stops: see docs/INSTALLER.md, \"Two system slots\".",
    )


main()
