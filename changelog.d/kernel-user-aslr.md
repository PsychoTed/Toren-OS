### Address randomization for programs (DOS-228, #637)

- Every start of a program now gets new random addresses for its code and data, its first stack and its startup page. Before, all of them were the same on every start and every machine, so a memory bug in a program came with a map. The random values come from the kernel's generator (about 33 bits for the image, 31 for the stack).
- The kernel loads static PIE programs (`ET_DYN`). The program relocates itself (`libtoren::relocate`, part of `libtoren::entry!`), so the kernel does not parse relocations. Programs linked at a fixed address (`ET_EXEC`) still load, at that address.
- All programs and apps are built as static PIE, and `user/check-elf.py` requires it: linked at 0, only relative relocations, none of them in read-only memory.
- New `libtoren::window(offset)`: a random start per process for everything a program maps itself. The heaps, thread stacks, shared buffers, and the drivers' register and DMA windows use it (about 34 bits).
- The instruction pointer in crash reports (`USER_FAULT`, the PCI driver line, `hwinfo`) is now the address in the ELF file for these programs, so it can still be looked up with `addr2line`, also from a photo of the screen.
- ABI 0.43. Self-test `aslr` (80 in total) compares eight starts of the same program.
- The shell keeps its line history and the output buffer of `run --json` in its data instead of on the 16 KiB first stack, which they nearly filled: position-independent code took a little more and it overflowed into the guard page. The largest stack frame went from 5.8 to 3.5 KiB.
