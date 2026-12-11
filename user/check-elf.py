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
    if not re.search(r"^\s*Type:\s+EXEC\b", header, re.MULTILINE):
        raise ValueError(f"{path}: expected an executable ELF")
    entry = int(re.search(r"Entry point address:\s+(0x[0-9a-f]+)", header).group(1), 16)
    segments = []
    for line in readelf(path, "--program-headers").splitlines():
        fields = line.split()
        if not fields:
            continue
        if fields[0] in {"INTERP", "DYNAMIC"}:
            raise ValueError(f"{path}: dynamic loading segment")
        if fields[0] != "LOAD":
            continue
        start = int(fields[2], 16)
        length = int(fields[5], 16)
        flags = "".join(fields[6:-1])
        if "W" in flags and "E" in flags:
            raise ValueError(f"{path}: writable executable segment")
        segments.append((start, start + length, flags))

    segments.sort()
    if not segments or segments[0][0] != 0x400000:
        raise ValueError(f"{path}: expected a first load address of 0x400000")
    if segments[-1][1] - segments[0][0] > 16 * 1024 * 1024:
        raise ValueError(f"{path}: load image exceeds 16 MiB")
    if not any(start <= entry < end and "E" in flags for start, end, flags in segments):
        raise ValueError(f"{path}: entry does not point into executable memory")
    for (_, end, _), (next_start, _, _) in zip(segments, segments[1:]):
        if (end + 4095) // 4096 > next_start // 4096:
            raise ValueError(f"{path}: load segments overlap on a page boundary")
    if "There are no relocations" not in readelf(path, "--relocs"):
        raise ValueError(f"{path}: image has relocations")
    print(f"{path}: static EXEC at 0x400000, page-separated W^X segments")


for executable in sys.argv[1:]:
    check(pathlib.Path(executable))
