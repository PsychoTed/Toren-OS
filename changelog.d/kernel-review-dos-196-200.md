### Review findings DOS-196..DOS-200 (kernel)
- DOS-196: `process_spawn` grants are derived with `derive_transfer_into`, which checks
  `TRANSFERABLE` on the same lookup; a handle closed and reused between the check and the derive can
  no longer pass a non-transferable capability to the child.
- DOS-197: `debug_write` goes through the console filter (`terminal::write`) like `console_write`:
  colours and clear only, other escape and control characters dropped.
- DOS-198: `sys_info` no longer reports the kernel's load address (kind 7, offset 40) or the HHDM
  offset (kind 1, offset 56); both fields are 0. The shell's `security` shows only whether KASLR is
  on, and `mem` no longer prints the HHDM line.
- DOS-200: the process start code copies the startup names with a fallible allocation.
- DOS-199 (open, #419): `pci_map_mmio` maps writable with only READ; needs an ABI decision.
