#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Check the app registration rule of ADR-0036.

1. Every `apps/<id>/app.conf` belongs to a member `<id>` of the apps/
   workspace, so `make iso` builds the binary the manifest names, and its
   `category`, if set, is a freedesktop main category. (All keys are
   checked again by the compositor's build script.)
2. No app ID appears as a string literal in kernel/src or in the
   compositor (user/gui-control-server/src, apart from the generated
   table's own tests in apps.rs): an app is known only from its manifest.
   SYSTEM_APPS below is the exception.
3. With `--iso-root DIR` (after `make iso`), every boot entry of
   DIR/boot/limine/limine.conf that loads the terminal window (a desktop
   entry) loads every app too, and DIR/boot/user has it.

Usage: check-apps.py [--iso-root DIR] [repository root]   (exit 1 on any problem)
"""
import pathlib
import re
import sys

# freedesktop.org Desktop Menu Specification main categories (ADR-0036).
CATEGORIES = {"AudioVideo", "Development", "Education", "Game", "Graphics", "Network",
              "Office", "Science", "Settings", "System", "Utility"}

# Apps the desktop itself opens by ID: the Settings group of the Apps menu has
# an entry per page of `settings`, and Places opens `files`, the one app that may ask for the home
# folder (ADR-0045). The settings service's and the file service's endpoints have the same names.
SYSTEM_APPS = {"files", "settings"}


def main(argv):
    iso_root = None
    if argv[:1] == ["--iso-root"]:
        iso_root, argv = pathlib.Path(argv[1]), argv[2:]
    root = pathlib.Path(argv[0] if argv else ".")
    problems = []
    ids = sorted(p.parent.name for p in (root / "apps").glob("*/app.conf"))
    if not ids:
        problems.append("apps/: no app.conf found")
    members = re.search(r"members\s*=\s*\[(.*?)\]", (root / "apps/Cargo.toml").read_text(), re.S)
    members = set(re.findall(r'"([^"]+)"', members.group(1))) if members else set()
    for app in ids:
        if app not in members:
            problems.append(f"apps/{app}/app.conf: {app} is not a member of apps/Cargo.toml")
        conf = (root / "apps" / app / "app.conf").read_text(encoding="utf-8")
        category = re.search(r"^\s*category\s*=\s*(\S+)\s*$", conf, re.M)
        if category and category.group(1) not in CATEGORIES:
            problems.append(f"apps/{app}/app.conf: unknown category {category.group(1)!r}; "
                            f"use one of {sorted(CATEGORIES)} or leave it out")
    sources = list((root / "kernel/src").rglob("*.rs"))
    sources += [p for p in (root / "user/gui-control-server/src").rglob("*.rs") if p.name != "apps.rs"]
    for path in sources:
        text = path.read_text(encoding="utf-8")
        for app in ids:
            if app not in SYSTEM_APPS and f'"{app}"' in text:
                problems.append(f'{path.relative_to(root)}: names the app "{app}"; register it with apps/{app}/app.conf only')
    if iso_root is not None:
        conf = (iso_root / "boot/limine/limine.conf").read_text()
        entries = re.split(r"^/", conf, flags=re.M)[1:]
        for entry in entries:
            title = entry.splitlines()[0]
            if "module_path: boot():/boot/user/terminal\n" not in entry:
                continue
            for app in ids:
                if f"module_path: boot():/boot/user/{app}\n" not in entry:
                    problems.append(f"limine.conf entry {title!r} does not load {app}")
        if re.search(r"^    # apps:", conf, re.M):
            problems.append("limine.conf: the `# apps:` line was not expanded")
        for app in ids:
            if not (iso_root / "boot/user" / app).is_file():
                problems.append(f"{iso_root}/boot/user/{app} is missing")
    for problem in problems:
        print(problem)
    if problems:
        return 1
    print(f"apps: {len(ids)} registered by manifest ({', '.join(ids)})")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
