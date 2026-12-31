#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""How deep the kernel that ships can go on a thread's stack (docs/TESTING.md, "Kernel stack").

    check-kernel-stack.py KERNEL [--show]

A kernel thread has 16 KiB (`sched::STACK_PAGES`), and what a function needs depends on what the
compiler inlines into it, so a harmless change elsewhere can use it up. This adds up the stack frames
along the deepest chain of calls from a system call, and from the code a kernel thread starts with
(the closures given to `sched::spawn`), in the finished x86-64 kernel.

It is an estimate from the machine code. It does not see calls through pointers, and it leaves out
what NOT_COUNTED names. So LIMIT is below the size of the stack: the rest is for an interrupt and
for what is not seen. `--show` prints the chain.
"""
import re
import subprocess
import sys

STACK = 4 * 4096
LIMIT = 13 * 1024 + 512
SYSCALL = "kernel::syscall::dispatch"
# A closure that is called through its vtable: among them, all that a kernel thread runs.
THREAD = re.compile(r"^<kernel::.*\{closure#\d+\} as core::ops::function::FnOnce<\(\)>>::call_once::\{shim")
# The kernel stops there, or it has happened at boot, on a larger stack (`entropy::init`).
NOT_COUNTED = re.compile(r"panic|_fail(?:ed)?\b|^kernel::entropy::first_state$")
PROLOGUE = 60  # Instructions within which a function has set up its frame.


def read(kernel):
    """(address -> name, address -> bytes on the stack, address -> addresses it calls or jumps to)"""
    out = subprocess.run(["objdump", "-d", "-C", "--no-show-raw-insn", kernel], check=True, capture_output=True, text=True).stdout
    names, frames, calls = {}, {}, {}
    at, count, probed = None, 0, False
    for line in out.splitlines():
        if start := re.match(r"([0-9a-f]+) <(.*)>:$", line):
            at, count, probed = start[1], 0, False
            names[at], frames[at], calls[at] = start[2], 8, set()  # 8: the return address.
            continue
        if at is None:
            continue
        count += 1
        if to := re.search(r"\t(?:call|j\w+) +([0-9a-f]{16})\b", line):
            calls[at].add(to[1])
        if count > PROLOGUE:
            continue
        if "\tpush " in line:
            frames[at] += 8
        elif probe := re.search(r"\tlea +-0x([0-9a-f]+)\(%rsp\),%r11", line):
            # A large frame, touched page by page in a loop that moves %rsp down to %r11.
            frames[at] += int(probe[1], 16)
            probed = True
        elif sub := re.search(r"\tsub +\$0x([0-9a-f]+),%rsp", line):
            if not (probed and sub[1] == "1000"):
                frames[at] += int(sub[1], 16)
    return names, frames, calls


def groups(calls):
    """The functions, each with those that it can come back to through its own calls (Tarjan's algorithm). What a group calls
    comes before it."""
    order, low, waiting, on, found = {}, {}, [], set(), []

    def visit(at):
        order[at] = low[at] = len(order)
        waiting.append(at)
        on.add(at)
        for to in calls[at]:
            if to not in order:
                visit(to)
                low[at] = min(low[at], low[to])
            elif to in on:
                low[at] = min(low[at], order[to])
        if low[at] == order[at]:
            first = waiting.index(at)
            found.append(waiting[first:])
            on.difference_update(waiting[first:])
            del waiting[first:]

    for at in calls:
        if at not in order:
            visit(at)
    return found


def deepest(frames, calls):
    """address -> (bytes, chain) of the deepest chain of calls that begins there and has no function twice."""
    known = {}
    for group in groups(calls):
        inside = set(group)
        # What each needs with everything below that is not in the group.
        ends = {}
        for at in group:
            size, chain = max((known[to] for to in calls[at] if to not in inside), default=(0, ()))
            ends[at] = (frames[at] + size, (at, *chain))

        def walk(at, above):
            """All ways through the group. They are few: one cycle, of what is dropped with what."""
            best = ends[at]
            for to in calls[at]:
                if to in inside and to not in above:
                    size, chain = walk(to, above | {to})
                    best = max(best, (frames[at] + size, (at, *chain)))
            return best

        known.update({at: walk(at, frozenset({at})) for at in group})
    return known


def main(args):
    if len(args) not in (1, 2) or args[1:] not in ([], ["--show"]):
        sys.exit(__doc__)
    sys.setrecursionlimit(20000)
    names, frames, calls = read(args[0])
    calls = {at: sorted(to for to in below if to in frames and to != at and not NOT_COUNTED.search(names[to]))
             for at, below in calls.items()}
    starts = [at for at, name in names.items() if name == SYSCALL or THREAD.match(name)]
    if not any(names[at] == SYSCALL for at in starts) or len(starts) < 2:
        sys.exit(f"{args[0]}: `{SYSCALL}` or the threads' closures not found, so nothing can be said about it")
    known = deepest(frames, calls)
    size, chain = max(known[at] for at in starts)
    # A chain this short means that the rules above no longer fit what objdump prints.
    if len(chain) < 5:
        sys.exit(f"{args[0]}: the deepest chain has only {len(chain)} calls, so the measurement is broken")
    if size > LIMIT or args[1:]:
        for at in chain:
            print(f"  {frames[at]:6} bytes  {names[at][:150]}")
    print(f"kernel stack: at most {size} bytes seen from {names[chain[0]][:80]} (limit {LIMIT} of {STACK})")
    if size > LIMIT:
        sys.exit("Too much of a kernel thread's stack. Move a large buffer to the heap, or keep a function "
                 "with one out of its caller's frame with #[inline(never)].")


main(sys.argv[1:])
