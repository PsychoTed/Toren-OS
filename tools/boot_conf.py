#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Write `toren/boot.conf` (ADR-0028 section 1, the boot tier): the settings
needed before the disk is unlocked, in the strict TOML subset, padded to a
fixed size so the installer can rewrite it in place without a FAT writer
(user/installer/src/image.rs).

Usage: boot_conf.py <output> [lang] [keymap]
"""
import sys

SIZE = 512


def render(lang="en", keymap="us"):
    text = (
        "# Toren OS boot settings (ADR-0028): read before the disk is unlocked.\n"
        "# Not secret and not encrypted. Written by the installer.\n"
        "schema = 1\n"
        f'lang = "{lang}"\n'
        f'keymap = "{keymap}"\n'
    ).encode()
    if len(text) > SIZE:
        sys.exit("boot_conf: text too long")
    return text + b"\n" * (SIZE - len(text))


if __name__ == "__main__":
    if not 2 <= len(sys.argv) <= 4:
        sys.exit(__doc__)
    open(sys.argv[1], "wb").write(render(*sys.argv[2:]))
