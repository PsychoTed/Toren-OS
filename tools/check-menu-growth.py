#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Run the compositor's tests with extra app manifests installed (GUI-105).

The Apps menu is generated from apps/*/app.conf at build time (ADR-0036),
so every new app makes the menu taller. The compositor's tests must derive
rows and positions from the generated tree, never from today's app count.
This script adds throwaway manifests (`apps/zz-menu-test-<n>/`), runs
the compositor and settings tests for each set, and removes them again,
also when a run fails.

Sets: one Game (the Halo Deal case of GUI-105), a few in mixed categories
and without one, and enough to make the menu taller than a 1080 px screen.

Usage: check-menu-growth.py [repository root]   (exit 1 on any failure)
"""
import os
import pathlib
import shutil
import subprocess
import sys

PREFIX = "zz-menu-test-"
# (count, categories cycled over the apps; None = no category)
SETS = [
    (1, ["Game"]),
    (5, [None, "Game", "Utility", "System", "Settings"]),
    (60, [None, "AudioVideo", "Development", "Game", "Office", "System"]),
]


def write_apps(apps_dir, count, categories):
    made = []
    for n in range(1, count + 1):
        # Exercise all 149 bytes of a six-pin list in the large image.
        app_id = PREFIX + str(n).zfill(24 - len(PREFIX) if count == 60 else 1)
        folder = apps_dir / app_id
        (folder / "i18n").mkdir(parents=True)
        made.append(folder)
        lines = [f"id = {app_id}", "label = menu-test-title"]
        category = categories[(n - 1) % len(categories)]
        if category is not None:
            lines.append(f"category = {category}")
        lines.append("grants = window")
        (folder / "app.conf").write_text("\n".join(lines) + "\n")
        # English only: other languages fall back to it.
        (folder / "i18n" / "en.ftl").write_text(f"menu-test-title = Menu test {n}\n")
    return made


def main(argv):
    root = pathlib.Path(argv[0] if argv else ".").resolve()
    apps_dir = root / "apps"
    stale = sorted(apps_dir.glob(PREFIX + "*"))
    if stale:
        print(f"FAIL: remove leftover {', '.join(map(str, stale))} first")
        return 1
    failed = []
    for count, categories in SETS:
        made = write_apps(apps_dir, count, categories)
        try:
            print(f"== {count} extra app(s): {categories}", flush=True)
            run = subprocess.run(
                ["cargo", "test", "--locked", "--manifest-path",
                 str(root / "user" / "Cargo.toml"), "-p", "gui-control-server",
                 "-p", "toren-settings", "-p", "settings-server"],
                cwd=root,
                env={**os.environ, "TOREN_MENU_TEST_COUNT": str(count)},
            )
            if run.returncode != 0:
                failed.append(count)
        finally:
            for folder in made:
                shutil.rmtree(folder)
    if failed:
        print(f"FAIL: compositor and settings tests broke with {failed} extra app(s)")
        return 1
    print("OK: compositor and settings tests pass with extra app manifests")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
