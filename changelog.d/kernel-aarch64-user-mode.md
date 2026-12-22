### aarch64: programs, the shell and the desktop run in QEMU
- User mode on aarch64: an address space per process, system calls through `svc #0`, faults that end only
  the program, memory that is there at the first touch, and floating point and SIMD registers per thread. The ABI is the same as on x86-64.
- `libtoren` and every program except `linux-runtime`, `vm-host` and the installer build for aarch64
  (`make user-arm`). `make run-arm` boots to the shell, or shows the desktop (no keyboard or mouse yet).
- `make test-arm` also runs the shell test, the file service and a restart; 84 of 87 self-tests pass. The rest need
  a second core, ACPI or x86-64 Linux programs.
- `cpu` shows the cores that run when the machine has no ACPI, instead of 0.
