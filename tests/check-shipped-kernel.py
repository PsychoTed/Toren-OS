#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""No test code in a kernel that people get (docs/TESTING.md, "Three kernels").

    check-shipped-kernel.py KERNEL [--cases KERNEL_WITH_THEM]
    check-shipped-kernel.py --hwtest KERNEL

The first form is for the kernel of `make iso`: no self-tests, none of the cases that type into the
shell and use disks (cargo feature `test-cases`), and no more test code of any other kind than the
boot, crash and driver VM cases need. `--cases`: the same rules must find the test code in the kernel
that has it, or they have stopped working. `--hwtest` is for the kernel of the hardware test, which
has the self-tests on purpose, but not the cases.
"""
import re
import subprocess
import sys

CASES = re.compile(r"\bkernel::test::cases::")
TESTS = re.compile(r"\bkernel::(?:usertest|testhook|test::cases)::|::test_\w+|::tests::")
# What is left of the test mode in the shipped kernel. Measured when the cases left it: 9 KiB.
MODE = re.compile(r"\bkernel::(?:test|selftest)::")
MODE_LIMIT = 12 * 1024


def symbols(kernel):
    out = subprocess.run(["nm", "-C", "-S", kernel], check=True, capture_output=True, text=True).stdout
    found = []
    for line in out.splitlines():
        parts = line.split(None, 3)
        if len(parts) == 4:
            found.append((int(parts[1], 16), parts[3]))
    if len(found) < 1000:
        sys.exit(f"{kernel}: only {len(found)} symbols, so nothing can be said about it")
    return found


def matching(kernel, rule):
    return [(size, name) for size, name in symbols(kernel) if rule.search(name)]


def refuse(kernel, found, what):
    if found:
        listed = "\n".join(f"  {size:6} bytes  {name}" for size, name in sorted(found, reverse=True)[:20])
        sys.exit(f"{kernel}: {what}:\n{listed}")


def main(args):
    if args[:1] == ["--hwtest"] and len(args) == 2:
        refuse(args[1], matching(args[1], CASES), "built with `test-cases`, which no published image may have")
        return
    if len(args) != 1 and not (len(args) == 3 and args[1] == "--cases"):
        sys.exit(__doc__)
    kernel = args[0]
    refuse(kernel, matching(kernel, TESTS), "test code in the kernel that ships")
    mode = matching(kernel, MODE)
    size = sum(size for size, _ in mode)
    if size > MODE_LIMIT:
        refuse(kernel, mode, f"{size} bytes of test mode in the kernel that ships, at most {MODE_LIMIT}. "
                             "A new case belongs in kernel/src/test/cases.rs")
    if len(args) == 3 and not (matching(args[2], CASES) and sum(s for s, _ in matching(args[2], MODE)) > MODE_LIMIT):
        sys.exit(f"{args[2]}: this check does not find the test cases in the kernel that has them")
    print(f"{kernel}: no test cases, {size} bytes of test mode (at most {MODE_LIMIT})")


if __name__ == "__main__":
    main(sys.argv[1:])
