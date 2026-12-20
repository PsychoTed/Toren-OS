#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Catch literal RGB, RGBA and packed colour values in desktop and toolkit code."""
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
ALLOW = {
    "user/toren-settings/src/lib.rs",  # Day and High Contrast
    "user/toren-settings/src/night.rs",
    "user/gui-control-server/src/trusted_colors.rs",
}
BYTE = r"(?:0x[0-9a-f]{1,2}|[0-9]{1,3})(?:u8)?"
LITERAL = re.compile(
    rf"\[\s*{BYTE}(?:\s*,\s*{BYTE}){{2,3}}\s*,?\s*\]"
    rf"|\[\s*(?:0xff|255)\s*;\s*[34]\s*\]"
    r'|(?:0x|#)(?:[0-9a-f]_?){5}[0-9a-f](?:u32)?\b'
    r'|0x[0-9a-f]{8}(?:u32)?\b'
    r'|(?:rgb|rgba|from_rgba8)\s*\(\s*(?:0x|\d)',
    re.I,
)


def violations():
    for tree in ("gui/src", "user/gui-control-server/src"):
        for path in sorted((ROOT / tree).rglob("*.rs")):
            name = path.relative_to(ROOT).as_posix()
            if name in ALLOW:
                continue
            source = re.sub(r"//[^\n]*", "", path.read_text())
            # Image blending tests use synthetic channel bytes as input and output.
            source = re.sub(r"(?ms)^#\[cfg\(test\)\]\s+mod tests \{.*?^\}",
                            lambda m: "\n" * m.group().count("\n"), source)
            for match in LITERAL.finditer(source):
                line = source.count("\n", 0, match.start()) + 1
                yield f"{name}:{line}: use a palette role instead of {match.group()}"


if __name__ == "__main__":
    errors = list(violations())
    for error in errors:
        print(error, file=sys.stderr)
    sys.exit(bool(errors))
