#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Check the translation rule of ADR-0033 section 6.

1. Every program with an `i18n/en.ftl` has `sv.ftl`, `de.ftl` and `fr.ftl`
   with exactly the same message IDs (English is the source).
2. A string literal passed to `Text::data(` in program code is rejected
   unless its line says why with `// i18n: data`: visible text belongs in
   the Fluent files.

The full syntax of each file is checked when the program builds, by the
toren-i18n reader in its build script. This script only compares IDs.

Usage: check-i18n.py [repository root]   (exit 1 on any problem)
"""
import re
import sys
from pathlib import Path

LANGUAGES = ("en", "sv", "de", "fr")
SKIP = {"target", ".git", "build", "vendor"}
ID = re.compile(r"^([A-Za-z][A-Za-z0-9_-]*)\s*=")
LITERAL = re.compile(r'Text::data\(\s*"')
MACHINE = "# status: machine-translated"


def walk(root):
    for path in root.iterdir():
        if path.name in SKIP:
            continue
        if path.is_dir():
            yield from walk(path)
        else:
            yield path


def ids(path):
    found = []
    for line in path.read_text(encoding="utf-8").splitlines():
        match = ID.match(line)
        if match:
            found.append(match.group(1))
    return found


def main():
    root = Path(sys.argv[1] if len(sys.argv) > 1 else ".").resolve()
    problems = []
    files = list(walk(root))
    sources = [p for p in files if p.name == "en.ftl" and p.parent.name == "i18n"]
    unreviewed = 0
    for source in sorted(sources):
        english = ids(source)
        duplicates = {i for i in english if english.count(i) > 1}
        if duplicates:
            problems.append(f"{source}: duplicate IDs {sorted(duplicates)}")
        for language in LANGUAGES[1:]:
            path = source.with_name(f"{language}.ftl")
            if not path.exists():
                problems.append(f"{path}: missing (every program ships {', '.join(LANGUAGES)})")
                continue
            if path.read_text(encoding="utf-8").startswith(MACHINE):
                unreviewed += 1
            theirs = set(ids(path))
            missing = sorted(set(english) - theirs)
            extra = sorted(theirs - set(english))
            if missing:
                problems.append(f"{path}: missing {missing}")
            if extra:
                problems.append(f"{path}: not in en.ftl {extra}")
    for path in files:
        if path.suffix != ".rs":
            continue
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if LITERAL.search(line) and "// i18n: data" not in line:
                problems.append(
                    f"{path}:{number}: string literal as Text::data; "
                    "put the text in i18n/en.ftl or mark the line `// i18n: data` with a reason")
    for problem in problems:
        print(problem)
    print(f"check-i18n: {len(sources)} programs, {unreviewed} machine-translated files, "
          f"{len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
