### Kernel: the hypervisor's test guests are only in test builds
- The guests that check the CPU's virtualization moved to `kernel/src/virtual_guest/tests.rs` and are built only with
  `selftest`. A kernel with `hypervisor` goes from 680 to 656 KiB; the ordinary release kernel, without it, stays at 592.
- `make test-virtual-guest*` and `make test-virtual-machine` build a kernel with both features. The driver VM's tests keep
  the kernel without test code.
