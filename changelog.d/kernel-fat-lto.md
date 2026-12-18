### Kernel: fat link-time optimization
- `kernel/Cargo.toml` builds both kernels with `lto = "fat"`: release kernel 540 -> 492 KiB, back under
  the 512 KiB soft limit. Measured with the new `tools/lto-bench.sh` (20 KVM boots per variant) on
  an i7-8750H and an AMD E2-9000e: IPC round trip and IRQ latency equal or faster.
- `make ... KERNEL_LTO=<value>` overrides the setting for measurements (`false` = no LTO).
