### Sub-page BAR grant log (#308)

- The kernel logs each grant or denial of a sub-page BAR (such as a 2 KiB
  Intel AHCI ABAR) with its function, size, base and page. A denial names
  the rule and what lies in the page: another BAR or ROM of the function,
  a firmware memory map entry (kind and range), an MSI-X page, another
  function's BAR, or the page an upstream bridge does not forward. The boot
  USB probe trace shows the same detail.
- `ahci-driver` ends with one `ahci: result:` line (`OK` with port, disk
  model, size, port count and interrupt mode; `no ATA disk`; or `FAIL` with
  the reason), and boot logs `Disk: AHCI <BDF> has no ATA disk`.
- A self-test checks the exact denial text of each sub-page rule.
- `apic::monotonic_ns` is marked `#[inline(never)]`: without it the larger
  PCI code unit let LLVM inline it at every caller (+6 KiB). It was not
  inlined before either.
- Release kernel 508 KiB (+4 KiB).
