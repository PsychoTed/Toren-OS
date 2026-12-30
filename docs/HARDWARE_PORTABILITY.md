# Hardware portability and architectural constraints

Status: guideline, 2026-12-09. This is **not a requirements list of features** but a list of
assumptions that future code **must not bake in**. Most of this will not be built for a long time. The point is
that the interfaces built now do not close the door, so that support for NUMA, IOMMU, heterogeneous cores or
ARM can be added later without rewrites. It costs zero bytes in the kernel.

The roadmap ([ROADMAP.md](ROADMAP.md)) is unchanged. The column "When" below states where in it an area
belongs, not new steps.

## The microkernel changes where the layers reside

Since 0.5, drivers run in user mode (xHCI, virtio-blk, AHCI; [ARCHITECTURE.md](ARCHITECTURE.md), [CAPABILITIES.md](CAPABILITIES.md), [ADR-0026](adr/0026-user-space-driver-abi.md)).
This affects all layers below:

- **The kernel** hands out resources as capabilities and maintains isolation: memory, DMA regions, interrupts and
  MMIO regions, IOMMU domains, and ownership of them.
- **The driver's runtime library** (in user mode) does the convenient parts: cache maintenance, barriers,
  queue logic, selection of interrupt affinity.
- **The hardware description** (what exists, where and how it connects) is normalized once, and neither
  scheduler, memory allocator nor drivers parse ACPI or Device Tree tables themselves.

## Assumptions that must not be baked in

| # | Assumption that must not be baked in | Status today | Direction for the interface | When |
|---|---|---|---|---|
| 1 | All cores are equally fast and have the same cache | `CpuInfo` with capacity 1024 and unknown topology (`None`) | See [ARCHITECTURE.md](ARCHITECTURE.md), "Cores: identity, topology and plan" | Topology after stable SMP, weighted scheduling later |
| 2 | All RAM costs the same to reach | One buddy allocator, `frame::alloc_block(order)` | `alloc_pages(order, policy)` with policy `Any`, `Local`, `PreferredNode(id)`, `StrictNode(id)` | Interface early, multiple nodes when needed |
| 3 | One NUMA node is one processor socket | No NUMA | Nodes come from SRAT (ACPI) or Device Tree and can be several per socket | With 2 |
| 4 | All devices have coherent DMA | x86 only: DMA buffers are granted per device assignment (ABI, [MEMORY.md](MEMORY.md) "DMA buffers"); x86 DMA is coherent, no cache maintenance yet | DMA interface with direction and owner, cache maintenance in the runtime library | Before the first non-coherent platform (aarch64) |
| 5 | Physical address = DMA address | The published device address is the IOMMU's where one is on, otherwise the physical address | Three address types that must not be confused: virtual, physical, DMA address (IOVA) | Done for Intel VT-d |
| 6 | All external interrupts go to CPU 0 | Keyboard and COM1 go to BSP via IOAPIC; user-mode drivers get MSI or MSI-X (`pci_irq_bind`) delivered as notifications | Generic interrupt layer with allocation, affinity, masking | Affinity early |
| 7 | All cores must have periodic timer interrupts | A one-shot timer on each core, set to the next tick (100 Hz) or to an earlier end of a wait (`kernel/src/alarm.rs`, DOS-326); time (`time::ticks`, `uptime_ms`) comes from the clock source (TSC, aarch64 Generic Counter), not from one core's interrupts, and any core's tick wakes sleepers (DOS-222) | Separation ClockSource / ClockEvent / scheduler; tickless later | ClockSource (DOS-222) and ClockEvent (`arch::set_timer`, DOS-326) separated; tickless later |
| 8 | TSC is synchronous between cores because it is invariant | TSC is used for the random seed and, calibrated against PIT, for `monotonic_ns` (timeouts); invariance is not checked yet | Clock source is checked per core before being trusted | With 7 |
| 9 | All hardware information comes from ACPI | ACPI is read directly in `acpi.rs`, and its DMAR/IVRS in `arch/x86_64/iommu`; aarch64 reads the device tree in `arch/aarch64/platform.rs` (serial port, GIC, timer, PSCI) | Normalized hardware description from ACPI, Device Tree and CPUID | Step by step, at latest with aarch64 (0.10) |
| 10 | x86_64 means UEFI | BIOS and UEFI are both tested (Limine) | Nothing in the kernel may require UEFI services | Applies already |
| 11 | All processors have x86's memory model | Principle in [ARCHITECTURE.md](ARCHITECTURE.md), "The memory model" | Synchronization according to Rust's memory model | Applies already |
| 12 | The scheduler knows how a core sleeps or changes frequency | `sti; hlt` in idle | Separate mechanism for sleep state and frequency; highest frequency is not always highest performance | Considerably later |

## Never skip silently

Fixed limits are fine: they keep the kernel small and bound what firmware can make it do. What is not
fine is a limit that nobody notices. On an Asus GL753VD the ACPI NVS copy left out one range that was
larger than its 4 MiB limit, without a message, and the touchpad disappeared
([DOS-237](https://github.com/PsychoTed/Toren-OS/issues/718)). QEMU's machines are small and tidy, so
no test showed it.

The rule covers everything that hardware or firmware describes: the memory map, ACPI, PCI, USB, disks
and partition tables, displays and CPUs.

1. **Say what was skipped.** One line with the thing, how large or how many there were, and the limit
   or error that stopped it:
   `ACPI NVS: range 0x8a3f2000 (4364 KiB) not copied: limit 4096 KiB`. Without the numbers nobody can
   tell whether the limit is wrong.
2. **A failed read counts.** A table that cannot be mapped, a bad checksum and a failed allocation
   lose data in the same way as a limit does.
3. **Skip one, not all.** One entry too many should cost that entry, not the whole table, unless using
   the rest would be unsafe. Then the line says that everything was dropped, and why.
4. **Bound the output.** Firmware decides how often the line repeats: print the first few, then the
   number of the rest.
5. **Never report a cut list as complete.** A count or "complete" flag shown to the user includes what
   was skipped.
6. **Test past the limit.** A change that adds or moves a limit has a test with more than the limit
   allows, which checks that the line appears.

A security limit that returns an error to its caller (a syscall argument, an IPC message, a quota) is
not a skip: the caller knows. Values from a device that identify a person or a machine, such as serial
numbers, stay out of the line.

In a review, look for `continue`, `break`, `.take(N)`, `.ok()`, `let ... else { return }`,
`unwrap_or_default()` and `if count < MAX` on hardware or firmware data, and ask what the log says when
that branch runs. Existing places that do not follow the rule yet are GitHub issues with the label
`finding`.

## Never trust what was left in a device

The firmware, another system or an earlier start of Toren has used the device before the driver gets it. A
warm restart keeps the power on, so a device can keep its settings through it. On an HP 17-ak0xx the
touchpad was still in another mode than a mouse's when Toren started, and the pointer jumped over the screen
([DOS-300](https://github.com/PsychoTed/Toren-OS/issues/1056)). QEMU's devices always start clean, so no
test showed it.

1. **Awake first.** A device may be asleep: its registers then do not answer, or it misses the first message.
2. **Reset it the way its specification says,** wait until it reports that it is done, and have a limit for the
   wait. A failed reset is an error or a line in the log, never silence.
3. **No reset, or one that keeps something:** write every setting that the driver depends on, also those that
   normally have the right value. "It is 0 after power-on" is not an argument.
4. **Both layers.** A reset of the controller does not always reach the device behind it (a disk, a USB device, a
   touchpad, a memory card, the chip on a network cable).
5. **Where it is harmful, say so.** Some devices do not stand a full reset. Then the next best is done, and a
   comment says why.
6. **Test it.** A test leaves something behind in the device, or puts it to sleep, and checks that it is gone when
   the driver has it.

For a device on PCI the kernel does the controller's part before the driver gets it (`assign_root` in
`kernel/src/arch/pci.rs`), and again when the driver ends. A new driver class needs both. The driver does the rest.

| Device | The controller | What is behind it |
|---|---|---|
| Every PCI device with a driver | Turned on if it was asleep (D0), bus mastering off | |
| USB (xHCI) | Taken from the firmware, halted, controller reset (`HCRST`), with or without PCIe | Every port and hub port is reset before its device is used. A USB 3 device whose link is up already was reset with the controller |
| SATA (AHCI) | Taken from the firmware, `GHC.HR` | The disk is reset with the link |
| NVMe | Disabled (`CC.EN` = 0), which is its reset | The same |
| virtio-blk | Reset (`device_status` = 0) | The same |
| Memory cards (SD) | Reset for all | The card's power is off for 10 ms, then `CMD0`. On the Raspberry Pi 5 another chip has the card's power, so there it is only `CMD0`, and a card that uses 1.8 V signals keeps them |
| I2C (Intel LPSS) | Through its reset, then disabled | Touchpad: a second try if it sleeps, power on, `RESET` |
| Network port of the Raspberry Pi 5 | It has no reset: stopped, then its settings are written | The chip on the cable: its reset pin, then its own reset |
| Network card lent to the driver VM | Reset as a whole, or not lent ([ADR-0067](adr/0067-lending-a-network-card-to-the-driver-vm.md)) | The Linux driver |
| PS/2 | Both ports quiet, then every setting Toren depends on is written | Keyboard: its defaults and "on" (`0xF6`, `0xF4`), not the full reset, which some laptops take badly. Mouse or touchpad: full reset, and an ELAN touchpad is told to act as a mouse |

## 1–3. Memory and NUMA

A single buddy allocator suffices until a real machine needs more. But the caller allocating shall state
**what it wants**, not **where it resides**:

```text
alloc_pages(order, policy)
policy: Any | Local | PreferredNode(id) | StrictNode(id)
```

Today only node 0 exists and the policy is always `Any`. Locality, distance and performance are read later from
ACPI SRAT, SLIT and possibly HMAT, or from Device Tree. This is a special case of
the memory pools with properties in [MEMORY.md](MEMORY.md) ("Memory pools with properties"), where NUMA node
and access cost are already included.

## 4–5. DMA, cache coherence and addresses

Errors here cause **silent data corruption**, therefore the interface shall exist before the first DMA driver.

| Address | Used by |
|---|---|
| Virtual address | The CPU and code (kernel or process) |
| Physical address | RAM and the memory allocator |
| DMA address (IOVA) | The device, via IOMMU if present |

They may have the same numerical value (without IOMMU, on x86 with coherent DMA), but code must never assume so.
A driver always obtains a DMA address from the DMA interface and never sends a physical address to a
device.

Responsibility is divided:

| Part | Where | Responsibility |
|---|---|---|
| Ownership and lifetime | the kernel | One owning capability per buffer, the lifecycle in [MEMORY.md](MEMORY.md) ("DMA buffers: ownership and lifecycle") |
| IOMMU mapping | the kernel | The buffer is mapped only in the driver's domain, with least privilege |
| Allocation | the kernel | Whole pages from a pool with the right DMA addressability, zeroed |
| Cache maintenance | the runtime library | According to direction (to device, from device, both) and the device's coherence. No single instruction (e.g. ARM's `DC CIVAC`) is right in all modes |
| Memory barriers | the runtime library | Even coherent DMA needs barriers, e.g. between writing a descriptor and signaling the device |
| Ownership transfer CPU ↔ device | the runtime library | `to_device` and `from_device` mark who owns the buffer right now; the CPU does not touch it while the device owns it |

The driver never needs to know which cache instructions the processor has.

## IOMMU

IOMMU (Intel VT-d, AMD-Vi, ARM SMMU) is what prevents a device from bypassing W^X, guard pages
and memory ownership. Without it, a PCIe device can read and write all memory. With Intel VT-d the kernel turns the units on
before the first driver starts (`arch/x86_64/iommu`, [ADR-0062](adr/0062-devices-reach-only-their-drivers-memory.md)). AMD's are
found and not used yet, and there is no interrupt remapping. Every machine is still in the Basic tier, and `security` and `hwinfo` say why
(see [SECURITY\_MODEL.md](SECURITY_MODEL.md), "Hardware security tiers").

### When a driver crashes

It is **not** enough to terminate the driver process: the device may have DMA and interrupts in flight against buffers
that the driver owned, and those buffers must not end up with anyone else while the device can still reach
them. The kernel therefore does, in this order:

1. **Revoke** all of the driver's capabilities (MMIO, interrupts, DMA regions, IOMMU domain) in
   the derivation tree ([CAPABILITIES.md](CAPABILITIES.md), "Revocation"). No new accesses thereafter.
2. **Silence the device:** clear the bus master bit in PCI configuration and mask the device's interrupts
   (MSI/MSI-X and INTx). Perform a Function Level Reset (FLR) where the device supports it.
3. **Close the IOMMU domain:** make it block all access, remove the mappings and flush the IOTLB (and
   the device's own translation caches if ATS is used). **Wait until the flush is confirmed.**
4. **Only now** do the buffers go through zeroing and return (steps 5–6 in the lifecycle in
   [MEMORY.md](MEMORY.md)).

**Without IOMMU** the kernel cannot know that the device has stopped: step 2 is the only protection, and a device
that does not respect the bus master bit or lacks FLR may continue writing. Buffers owned by a crashed
DMA-capable driver are then placed in **quarantine**: they are never handed out to anyone else until the device
has been provably reset (FLR, or reboot of the machine). Better lost memory than memory written to by a device
under a new owner. This is visible in `security`.

A new instance of the driver gets a new IOMMU domain and new buffers, never the crashed instance's.

IOMMU alone is not sufficient for secure isolation or device passthrough to guests: interrupts
(interrupt remapping), device groups (devices that cannot be separated) and PCIe topology also play a
role.

## 6. Interrupts and MSI-X

```text
Driver
  → generic interrupt layer: allocation, CPU affinity, masking, handler
      → x86: APIC, IOAPIC, MSI/MSI-X
      → ARM: GIC, ITS
```

An interrupt is a capability that the kernel hands out. The driver specifies desired affinity but knows nothing about
APIC or GIC registers. That keyboard and serial port go to BSP today is a simplification, not a
requirement. Per-core interrupt queues reduce lock contention in drivers but do not remove all
synchronization.

## 7–8. Time and tickless

| Part | Responsibility |
|---|---|
| ClockSource | Read monotonic time (x86: TSC, HPET; ARM: Generic Counter) |
| ClockEvent | Deliver an interrupt at a specific point in time (LAPIC timer, TSC-deadline, ARM Generic Timer) |
| Scheduler | Decide when the next event is needed |

Then the clock source can be swapped without rewriting the scheduler. **Invariant TSC** means the frequency
is constant, not that all cores' counters are synchronous: that must be verified (Linux does it in
`tsc_sync.c`, with `TSC_ADJUST` where available).

**Tickless:** with 100 Hz and 16 cores there are 1,600 timer interrupts per second even when nothing happens.
Tickless idle removes most of them. The timer is set anew for each tick since DOS-326, so an idle core could leave ticks out. It does not yet.

## 9–10. Hardware description

```text
ACPI      Device Tree      CPUID
   └─────────┼──────────────┘
             ▼
     hardware discovery
             ▼
   normalized description
   ┌─────────┼──────────┐
  CPU      memory    devices
   ▼         ▼          ▼
sched.   allocator   drivers
```

The scheduler does not parse PPTT, the allocator does not parse SRAT, and a driver does not know whether its
MMIO address came from ACPI or Device Tree. It receives an MMIO region as a capability.

**AML:** some ACPI features (power management, certain devices) require AML bytecode to be interpreted. We do not write
our own interpreter. If one is needed, an established one is evaluated: **uACPI** (MIT license) or **ACPICA** (Intel's
BSD variant or GPLv2: we would use the BSD variant, no GPL code is brought in). An AML interpreter is large
and executes firmware code, so it belongs in an isolated service in user mode, not in the kernel. It accesses
hardware only via capabilities handed out by the kernel (the I/O ports, MMIO regions and PCI
configuration windows described by the ACPI tables), so a bug in the interpreter or in the firmware's AML cannot
reach other memory. This also keeps the kernel small.

## 11. The memory model

Applies already and is stated in [ARCHITECTURE.md](ARCHITECTURE.md): common code never assumes x86 TSO,
and `unsafe` is no shortcut around synchronization.

## 12. Power management

| Feature | When |
|---|---|
| Simple idle (`hlt`, `wfi`) | exists (`sti; hlt`) |
| Tickless idle | medium |
| Frequency scaling | later |
| Deep C-states | later |
| Energy-aware scheduling | long-term |
| Hibernation and resume | long-term |
| Hot-plugging cores at runtime | long-term |

The scheduler shall not know how a core goes to sleep or changes frequency. That is handled by a separate
mechanism that the scheduler queries, and highest frequency is not always fastest (thermal, shared budget
between cores).

## Sources

- uACPI, https://github.com/uACPI/uACPI
- ACPICA license, https://intel.com/content/www/us/en/developer/articles/license/acpica-licensing.html
- Linux `arch/x86/kernel/tsc_sync.c`, https://sources.debian.org/src/linux/6.1.8-1/arch/x86/kernel/tsc_sync.c
