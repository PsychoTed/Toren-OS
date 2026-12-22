#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

import os
import pathlib
import re
import subprocess
import sys


def readelf(path, option):
    # The checker matches stable English field names and status text.
    return subprocess.check_output(
        ["readelf", option, "--wide", path],
        text=True,
        env={**os.environ, "LC_ALL": "C"},
    )


def check(path):
    header = readelf(path, "--file-header")
    if not re.search(r"^\s*Type:\s+DYN\b", header, re.MULTILINE):
        raise ValueError(f"{path}: expected a position-independent executable")
    entry = int(re.search(r"Entry point address:\s+(0x[0-9a-f]+)", header).group(1), 16)
    segments = []
    relro = None
    for line in readelf(path, "--program-headers").splitlines():
        fields = line.split()
        if not fields:
            continue
        if fields[0] == "INTERP":
            raise ValueError(f"{path}: wants a dynamic linker")
        if fields[0] == "GNU_RELRO":
            relro = (int(fields[2], 16), int(fields[2], 16) + int(fields[5], 16))
        if fields[0] != "LOAD":
            continue
        start = int(fields[2], 16)
        length = int(fields[5], 16)
        flags = "".join(fields[6:-1])
        if "W" in flags and "E" in flags:
            raise ValueError(f"{path}: writable executable segment")
        segments.append((start, start + length, flags))

    segments.sort()
    if not segments or segments[0][0] != 0:
        raise ValueError(f"{path}: expected to be linked at 0")
    if segments[-1][1] - segments[0][0] > 16 * 1024 * 1024:
        raise ValueError(f"{path}: load image exceeds 16 MiB")
    if not any(start <= entry < end and "E" in flags for start, end, flags in segments):
        raise ValueError(f"{path}: entry does not point into executable memory")
    for (_, end, _), (next_start, _, _) in zip(segments, segments[1:]):
        if (end + 4095) // 4096 > next_start // 4096:
            raise ValueError(f"{path}: load segments overlap on a page boundary")
    # libtoren::relocate applies one DT_RELA table of relative relocations and nothing else.
    # The aarch64 libraries keep pointers in .rodata, which user/aarch64.ld moves to the relocated
    # tables. The linker still marks the file with TEXTREL, although no read-only memory is written:
    # the loop below checks every relocation.
    arm = re.search(r"^\s*Machine:\s+AArch64\b", header, re.MULTILINE)
    relative = "R_AARCH64_RELATIVE" if arm else "R_X86_64_RELATIVE"
    for tag in re.findall(r"^\s*0x[0-9a-f]+\s+\((\w+)\)", readelf(path, "--dynamic"), re.MULTILINE):
        if tag == "TEXTREL" and arm:
            continue
        if tag in {"NEEDED", "TEXTREL", "JMPREL", "REL", "RELR"} or tag.startswith("ANDROID"):
            raise ValueError(f"{path}: {tag} in the dynamic section")
    relocations = 0
    relocated = []
    for line in readelf(path, "--relocs").splitlines():
        entry = re.match(r"([0-9a-f]{16})\s+[0-9a-f]{16}\s+(\S+)", line)
        if not entry:
            continue
        if entry[2] != relative:
            raise ValueError(f"{path}: relocation {entry[2]}")
        target = int(entry[1], 16)
        if not any(start <= target and target + 8 <= end and "W" in flags for start, end, flags in segments):
            raise ValueError(f"{path}: relocation of read-only memory at {target:#x}")
        relocations += 1
        relocated.append(target)
    # libtoren::relocate then makes the pages of PT_GNU_RELRO read-only: whole pages that no other
    # writable data shares.
    if relro is None or relro[1] % 4096 != 0:
        raise ValueError(f"{path}: no page-aligned GNU_RELRO")
    for start, end, flags in segments:
        inside = relro[0] <= start and end <= relro[1]
        if not inside and start < relro[1] and end > relro[0] // 4096 * 4096:
            raise ValueError(f"{path}: GNU_RELRO shares a page with other data")
    if not any(relro[0] <= target < relro[1] for target in relocated):
        raise ValueError(f"{path}: no relocated table in GNU_RELRO")
    print(f"{path}: static PIE, {relocations} relocations, page-separated W^X segments")


for executable in sys.argv[1:]:
    check(pathlib.Path(executable))
