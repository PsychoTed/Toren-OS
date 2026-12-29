#!/usr/bin/env python3
"""Collect graphical programs and what they need, for the cases `linux-windows`, `linux-many-windows` and `linux-gtk`.

    window_files.py <new folder> <program>...

The folder becomes `/` for the programs on Toren, with the programs in `bin`, and the libraries of this computer that
they need. Those that draw text (GTK, which is LGPL and only run, and the terminal `foot`)
also get what they read: a font, the keyboard layouts, the types of files, and the language of the C library.
"""
import re
import shutil
import subprocess
import sys
from pathlib import Path


FONT = Path("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")
FONTS = """<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<fontconfig><dir>/usr/share/fonts</dir><cachedir>/tmp/fonts</cachedir></fontconfig>
"""
WITH_TEXT = ["/usr/share/X11/xkb", "/usr/share/mime/mime.cache", "/usr/lib/locale/C.utf8"]


def main():
    folder, *programs = map(Path, sys.argv[1:])
    files = {}
    for program in programs:
        found = shutil.which(program)
        if not found:
            return 1
        files[Path("bin") / program.name] = found
        # It fails for a program without libraries.
        needed = subprocess.run(["ldd", found], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, check=False)
        libraries = re.findall(r"/\S+", needed.stdout)
        files |= {Path(library.lstrip("/")): library for library in libraries}
    if any("libfontconfig" in name.name for name in files):
        given = [FONT, *(path for top in map(Path, WITH_TEXT) for path in [top, *top.rglob("*")])]
        files |= {path.relative_to("/"): path for path in given if path.is_file()}
        (folder / "etc/fonts").mkdir(parents=True)
        (folder / "etc/fonts/fonts.conf").write_text(FONTS)
    for target, source in files.items():
        (folder / target).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, folder / target)
        (folder / target).chmod(0o755)
    return 0


if __name__ == "__main__":
    sys.exit(main())
