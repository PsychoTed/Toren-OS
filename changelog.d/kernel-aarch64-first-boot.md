### Kernel: aarch64 boots in QEMU `virt`
- The aarch64 stubs are replaced by real code: own page tables with W^X (and WXN), exception
  vectors with a fault stack, GICv2, the generic timer, PL011 serial port, PSCI power off and
  restart, all found through the device tree. The kernel runs in EL1 or, when the firmware hands
  over in EL2, as an EL2 host. One core and no user mode yet, so boot ends at the recovery screen.
- `make test-arm` (CI job `aarch64`) boots it in both levels with the self-tests and crash cases;
  `make run-arm` starts it in a window. Plan and status: `docs/AARCH64.md`.
- Built for the soft-float target `aarch64-unknown-none-softfloat`, so the compiler never uses a
  program's SIMD registers inside the kernel.
- The serial key decoder and the key ring moved from `arch/x86_64` to `arch`, unchanged.
