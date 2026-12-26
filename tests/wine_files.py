#!/usr/bin/env python3
"""Collect what Wine needs to run one small Windows program on Toren.

    wine_files.py <new folder> <Windows program>

The folder becomes `/` for the programs on Toren. It gets the parts of this computer's Wine (the packages
`wine64` and `libwine`) that the program uses, with the libraries that they need, and in `w` Wine's `C:` drive, as small
as it can be. `alone`, for BusyBox, starts the program on Toren and here. `services` does the same with Wine's command prompt and the
programs that Wine starts in the background, and has a drive of its own in `full`, which Wine makes here. Wine is LGPL software and BusyBox GPL
software: the test only runs them, and none of their code is in the repository.
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

PROGRAMS = Path("/usr/lib/wine")
LIBRARIES = Path("/usr/lib/x86_64-linux-gnu")
MODULES = LIBRARIES / "wine"
# The C library opens the first by name when a thread ends, and Wine the others. Without Fontconfig Wine calls a function that
# it does not have. It goes on, but sometimes a program then ends with an error message, on Linux too.
BY_NAME = ["libgcc_s.so.1", "libfreetype.so.6", "libfontconfig.so.1"]
# Without this Fontconfig complains.
FONTS = """<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<fontconfig><cachedir>/var/cache/fontconfig</cachedir></fontconfig>
"""
# Wine's terminal, `conhost.exe`, needs all but the first four.
WINDOWS = """kernel32.dll kernelbase.dll ntdll.dll apisetschema.dll conhost.exe advapi32.dll gdi32.dll msvcrt.dll sechost.dll
    ucrtbase.dll user32.dll win32u.dll zlib1.dll""".split()
RUN = """cd w/drive_c
export WINEPREFIX=${PWD%/*} WINESERVER=/usr/lib/wine/wineserver64 WINEDEBUG=-all
export WINEDLLOVERRIDES=services.exe,explorer.exe,wineboot.exe=
/usr/lib/wine/wine64 'C:\\test.exe'
echo "status $?"
"""
# With its background programs Wine also needs these.
MORE_UNIX = "dnsapi mountmgr nsiproxy winebus wineusb ws2_32".split()
DRIVERS = "hidclass hidparse mountmgr ndis nsiproxy winebus winehid wineusb".split()
MORE_WINDOWS = """actxprxy.dll cmd.exe combase.dll coml2.dll dnsapi.dll explorer.exe find.exe imm32.dll iphlpapi.dll
    ipconfig.exe nsi.dll ntoskrnl.exe ole32.dll oleaut32.dll plugplay.exe propsys.dll reg.exe rpcrt4.dll rpcss.exe services.exe
    setupapi.dll shcore.dll shell32.dll shlwapi.dll start.exe svchost.exe tzres.dll userenv.dll uxtheme.dll wevtsvc.dll
    windowscodecs.dll wineboot.exe winedevice.exe winemenubuilder.exe ws2_32.dll""".split()
SERVICES = """cd full/drive_c
export WINEPREFIX=${PWD%/*} WINESERVER=/usr/lib/wine/wineserver64 WINEDEBUG=-all
export WINEDLLOVERRIDES=mscoree,mshtml=
/usr/lib/wine/wine64 cmd /c 'c:\\test.cmd' one two
echo "status $?"
# It ends when the last Windows program has, and only then writes the registry to its file.
$WINESERVER -w
echo "server $?"
/usr/bin/busybox grep '"Name"="kept"' ../user.reg
"""
# `ipconfig` fails with 1 on a computer without IPv6, such as Toren and some that run the tests.
BATCH = """@echo off
echo first %1 second %2
for %%i in (3 1 2) do echo line %%i>>c:\\list.txt
type c:\\list.txt | find "2"
del c:\\list.txt
if not exist c:\\list.txt echo gone
set /a sum=40+2
echo.
reg add HKCU\\Software\\Toren /v Name /d kept /f
reg query HKCU\\Software\\Toren
ipconfig > nul
if %errorlevel% geq 0 if %errorlevel% leq 1 echo ipconfig ended
exit /b 7
"""


def new_drive(to):
    """A `C:` drive with everything, as Wine makes it at its first start."""
    environment = dict(os.environ, WINEPREFIX=str(to), WINESERVER=str(PROGRAMS / "wineserver64"), WINEDEBUG="-all",
                       WINEDLLOVERRIDES="mscoree,mshtml=")
    environment.pop("DISPLAY", None)
    # Ubuntu's Wine 9.0 crashes when this is set.
    environment.pop("TMPDIR", None)
    subprocess.run([PROGRAMS / "wine64", "wineboot", "--init"], env=environment, check=True, timeout=120)
    subprocess.run([PROGRAMS / "wineserver64", "-w"], env=environment, check=True, timeout=60)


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
                 MODULES / "x86_64-unix/win32u.so", *(MODULES / f"x86_64-unix/{name}.so" for name in MORE_UNIX), *(LIBRARIES / name for name in BY_NAME)]:
        copy(file)
        found = subprocess.run(["ldd", file], stdout=subprocess.PIPE, text=True, check=True).stdout
        for library in re.findall(r"/\S+", found):
            copy(library)
    (folder / "etc/fonts").mkdir(parents=True)
    (folder / "etc/fonts/fonts.conf").write_text(FONTS)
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

    # Wine looks whether it is newer than the drive.
    copy("/usr/share/wine/wine.inf")
    system = "full/drive_c/windows/system32"
    drivers = [f"{name}.sys" for name in DRIVERS]
    for name in MORE_WINDOWS + drivers:
        copy(MODULES / "x86_64-windows" / name)
    with tempfile.TemporaryDirectory() as made:
        made = Path(made) / "wine"
        new_drive(made)
        there = made / "drive_c/windows/system32"
        for name in WINDOWS + MORE_WINDOWS:
            copy(there / name, f"{system}/{name}")
        for name in drivers:
            copy(there / "drivers" / name, f"{system}/drivers/{name}")
        for file in [*there.glob("*.nls"), *(made / "drive_c/windows/inf").iterdir(), *made.glob("*.reg")]:
            copy(file, Path("full") / file.relative_to(made))
        # Among them the one for temporary files, which a pipe of the command prompt uses.
        for path, _, _ in os.walk(made / "drive_c/users"):
            (folder / "full" / Path(path).relative_to(made)).mkdir(parents=True, exist_ok=True)
    (folder / "full/drive_c/test.cmd").write_text(BATCH.replace("\n", "\r\n"), newline="")
    (folder / "full/dosdevices").mkdir()
    os.symlink("../drive_c", folder / "full/dosdevices/c:")
    (folder / "full/.update-timestamp").write_text("disable\n")
    (folder / "services").write_text(SERVICES)


if __name__ == "__main__":
    main()
