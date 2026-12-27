#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Run the per-app CI checks for every app, found by its manifest (ADR-0036).

The apps job (.github/workflows/apps.yml) names no app: it asks this tool.
An app takes part by convention, never by a workflow edit:

- `apps/<id>/app.conf`              the app exists; its release ELF is checked.
- `test-trace` in apps/<id>/Cargo.toml's [features]
                                    the app's trace feature is in the ISO the
                                    QEMU checks boot (APP_FEATURES).
- `test-server` there               in the same ISO: the app asks a server that its
                                    QEMU check runs, not one on the internet.
- `apps/check-<id>.py`              its QEMU check; run as
                                    `python3 apps/check-<id>.py ISO`, exit 0 = pass.

Usage:
  app-ci.py features [ROOT]     print APP_FEATURES for `make iso`
  app-ci.py elf [ROOT]          check-elf.py and size of every release app binary
  app-ci.py qemu ISO [ROOT]     run every apps/check-<id>.py against ISO, two at a time
  app-ci.py list [ROOT]         show each app and what CI runs for it

ROOT is the repository root (default "."). Exit 1 if anything fails.
"""
import concurrent.futures
import pathlib
import re
import subprocess
import sys
import time

TARGET = "x86_64-unknown-none"
# QEMU checks at a time. Each boots its own machine of up to two processors, and a runner has four.
AT_ONCE = 2


def apps(root):
    return sorted(p.parent.name for p in (root / "apps").glob("*/app.conf"))


def has_feature(root, app, feature):
    text = (root / "apps" / app / "Cargo.toml").read_text(encoding="utf-8")
    features = re.search(r"^\[features\]\s*$(.*?)(?=^\[|\Z)", text, re.M | re.S)
    return bool(features and re.search(rf"^\s*{feature}\s*=", features.group(1), re.M))


def qemu_check(root, app):
    path = root / "apps" / f"check-{app}.py"
    return path if path.is_file() else None


def problems(root):
    """Checks without a build: every check-<id>.py belongs to an app."""
    ids = set(apps(root))
    found = []
    for path in sorted((root / "apps").glob("check-*.py")):
        app = path.stem.removeprefix("check-")
        if app not in ids:
            found.append(f"{path.relative_to(root)}: no apps/{app}/app.conf, so CI never runs it")
    return found


def main(argv):
    if not argv or argv[0] not in {"features", "elf", "qemu", "list"}:
        print(__doc__)
        return 2
    command, argv = argv[0], argv[1:]
    iso = None
    if command == "qemu":
        if not argv:
            print("app-ci.py qemu ISO [ROOT]")
            return 2
        iso, argv = argv[0], argv[1:]
    root = pathlib.Path(argv[0] if argv else ".")
    ids = apps(root)
    issues = problems(root)
    if command == "features":
        print(",".join(f"{app}/{feature}" for app in ids for feature in ("test-trace", "test-server")
                       if has_feature(root, app, feature)))
    elif command == "list":
        for app in ids:
            check = qemu_check(root, app)
            print(f"{app}: release ELF; trace {'yes' if has_feature(root, app, 'test-trace') else 'no'}; "
                  f"QEMU check {check.relative_to(root) if check else 'none'}")
    elif command == "elf":
        for app in ids:
            binary = root / "apps/target" / TARGET / "release" / app
            if not binary.is_file():
                issues.append(f"{binary}: missing (build apps/ for {TARGET} --release first)")
                continue
            if subprocess.run([sys.executable, str(root / "user/check-elf.py"), str(binary)]).returncode:
                issues.append(f"{app}: check-elf.py failed")
            print(f"{app}: {binary.stat().st_size} bytes")
    else:
        def run(check):
            start = time.monotonic()
            result = subprocess.run([sys.executable, str(check), iso],
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            return result, time.monotonic() - start

        found = [(app, qemu_check(root, app)) for app in ids]
        with concurrent.futures.ThreadPoolExecutor(AT_ONCE) as pool:
            runs = [(app, check, check and pool.submit(run, check)) for app, check in found]
            for app, check, waiting in runs:
                if check is None:
                    print(f"{app}: no apps/check-{app}.py, no QEMU check")
                    continue
                result, seconds = waiting.result()
                # In one piece, so that two checks never mix in the log.
                print(f"::group::{check.relative_to(root)}", flush=True)
                sys.stdout.buffer.write(result.stdout)
                sys.stdout.buffer.flush()
                print("::endgroup::", flush=True)
                if result.returncode:
                    issues.append(f"{check.relative_to(root)} failed (exit {result.returncode})")
                else:
                    print(f"{app}: QEMU check passed in {seconds:.0f} s", flush=True)
    for issue in issues:
        print(f"FAIL: {issue}")
    return 1 if issues else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
