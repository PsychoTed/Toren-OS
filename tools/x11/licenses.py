#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""licenses.py SOURCES OUT: the licenses of what is in Xwayland and xwayland-satellite, as one text file.

The libraries inside Xwayland by their own files, and every crate that the satellite can be linked with. Ends with an error if a
crate has no license text of its own and names no license whose text is known here.
"""
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
FILE = re.compile(r"(licen[sc]e|copying|copyright|notice|unlicense|ofl)", re.IGNORECASE)
HEAD = """The X server that Toren gives to apps for X11: Xwayland and xwayland-satellite. Both are programs of their own and not part of Toren.
Their source, unchanged, and the scripts that build them are published with them as `x11-sources.tar`, on
https://github.com/PsychoTed/Toren-OS/releases. What each part is under is below, with the texts after it.

"""


def crates(manifest):
    """Every crate that ends up in the program, not what only builds or tests it."""
    command = ["cargo", "metadata", "--locked", "--format-version=1", "--no-default-features",
               "--filter-platform=x86_64-unknown-linux-gnu", "--manifest-path", str(manifest)]
    data = json.loads(subprocess.run(command, check=True, capture_output=True).stdout)
    packages = {package["id"]: package for package in data["packages"]}
    nodes = {node["id"]: node for node in data["resolve"]["nodes"]}
    todo, seen = [data["resolve"]["root"]], set()
    while todo:
        crate = todo.pop()
        if crate not in seen:
            seen.add(crate)
            todo += [dep["pkg"] for dep in nodes[crate]["deps"] if any(kind["kind"] is None for kind in dep["dep_kinds"])]
    return sorted((packages[crate] for crate in seen), key=lambda package: (package["name"], package["version"]))


def main():
    sources, out = Path(sys.argv[1]), sys.argv[2]
    parts = [
        ("Xwayland", "MIT and others of X.Org", [sources / "xwayland/COPYING"]),
        ("xwayland-satellite", "MPL-2.0", [sources / "satellite/LICENSE"]),
        ("Open Sans, in xwayland-satellite, Copyright 2020 The Open Sans Project Authors (https://github.com/googlefonts/opensans)", "OFL-1.1",
         [ROOT / "assets/fonts/OFL.txt"]),
    ]
    for name in ("libfontenc", "libxfont", "libxcvt", "wayland", "xtrans"):
        parts.append((f"{name}, in Xwayland", "MIT and others of X.Org", [sources / name / "COPYING"]))
    parts.append(("xorgproto, in Xwayland", "MIT and others of X.Org", sorted((sources / "xorgproto").glob("COPYING-*"))))
    rust = Path(subprocess.run(["rustc", "--print", "sysroot"], check=True, capture_output=True, text=True).stdout.strip()) / "share/doc/rust"
    parts.append(("Rust's standard library", "MIT OR Apache-2.0", [rust / "licenses/MIT.txt", rust / "licenses/Apache-2.0.txt"]))
    missing = []
    for package in crates(sources / "satellite/Cargo.toml"):
        if package["source"] is None:
            continue  # The satellite's own.
        name, license = f"{package['name']} {package['version']}", package["license"] or ""
        texts = sorted(path for path in Path(package["manifest_path"]).parent.iterdir() if path.is_file() and FILE.match(path.name))
        if not texts and "Apache-2.0" in re.split(r"\s+OR\s+|/", license.strip("()")):
            texts = [ROOT / "LICENSE-APACHE"]
        if not texts or not license:
            missing.append(f"{name} ({license or 'names no license'})")
        parts.append((name, license, texts))
    if missing:
        sys.exit("licenses.py: no license text for " + ", ".join(missing))
    users = {}
    for name, _, texts in parts:
        for text in texts:
            lines = text.read_text(encoding="utf-8", errors="replace").strip().splitlines()
            users.setdefault("\n".join(line.rstrip() for line in lines), []).append(name)
    with open(out, "w", encoding="utf-8", newline="\n") as file:
        file.write(HEAD)
        file.writelines(f"{name}: {license}\n" for name, license, _ in parts)
        for text, names in users.items():
            file.write(f"\n\n======== {'; '.join(dict.fromkeys(names))} ========\n\n{text}\n")


main()
