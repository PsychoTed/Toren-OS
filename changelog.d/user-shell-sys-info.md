### Shell in user mode, step 2: system information (`sys_info`, ABI 0.28)

- New syscall `sys_info` (42) and capability kind `system-info` (11): the
  kernel answers with fixed little-endian binary records, never text or
  JSON (docs/ABI.md, "System information"). Kinds: memory, CPU, interrupts,
  processes and threads, capabilities (all or one pid), the event log,
  security, ACPI, PCI functions, platform (firmware, screen, bootloader)
  and memory pools. Whole records only, at most 64 KiB; the value is the
  size the full answer needs, so a cut answer is visible. The answer is
  built in a kernel buffer and copied once; parts read under the event
  log's, PCI's or DMA registry's lock never allocate there.
- Only the kernel creates `system-info` capabilities; the user shell gets
  one (not transferable).
- The user shell gains `ps`, `mem` (`-v`), `cpu`, `irq`, `cap list [pid]`,
  `log`, `security`, `acpi`, `pools` and `hwinfo`, each but `hwinfo` with
  `--json`. Text, the Swedish translations and the JSON (same keys and
  values as the kernel shell's) are made in user space
  (user/shell/src/target/info.rs, user/shell/src/json.rs); event, key,
  capability-kind and right names come from their stable numbers.
- libtoren: `sys_info` and `sysinfo::Records`, a reader that stops at a
  malformed header and returns 0 or "" past a record's end.
- PCI `Quarantine` and `ClaimError` now have explicit discriminants: they
  are reported as numbers.
- The `user-shell` QEMU case also runs every new command, text and
  `--json`, in English and Swedish, and checks the capability gate and the
  record format.
- Release kernel 560 -> 576 KiB (over the soft 512 KiB limit, as before):
  the record builder and the eleven kinds. The kernel shell still holds the
  same commands until it is removed (step 5, expected to save 70-80 KiB).
