# ADR-0035: ACPI AML runs in a user-space process (`acpi-server`)

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Architecture
- **Supplements:** [ADR-0026](0026-user-space-driver-abi.md), [ADR-0034](0034-driver-manifests.md)
- **Date:** 2026-12-18

## Context

The kernel reads the static ACPI tables it needs (MADT, FADT, MCFG, HPET, DMAR/IVRS) and finds
`\_S5` by a byte search, but it cannot run AML, the firmware bytecode in the DSDT and SSDTs. Much of
a laptop is described only in AML:

* I2C HID touchpads and touchscreens (`PNP0C50`/`ACPI0C50`, issue #334): which I2C controller, which
  bus address and which interrupt (often a GPIO pin) are only in the device's `_CRS` method, and
  whether the device exists at all is in `_STA`.
* Battery, AC adapter, lid switch, power and sleep buttons, thermal zones, backlight.
* Correct shutdown on some machines (`_PTS` before `\_S5`).

AML is code written by the firmware vendor. It is untrusted input, it is often not spec-compliant,
and running it touches hardware through operation regions (system memory, I/O ports, PCI
configuration, embedded controller).

The reference interpreter is the `acpi` crate (rust-osdev, MIT OR Apache-2.0). The separate `aml`
crate has had no release since 2023; the interpreter moved into `acpi` 6.x. Checked on crates.io on
2026-12-18: 6.1.1 (2026-03) and 7.0.0-pre2 (2026-11). Both need a nightly compiler (`allocator_api`
or `allocator_ext`, used only by the `platform` module), 6.1.1 panics (`unimplemented!`) on I2C
serial-bus resource descriptors, and its host callbacks for hardware access cannot fail.

## Decision

1. **AML runs only in `acpi-server`, a user process.** The kernel never interprets AML. An
   interpreter bug or hostile firmware code crashes a restartable process, not the kernel, and the
   ~10,000 lines of the interpreter are not in ring 0 (the kernel grew by ~4 KiB).
2. **The kernel hands over copies of the tables.** `acpi::snapshot_aml` copies the DSDT and every
   SSDT with a valid checksum into one memory object before ACPI-reclaimable memory is freed
   (tables often live there). It is granted once, read-only, as `acpi-tables`. Limit 4 MiB.
3. **No hardware access in the first stage.** Every SystemMemory, SystemIO and PCI configuration
   access that AML attempts is counted and never performed: writes are dropped, reads return what
   absent hardware returns (zero for memory, all-ones for I/O and PCI). The report says how many
   values were guessed. Refusing the reads instead is not useful: loading a table runs its top-level
   code, which on most machines reads PCI configuration, and the interpreter stops loading at the
   first refused access.
4. **Later stages add access one space at a time, each checked by the kernel.** Stage 2 (done):
   `acpi::snapshot_nvs` copies the ACPI NVS ranges (memory-map type 3, at most 16 MiB; a range
   left out is reported on the console) at boot into a header page
   plus the bytes, granted read-only as `acpi-nvs`; `acpi-server` answers SystemMemory reads that
   fall entirely inside one range from that copy. Most `_STA` and `_CRS` values (Intel GNVS and
   similar) live there. It is a snapshot: values firmware changes later are not seen, and
   writes to it are kept in the server's own memory, never in the firmware's, so that later reads see
   them (firmware stores the operating system's version there). Before the scan the server runs
   `\_INI` and the `_INI` methods of the devices on I2C buses and their parents; many touchpads get
   their id, address and interrupt there. The `_INI` methods of other devices are not run;
   "reserved" memory is deliberately not included (it can hold device registers, where a read
   has side effects). Next: PCI configuration reads, then I/O ports from the FADT and from `OperationRegion`
   declarations, then the embedded controller. Writes come last, and only for named purposes
   (shutdown, sleep, backlight). Each stage needs its own capability (ADR-0026 style) and review.
5. **`acpi` 7.0.0-pre2 is vendored** in `user/third_party/acpi` with small patches so it builds on
   stable Rust and can refuse hardware access (`Handler::check_native_access`). The patches and
   upstream version are listed in `THIRD_PARTY_NOTICES.md`. The crate is not a workspace member:
   it keeps upstream formatting and is not linted, so a diff against upstream stays small.
6. **Measured against many machines, not one.** `tools/acpi-corpus.sh` runs the same scan on the
   public linuxhw/ACPI dumps (CC BY 4.0; downloaded, never committed). Results go in the PR that
   changes the interpreter.

## Consequences

* First result (2026-12-18, 397 notebook, convertible and tablet dumps): 280 have an I2C HID
  device and all 280 are found; the interrupt is found on 98 %, the I2C address on only 49 %,
  because the address and `_STA` usually come from NVS memory (stage 2 above). 3 dumps still panic
  the interpreter (an internal assertion); 69 % load every table without error.
* `acpi-server` runs once at boot, prints what it finds, answers the drivers started with it and
  exits. Since issue #334 the kernel gives it the receive side of an `acpi` endpoint and the number
  of I2C HID drivers (`user/acpi-protocol.rs`: per I2C controller, its timings and the HID devices
  on it with address, speed, HID descriptor register from `_DSM`, and interrupt). Battery and power
  events will need it to stay running.
* Updating the vendored crate means reapplying the patches by hand. Upstreaming them (optional
  `platform` module, fallible native access) is the way to drop them.
