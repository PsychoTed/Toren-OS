#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""licenses.py OUT LIMINE_DIR CARGO_TOML...: the licenses of what is in Toren's own programs on an ISO, as one text file.

Toren, Limine, the fonts, Rust's standard library, and every crate that the programs of those manifests can be linked with
(THIRD_PARTY_NOTICES.md says what each is for; Cargo also names a few that no program turned on). A text that several share is there once. The driver VM's guest and the
Linux apps have files of their own. Ends with an error if a crate names no license, or if its license is one that
has to be shown and is nowhere to be found.
"""
import html
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FILE = re.compile(r"(licen[sc]e|copying|copyright|notice|unlicense|ofl)", re.IGNORECASE)
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit
persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE
WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
"""


def crates(manifest):
    """Every crate of a workspace that ends up in its programs, not what only builds or tests them."""
    command = ["cargo", "metadata", "--locked", "--format-version=1", "--filter-platform=x86_64-unknown-none",
               "--manifest-path", manifest]
    data = json.loads(subprocess.run(command, check=True, capture_output=True).stdout)
    packages = {package["id"]: package for package in data["packages"]}
    nodes = {node["id"]: node for node in data["resolve"]["nodes"]}
    todo, seen = list(data["workspace_members"]), set()
    while todo:
        crate = todo.pop()
        if crate in seen:
            continue
        seen.add(crate)
        todo += [dep["pkg"] for dep in nodes[crate]["deps"] if any(kind["kind"] is None for kind in dep["dep_kinds"])]
    return [packages[crate] for crate in seen]


def files(folder):
    found = [path for path in folder.iterdir() if FILE.match(path.name)]
    found += [inner for path in found if path.is_dir() for inner in path.iterdir()]
    return sorted(path for path in found if path.is_file() and path.suffix not in (".rs", ".toml", ".html"))


def main():
    out, limine, *manifests = sys.argv[1:]
    sysroot = Path(subprocess.run(["rustc", "--print", "sysroot"], check=True, capture_output=True, text=True).stdout.strip())
    parts = {}  # name: (license, texts)
    parts["Toren OS"] = ("MIT OR Apache-2.0", [ROOT / "LICENSE-MIT", ROOT / "LICENSE-APACHE"])
    parts["Limine (the bootloader)"] = ("BSD-2-Clause", files(Path(limine)))
    parts["Noto Sans and Noto Sans Mono (the fonts)"] = ("OFL-1.1", [ROOT / "assets/fonts/OFL.txt"])
    rust = sysroot / "share/doc/rust"
    page = html.unescape(re.sub(r"<[^>]*>", "", (rust / "COPYRIGHT-library.html").read_text(encoding="utf-8")))
    parts["Rust's standard library"] = ("MIT OR Apache-2.0", [re.sub(r"\n\s*\n+", "\n\n", page), rust / "licenses/MIT.txt"])
    missing = []
    for manifest in manifests:
        for package in crates(manifest):
            if package["source"] is None and "third_party" not in package["manifest_path"]:
                continue  # Toren's own.
            name = f"{package['name']} {package['version']}"
            license = package["license"] or ""
            texts = files(Path(package["manifest_path"]).parent)
            if not texts:
                choices = re.split(r"\s+OR\s+|/", license.strip("()"))
                if "Apache-2.0" in choices:
                    texts = [ROOT / "LICENSE-APACHE"]
                elif "MIT" in choices:
                    who = ", ".join(package["authors"]) or f"the authors of {package['name']}"
                    texts = [f"Copyright (c) {who}\n\n{MIT}"]
                else:
                    missing.append(f"{name} ({license or 'names no license'})")
            parts[name] = (license, texts)
    for name, (_, texts) in parts.items():
        if not texts or not all(isinstance(text, str) or text.is_file() for text in texts):
            missing.append(name)
    if missing:
        sys.exit("licenses.py: no license text for " + ", ".join(sorted(set(missing))))
    users = {}
    for name, (_, texts) in parts.items():
        for text in texts:
            content = text if isinstance(text, str) else text.read_text(encoding="utf-8", errors="replace")
            users.setdefault("\n".join(line.rstrip() for line in content.strip().splitlines()), []).append(name)
    order = {name: number for number, name in enumerate(parts)}
    with open(out, "w", encoding="utf-8", newline="\n") as file:
        file.write("The licenses of Toren OS and of what its programs are made with. What each part is for:\n"
                   "https://github.com/PsychoTed/Toren-OS/blob/main/THIRD_PARTY_NOTICES.md\n\n")
        for name in sorted(parts, key=lambda name: (order[name] > 3, order[name] if order[name] <= 3 else 0, name.lower())):
            file.write(f"{name}: {parts[name][0]}\n")
        for text, names in users.items():
            file.write(f"\n\n======== {', '.join(sorted(set(names), key=str.lower))} ========\n\n{text}\n")
    print(f"licenses.py: {len(parts)} parts, {len(users)} texts, {Path(out).stat().st_size // 1024} KiB")


main()
