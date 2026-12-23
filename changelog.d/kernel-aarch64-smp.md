### aarch64: several cores
- The kernel starts every core that the boot loader finds (at most 8 in QEMU, the limit of GICv2), schedules threads
  on them, wakes idle ones and stops the others in a panic. 87 of 91 self-tests pass with one and four cores; the
  rest need ACPI or x86-64 Linux programs.
- `make test-arm` runs with one, four and eight cores, and also the stress test, a core whose stack cannot be
  allocated and a panic while another core holds the console.
- A core that loops with interrupts masked cannot be stopped by a panic on aarch64: there is no NMI.
