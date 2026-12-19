### Fixes from the first hardware test round

- `display` self-test passes on PCs without an i8042 (ASUS VM65, Surface Pro 2): the keyboard
  queues are read even when PS/2 is disabled, so the keys the test injects arrive (DOS-207).
  New QEMU case `selftest-no-i8042`.
- The shell no longer splits a colour code between two console writes, which printed a stray
  letter (`Basic: no IOMMUm`) (DOS-208).
- acpi-server loads the rest of an AML table when one term fails, as ACPICA does, and reports the
  skipped terms; only a table that cannot load fails. Surface Pro 2's DSDT stopped at an
  undefined name before. Corpus of 397 laptops: all tables load on 394 (was 275) (DOS-210).
  The vendored interpreter also turns a level a `Scope` created into the `Device` defined there later.
- Hardware test: `ibpb_cost` line (cost of the barrier between processes, DOS-209), and a kernel
  line when a PCI function has neither MSI nor MSI-X (DOS-211).
