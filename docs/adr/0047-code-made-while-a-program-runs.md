# ADR-0047: A Linux program may get new code while it runs, never writable at the same time

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Kernel interface, security policy
- **Supplements:** [ADR-0015](0015-physical-wx.md), [ADR-0017](0017-personalities-and-abi-preparations.md), [ADR-0042](0042-linux-personality-library-and-process.md)
- **Date:** 2026-12-22

## Context

Until now a Toren process got all its code from the file that it started from. Ordinary Linux programs do not work that
way: the loader (`ld.so`) maps libraries, `execve` puts another program in the same process, and interpreters
and Wine make code themselves. ADR-0015 left room for this, behind a capability, and nothing used it.

## Decision

1. **`mem_protect` can make pages readable and executable** (`access` 5, ABI 0.56). Only a process's own pages from
   `mem_map` can change. Pages of memory objects, devices and DMA buffers cannot, because another process or a
   device could still write to them.
   *Changed:* `mem_map` can too, for pages that it fills itself ([ADR-0061](0061-files-are-loaded-when-a-program-touches-them.md)).
2. **It takes a capability, `new-code`** (kind 16, right `EXECUTE`), and names it in the call. The shell gets one that it can
   pass on, and gives it to the runtime when somebody types `linux`. No app, service or driver has it.
3. **For now the capability works only in a process with the Linux personality.** The shell can therefore hand it out but not
   use it. A native program with a just-in-time compiler, such as a browser, needs a new decision.
4. **A page is never writable and executable at the same time, on any CPU.** It is not enough to change the entry in the page
   table, because another CPU can remember the old one for a while. So the kernel takes the access away, waits
   until every CPU has forgotten the page, and then gives the new access, with the address space locked. A thread
   that touches the page meanwhile waits for the lock in the page fault, and goes on.
5. **A request for both at once stays refused** (`WX_VIOLATION`), with or without the capability. A program that asks
   Linux for that is served by switching, page by page, with the faults that the runtime gets
   ([ADR-0049](0049-faults-and-interruptions-to-the-linux-runtime.md)).
6. **`mem_map` still refuses executable memory.** New pages are empty, so there is no use for it.
   *Changed:* except for pages that it fills in the same call, under the conditions of points 2, 3 and 5
   ([ADR-0061](0061-files-are-loaded-when-a-program-touches-them.md)).

## What this protects against, and what not

The rule keeps an attacker who can write somewhere in a Linux program's memory from running those bytes directly. An attacker who
already controls which calls the program makes can ask for new code, as on Linux. That is weaker than before this change, when it was
impossible in every program. It is still impossible in native ones.

New code gives a program nothing that it could not do before: it has the same capabilities, sees the same folder, and runs in
ring 3.

## Alternatives considered

- **Two views of the same pages**, one writable and one executable (also in ADR-0015). Compilers that switch often would be
  faster, but then the memory is writable while it is code, and Linux programs do not work that way unless they
  ask for it. Not ruled out for later.
- **The personality alone decides.** Simpler, but then every way to start a Linux program would give the right, and a
  personality is not meant to give any (ADR-0017).
- **A service that checks and maps code from files.** It could require that the code comes from a file nobody can change, but it
  would not help programs that make code themselves.
- **A new system call.** The work is the same as for the other changes of access.

## Consequences

- Dynamically linked programs run on Toren, and `execve` works, with several threads since ABI 0.57.
- The launcher still puts the program's own code in the file that the process starts from. That is no longer necessary. The
  runtime could load it like all other code, and the launcher would get simpler.
- A change to or from code costs one round to all CPUs for each 64 pages, with the address space locked meanwhile.
- `SECURITY_MODEL.md` and the README say what is different for Linux programs.
