#!/usr/bin/env python3
"""The kernel must not use x87, MMX, SSE or AVX registers (DOS-233).

While kernel code runs, those registers hold a user program's values, and nothing saves them before
the kernel starts. An instruction that uses one, for example from a dependency that picks a SIMD
version at run time, would corrupt the program or leak its data. The target is soft-float, but
`#[target_feature]` and inline assembly get past that, so check the finished kernel.

Usage: check-kernel-simd.py KERNEL_ELF...
"""

import re
import subprocess
import sys

REGISTER = re.compile(r"%(?:[xyz]mm\d+|mm[0-7]|st(?:\(\d\))?|k[0-7])\b")
# x87 without a register operand (loads, stores, control) and whole-state instructions.
MNEMONIC = re.compile(r"^(?:f[a-z0-9]+|emms|(?:v?ld|v?st)mxcsr|vzero\w+|xsave\w*|xrstor\w*)$")
# Whole-state moves in arch::fpu: the thread switch itself.
ALLOWED = {"fninit", "fxsave64", "fxrstor64", "xsave64", "xsaveopt64", "xrstor64"}
# Self-tests only: it checks that a guest leaves these registers alone.
TEST = "kernel::virtual_guest::tests::run_once"


def uses(disassembly):
    """The instructions that touch the registers, and how many instructions there were."""
    found, total, function = [], 0, "?"
    for line in disassembly.splitlines():
        if line.endswith(">:"):
            function = line.split("<", 1)[1][:-2]
            continue
        parts = line.split("\t")
        if len(parts) < 2 or not parts[1].strip():
            continue
        total += 1
        text = parts[1].split("#")[0].strip()
        words = [w for w in text.split() if w not in ("rep", "repz", "repnz", "lock", "data16", "rex.W")]
        if words and words[0] not in ALLOWED and function != TEST and (REGISTER.search(text) or MNEMONIC.match(words[0])):
            found.append(f"{function}: {text}")
    return found, total


def self_test():
    assert uses(f"0 <{TEST}>:\n 1:\tfldz\n") == ([], 1)
    sample = "0 <f>:\n 1:\tmovaps %xmm0,(%rax)\n 2:\tfldcw (%rsp)\n 3:\tfxsave64 (%rax)\n 4:\tmov %rax,%rbx\n"
    assert uses(sample) == (["f: movaps %xmm0,(%rax)", "f: fldcw (%rsp)"], 4)


def main():
    self_test()
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    failed = False
    for path in sys.argv[1:]:
        out = subprocess.run(["objdump", "-d", "-C", "--no-show-raw-insn", path], check=True, capture_output=True, text=True)
        found, total = uses(out.stdout)
        if total < 10_000:
            sys.exit(f"{path}: only {total} instructions disassembled")
        for use in found[:20]:
            print(f"FAIL: {path}: {use}")
        print(f"{path}: {total} instructions, {len(found)} use x87/SIMD registers")
        failed |= bool(found)
    sys.exit(failed)


if __name__ == "__main__":
    main()
