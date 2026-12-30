# ADR-0044: A virtual machine is a capability, and its devices live in user mode

- **Status:** Decided (2026-12-23, John: the driver VM belongs in the ordinary image). Supplemented by [ADR-0075](0075-the-threads-of-a-core.md) (the other thread of the core, section 6)
- **Type:** Kernel interface, security boundary
- **Supplements:** [ADR-0021](0021-hypervisor-prototype.md), [ADR-0022](0022-driver-strategy.md), [ADR-0026](0026-user-space-driver-abi.md)
- **Date:** 2026-12-22

## Context

The driver VM ([DRIVER_VM.md](../DRIVER_VM.md)) needs a Linux guest that runs next to everything else. Until now only
a test inside the kernel could start a guest.

On 2026-12-22 an experiment in the kernel, not meant for merging, booted the real guest image (Linux 7.0, 64 MiB) on the
AMD side in plain QEMU, all the way to our own program, and it then idled and woke by its timer. What Linux asked for
on the way decides most of this document:

| Linux needed | Answer |
|---|---|
| A local APIC in x2APIC mode and its timer | A small one of our own, in the kernel |
| To recognize the hypervisor. Otherwise it turns the x2APIC off and stops with a page fault | CPUID says KVM, with **no** KVM features offered |
| The timer's speed, with no old timer chip to measure against | TSC deadline mode, which needs no measuring, and `tsc_early_khz=` and `tsc=reliable` on the command line |
| An I/O APIC, found through an MP table | In user mode. No ACPI and no PCI |
| A serial port | In user mode |
| Registers that we refuse (microcode version, TSC_AUX, AMD's performance counters) | #GP. Linux copes |

Not known yet: Linux on the Intel side, speed on real hardware, guests with several CPUs.

## Decision

### 1. Split

**In the kernel**, because it is privileged or happens at every turn: entering and leaving the guest, its nested page
tables, CPUID, the short list of MSRs, the local APIC with its timer, and waiting while the guest is idle.

**In an ordinary program** (`vm-host`, the next step): loading Linux, the I/O APIC, the serial port, every `virtio`
device. A mistake there can break the guest, and costs no more than any other program's mistake.

### 2. One object, `Vm`, with exactly one CPU, and three calls

`vm_create`, `vm_run` and `vm_interrupt`, described in [ABI.md](../ABI.md). Creating one takes a `vm-creator` capability,
which the kernel is to give to `vm-host` alone. `vm_run` turns the calling thread into the guest's CPU, and returns
when the guest wants something that the kernel does not have.

**Not chosen:**

* The guest's CPU as an object of its own: one CPU is enough for drivers, and keeps the locking simple.
* Exits as IPC messages: a second thread and two switches for each access.
* A page of state that kernel and program share: another thread can change it while the kernel reads it. The 24 bytes
  that each `vm_run` needs are copied once in each direction.

### 3. Memory

* The guest's memory is up to four ordinary memory objects, which the program can also map. An object holds at most
  48 MiB, so a guest of 64 MiB takes two.
* The nested page tables are built once, with 4 KiB pages, and never change (since 2026-12-29 with 2 MiB pages where they fit, see
  docs/DRIVER_VM.md). A fault outside them is an exit, never a new
  mapping. They count against the creator's page quota.
* Each object hangs on a capability node, like a mapping. When it is revoked, the guest is stopped for good and out of the CPU
  before the revocation returns, so its pages can be reused at once.

### 4. Running: bursts

With interrupts disabled, the kernel turns virtualization on for this CPU, runs the guest and turns it off again. A
host interrupt always leaves the guest and ends the burst.

So the thread is an ordinary one: it has ordinary time slices, can move to another CPU between bursts, can be killed at any
time, and several virtual machines need no arrangement between them. No CPU stays in a virtualization mode that
the rest of the kernel would have to know about. **The price** is a few more microseconds for each burst. It has not been
measured on real hardware yet; if it matters, virtualization can stay on while the thread stays on the CPU, without any
change to the calls.

### 5. Interrupts and time

* x2APIC only, so the APIC is never reached through memory, and the timer has the deadline mode only.
* Every interrupt from the program is edge triggered, so it never has to be told when the guest is done with one.
* `vm_interrupt` interrupts the CPU that runs the guest, or wakes the thread that waits. It does not wait for a tick.
* The guest's own timer is looked at on each entry, and the CPU's timer is set to it, also while the guest runs. It can be up to 50 µs late
  (10 ms until DOS-326).

### 6. Between the guest and everything else

* The guest is another process, and one that nobody trusts: the speculation barrier for switching processes runs in both
  directions, and the L1 data cache is flushed before the guest on Intel CPUs that need it (L1TF). **Not covered:** a
  thread of something else on the other half of the same core (SMT, DOS-267, [#858](https://github.com/PsychoTed/Toren-OS/issues/858)).
* The x87 and SSE registers are swapped. AVX stays hidden.
* The guest gets no real port, MSR or device memory. Handing over PCI devices is a later decision, and requires the IOMMU.
* Hypercalls answer "unknown".
* #DB and #AC in the guest end it. Their delivery can go on for ever without taking an interrupt (DOS-256).
* Nothing a guest or the program does may reach a panic. An unknown exit ends the guest, never the kernel.

## Consequences

* **Size:** the release kernel is 672 KiB, and 616 KiB without `hypervisor` (2026-12-23). The hard limit went from 640 to 768 KiB.
* `hypervisor` is on in the ordinary image, for the driver VM. On a machine
  without virtualization `vm_create` answers `NOT_SUPPORTED` and nothing else changes.
* CI tests the calls on the AMD side, emulated by QEMU, with one CPU and with two. The Intel side takes a real
  machine for every change to it: `make test-virtual-machine`.

## Open questions

1. ~~Must the guest's timer be better than 10 ms?~~ It is since DOS-326: the graphics driver in a guest sleeps 160 µs at a time.
2. A machine where the TSC stops or varies: refuse to start the guest, or offer another clock?
3. Which protections against speculation can stay visible to Linux? Their CPUID bits are hidden today, since
   their MSRs are refused, and Linux then reports itself vulnerable.
