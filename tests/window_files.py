#!/usr/bin/env python3
"""Collect `weston-simple-shm` and what it needs, and a test program, for the case `linux-windows`.

    window_files.py <new folder> <program>...

The folder becomes `/` for the programs on Toren, with the programs in `bin`. `weston-simple-shm` is this computer's
(package `weston`, MIT), with the libraries that it needs.
"""
import re
import shutil
import subprocess
import sys
from pathlib import Path


def main():
    folder, *programs = map(Path, sys.argv[1:])
    weston = shutil.which("weston-simple-shm")
    if not weston:
        return 1
    needed = subprocess.run(["ldd", weston], stdout=subprocess.PIPE, text=True, check=True).stdout
    files = {Path("bin") / Path(program).name: program for program in [weston, *programs]}
    files |= {Path(library.lstrip("/")): library for library in re.findall(r"/\S+", needed)}
    for target, source in files.items():
        (folder / target).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, folder / target)
        (folder / target).chmod(0o755)
    return 0


if __name__ == "__main__":
    sys.exit(main())
