#!/usr/bin/env python3
"""Collect what Wine needs to run one small Windows program on Toren.

    wine_files.py <new folder> <Windows program>

The folder becomes `/` for the programs on Toren. It gets the parts of this computer's Wine (the packages
`wine64` and `libwine`) that the program uses, with the libraries that they need, and in `w` Wine's `C:` drive, as small
as it can be. `alone`, for BusyBox, starts the program on Toren and here. Wine is LGPL software and BusyBox GPL
software: the test only runs them, and none of their code is in the repository.
"""
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

PROGRAMS = Path("/usr/lib/wine")
LIBRARIES = Path("/usr/lib/x86_64-linux-gnu")
MODULES = LIBRARIES / "wine"
# The C library opens the first by name when a thread ends, and Wine the second.
BY_NAME = ["libgcc_s.so.1", "libfreetype.so.6"]
# Wine's terminal, `conhost.exe`, needs all but the first four.
WINDOWS = """kernel32.dll kernelbase.dll ntdll.dll apisetschema.dll conhost.exe advapi32.dll gdi32.dll msvcrt.dll sechost.dll
    ucrtbase.dll user32.dll win32u.dll zlib1.dll""".split()
RUN = """cd w/drive_c
export WINEPREFIX=${PWD%/*} WINESERVER=/usr/lib/wine/wineserver64 WINEDEBUG=-all
export WINEDLLOVERRIDES=services.exe,explorer.exe,wineboot.exe=
/usr/lib/wine/wine64 'C:\\test.exe'
echo "status $?"
"""


def main():
    folder, program = map(Path, sys.argv[1:])
    folder.mkdir()

    def copy(source, target=None):
        target = folder / str(target or source).lstrip("/")
        if not target.exists():
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
            target.chmod(0o755)

    for file in [PROGRAMS / "wine64", PROGRAMS / "wineserver64", MODULES / "x86_64-unix/ntdll.so",
                 MODULES / "x86_64-unix/win32u.so", *(LIBRARIES / name for name in BY_NAME)]:
        copy(file)
        found = subprocess.run(["ldd", file], stdout=subprocess.PIPE, text=True, check=True).stdout
        for library in re.findall(r"/\S+", found):
            copy(library)
    copy("/usr/bin/busybox")
    for file in Path("/usr/share/wine/nls").iterdir():
        copy(file)

    system = "w/drive_c/windows/system32"
    for name in WINDOWS:
        copy(MODULES / "x86_64-windows" / name)
        copy(MODULES / "x86_64-windows" / name, f"{system}/{name}")
    copy(program, "w/drive_c/test.exe")
    (folder / "w/dosdevices").mkdir()
    os.symlink("../drive_c", folder / "w/dosdevices/c:")
    # Keeps Wine from filling the drive with everything it has.
    (folder / "w/.update-timestamp").write_text("disable\n")
    (folder / "alone").write_text(RUN)


if __name__ == "__main__":
    main()
