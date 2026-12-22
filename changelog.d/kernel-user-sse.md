### x87 and SSE for programs (DOS-233)

- Programs can use the processor's floating point and SSE registers. Until now any such instruction ended the program. The kernel itself still uses none of them, and `tests/check-kernel-simd.py` now checks that in the finished kernel before the QEMU cases.
- Every user thread has its own 512-byte save area. The registers are saved and loaded at every switch between threads, never on demand (LazyFP, CVE-2018-3665). New threads start with defined values, and x87's instruction and data pointers are cleared at every switch, since some processors would leave another program's there (CVE-2006-1056).
- Running out of memory for the save area is an error from `thread_create` and from starting a program.
- AVX stays off and still ends the program. It comes later, with XSAVE.
- ABI 0.45, no new system calls. Toren's own programs are still built without SSE and work as before; building them with it is a later step.
- New self-test `user_fpu`. The IPC round trip shows no measurable change in QEMU. The hardware test logs the cost per switch as `fpu_switch_cost`.
