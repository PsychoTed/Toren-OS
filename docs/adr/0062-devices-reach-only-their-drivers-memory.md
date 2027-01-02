# ADR-0062: The IOMMU lets a device reach only the memory its driver was given

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Security policy, architecture
- **Supplements:** [ADR-0026](0026-user-space-driver-abi.md), [ADR-0022](0022-driver-strategy.md) section 6, [ADR-0044](0044-virtual-machine-capability.md)
- **Date:** 2026-12-25

Steps 1 to 5 are built and tried in QEMU, not on real machines. Lending a card to the driver VM is left, with an ADR of its own. What came out differently is under "As built".

## Context

Drivers run as ordinary processes, and the kernel gives each one only its own registers and its own DMA buffers. But the
driver writes the addresses that the device then uses, and nothing checks them. A USB or disk driver with a bug, or one that
has been taken over, can tell its device to read or overwrite the kernel. This holds on every machine today, also on those
with an IOMMU: Toren finds the table that describes it (Intel DMAR, AMD IVRS) and does nothing more. So the DMA part of
invariant I7 in [SECURITY_MODEL.md](../SECURITY_MODEL.md) does not hold.

An IOMMU sits between the devices and the memory and looks up each access in tables that the kernel owns. The same is needed
before a network or graphics card can be lent to Linux in the driver VM ([DRIVER_VM.md](../DRIVER_VM.md), step 8).

What the design starts from:

- **The driver ABI needs no change.** Drivers already use the address that `pci_dma_alloc_map` returns and never compute one
  (ADR-0026). `pci_dma.rs` has one place where that address is made (`commit`) and one where buffers are given up (`retire`).
- **Limine turns the IOMMU off** before it starts the kernel. That was added to Limine on 2026-02-20 [1], and the function is
  in both Limine versions that we ship (11.x and 12.12.0). Protection that the firmware had set up is therefore gone when
  Toren starts. ADR-0026 wants it kept through the handoff; that cannot be done with an unchanged Limine.
- **Not all of our machines have one.** See "Test machines" below.

## Decision

### 1. Nothing is allowed until the kernel says so

The kernel turns the IOMMU on once, after PCI enumeration and before the first driver or program starts. From then on a
device without a domain reaches no memory at all, also one that the firmware left running and one that is plugged in later.
There is no mode where unknown devices pass through.

On Intel an empty table blocks. **On AMD it is the other way round:** an entry that is not filled in lets the device through without
translation, and its interrupts too [10, tables 8 and 9]. So on AMD every entry is written as "blocked" before the unit is turned on, and
a device that is detached goes back to that and never to an empty entry. Devices past the end of the table are refused by the
hardware [10, section 2.2.2], so a short table is safe.

Two exceptions, both decided by the kernel and both written in the log:

- **Memory that the firmware reserves for a device** (Intel RMRR, AMD IVMD). The specifications want such ranges to stay
  reachable, for example when the firmware imitates a PS/2 keyboard with a USB one. The device gets a domain with those
  ranges only, and a range counts only if the memory map says that it is not ordinary memory. When a USB controller
  is assigned to our driver, the kernel has already taken it over from the firmware, and the ranges are removed. Linux treats USB the same way [2].
  Other devices keep their ranges next to the driver's buffers: that shows the driver some firmware memory, never the kernel's
  or a program's, and the disk goes on working.
  A USB controller (xHCI, EHCI) *without* such a range is taken from the firmware and stopped before the IOMMU is turned on. The
  firmware may run it with code that no kernel sees (SMM), which then can wait for an answer that never comes: an HP laptop stood still
  for 5.5 seconds (DOS-382). With `iommu=off`, or without an IOMMU, the firmware keeps an EHCI controller, and a keyboard behind it goes on working.
- **Integrated Intel graphics.** The picture on the screen is read from memory by the graphics unit, which often has an IOMMU
  unit of its own. That unit is left off at first. A mistake there is a black screen, and Linux has a switch for just
  this unit (`igfx_off`) [3]. No program is given that device, and its registers cannot be mapped, so no driver can
  use the gap. Turning it on is a later step. If graphics shares a unit with other devices, it gets its reserved ranges and the
  frame buffer.

### 2. One domain for each assignment

- A domain is made when a device is assigned to a driver and never reused. A restarted driver gets a new one.
- It contains the driver's DMA buffers and nothing else, in whole pages. The driver has asked for both reading and writing, as today.
- **The device sees other addresses than the physical ones** (IOVA), handed out from a window below 4 GiB, clear of the
  interrupt range and of the device's reserved ranges. Drivers then learn nothing about where memory lies, and a driver that
  wrongly uses a physical address fails in the tests instead of working by luck. A buffer keeps its alignment.
- The buffer is mapped before the driver learns its address, and bus mastering can be turned on only when the domain is attached.
- The kernel turns off address translation in the devices (ATS) and never turns it on. A device that claims to have translated an
  address itself is refused.

### 3. Giving memory back

The order in [MEMORY.md](../MEMORY.md) stays: registers and interrupts away, device stopped, bus mastering off. Then the domain
is detached, the IOMMU's caches are emptied, and the kernel **waits for the IOMMU to confirm** before a page is freed. Never lazily.

This makes one thing better. Today the pages of a device that cannot be reset are lost until restart. With a confirmed
detach they can be freed, since the device no longer reaches them. The device itself stays in quarantine, unless it can reset itself. If the IOMMU does
not confirm in time, the pages are kept as today.

### 4. Interrupts too

A device sends an interrupt by writing to a special address, so a device that may write anywhere there can send any
interrupt to any CPU. Interrupt remapping makes the kernel's table decide. When it is on:

- every message goes through an entry that is bound to the device that may use it, and the old message format is refused;
- the I/O APIC pins that Toren uses (serial port, PS/2, touchpads) get entries as well, in the same change, or they would go silent;
- the MSI-X table stays hidden from drivers. ADR-0026 allows showing it in this case; nothing needs that yet.

DMA protection without interrupt remapping is still turned on and is reported as what it is.

### 5. When a device tries something else

The IOMMU stops the access and reports it. The kernel logs the device, the address, and whether it was a read or a write,
with a limit on the number of lines, and `security` shows a count. A device that goes on past a limit loses its driver, like
one that floods the CPU with interrupts today. If no driver has it, the firmware left it running: then its bus mastering is
turned off, so that it cannot start an access at all (not for bridges, which carry the accesses of others, nor for the
firmware's graphics unit). The log and the count can miss some: a unit has room for a few reports, some
only for one, and the kernel reads them twice a second. What finds no room is stopped all the same. A single stopped access does not end the driver: it did no harm, and firmware
quirks cause some on real machines.

### 6. Devices that cannot be told apart

The IOMMU knows a device by its number on the PCI bus. Behind an older PCI bridge all devices share one number, and devices behind the
same switch, or functions of one chip, may reach each other without passing the IOMMU.

- **Same number:** only one of them can be assigned at a time, and both its own number and the bridge's get the same domain,
  since requests can arrive with either [9, section 3.12.1].
- **May reach each other:** Toren's own drivers may still have one each, and the log names the group. They are protected from the
  kernel's side, but not from each other.
- **For a virtual machine** the whole group must be free and go with it, or the answer is no.

### 7. Machines without an IOMMU, or with one that does not work

They work as today and install as today (ADR-0026). `security` and `hwinfo` give the reason: none was found;
the firmware asks for it to be left off
(`DMA_REMAP_OPT_OUT` in Intel's table, new in 2026 [9, section 8.1]), which Toren respects; it was found but could not be started, and why. If the processor has one and the table
is missing, the text says that it may be turned off in the firmware setup. A unit that cannot be started is turned
off again, and only its devices lose the protection; the status then says "partly". The boot option `iommu=off` is for machines
where the firmware's tables are wrong, and is shown the same way.

The tier stays **Basic** also with everything here in place, until TPM and Secure Boot are there. So the two commands get lines of their own for DMA
and for interrupts, with what is *active* and not what was found.

Lending a card to a virtual machine is refused without both DMA protection and interrupt remapping (ADR-0022 section 6).

### 8. Tables from the firmware are untrusted input

DMAR and IVRS are parsed once into lists with an upper limit, with checksum, length and range checks, and what is skipped is logged
([CONTRIBUTING.md](../../CONTRIBUTING.md) rule 9). The IOMMU's own registers join the addresses that no driver may map.

### 9. Where the code goes

The IOMMU is in the kernel: whoever writes its tables can reach all memory. `pci.rs` gets a small interface (make a domain, map, attach, detach
and confirm, interrupt entry) with Intel and AMD behind it. On ARM nothing changes for now.
The code is our own; no new dependency.

## Cost

**Kernel size.** 648 KiB now, hard limit 768. Estimate, not measured: Intel 14–22 KiB, AMD 10–16 KiB. Each step reports its real number.

**Memory.** `ram_kernel_kib` is 1236 of at most 1242 KiB, but it is measured on a machine without an IOMMU, where no tables are made.
That limit would therefore stay green and *hide* the cost. The tables get their own line in `tests/budget.txt`, measured with one. Calculated:

| What | Size |
|---|---|
| Each Intel unit: root table, command queue, interrupt entries | 12 KiB |
| Each PCI bus with a device in use | 4 KiB |
| Each assigned device: page tables | 12–20 KiB |
| **Mini PC with USB and one disk, one unit in use** | **about 45–60 KiB** |
| AMD: device table | 8 KiB for each bus number up to the highest in use, at most 2 MiB |

**Speed.** Buffers are mapped once, when the driver starts, so no request gets an extra system call. The device's lookups can cost something;
disk speed and interrupt latency are measured before and after on a real machine.

## Steps

Each is a PR of its own, with the kernel usable after it.

1. **Look, but do not touch.** Parse DMAR and IVRS, read what the units can do, and show it in `hwinfo` and the hardware test. No protection yet and
   no risk; it tells us what John's machines really have before the rest is written.
2. **Intel: DMA.** Domains, detach with confirmation, reports of stopped accesses.
3. **Intel: interrupts.**
4. **AMD: DMA and interrupts.**
5. **Groups and function reset**, then lending a card to the driver VM, with an ADR of its own for that interface.

### Tests

QEMU emulates both kinds (`intel-iommu`, `amd-iommu`), so CI can run them without special hardware. A `virtio` device passes the IOMMU
only with `iommu_platform=on`, which our driver already accepts; the cases must set it, or they test nothing.

- **The attack itself:** a test driver tells a device to write to a page it does not own. With the IOMMU on, the page is unchanged and the access is
  reported. The same test with it off must show the page overwritten, or the test proves nothing.
- After a driver has ended, its device reaches none of its old pages, also when the device could not be reset.
- A device without a driver reaches nothing.
- An interrupt that the device was not given does not arrive.
- Broken and hostile firmware tables; a unit that never confirms.
- The ordinary cases (USB, AHCI, NVMe, virtio, desktop) once more with an IOMMU.

QEMU does not show wrong cache handling or firmware errors. So each step is also run on real machines before it is called done.

### Test machines

What the processor supports, according to Intel's own pages on 2026-12-25. The firmware can still have it turned off.

| Machine | Processor | IOMMU |
|---|---|---|
| Asus mini PC | i5-7200U | Yes [4]. **Best first Intel machine** |
| Asus GL753VD | i7-7700HQ | Yes [5] |
| Asus laptop | i7-8750H | Yes [6] |
| HP 17-ak0xx | AMD E2-9000e | The firmware has an IVRS table |
| Desktop, X570 | Ryzen 7 5700X3D | Not checked |
| ThinkPad | i5-3230M | No (ADR-0022) |
| Surface Pro 2 | i5-4200U or i5-4300U; both were sold | **i5-4200U: no** [7]. i5-4300U: yes [8]. `hwinfo` shows which one it is |

## As built

- **Virtual disks can go past the IOMMU.** Such a device says so itself (it does not offer `VIRTIO_F_ACCESS_PLATFORM`) and takes
  every address as a physical one. An IOVA would then have hit the wrong memory, so the kernel asks the device before its driver gets a buffer,
  uses physical addresses, and logs that it is not protected.
- **All buffers come before bus mastering.** The driver ABI has that rule already, so a domain does not change once it is
  attached, and no unit has to be told about new pages.
- **A shared unit gets no mapping of the frame buffer.** Integrated graphics reads the picture from memory that the firmware reserves
  for it, and that range is kept.
- **An interrupt's entry has the number of its vector.** Each of Toren's interrupts has a vector of its own, so nothing has to be
  handed out, and one page for each unit is enough.
- **Behind an older PCI bridge** the entry takes any device on the buses there, since their messages can arrive with either number
  (VT-d 5.1.1).
- **All I/O APICs must be in the firmware's table,** or no unit checks interrupts: a unit that nobody told us about would silence
  the serial port and the keyboard. Units that only take x2APIC numbers do not check them either. `hwinfo` says why.
- **The pins in use are off while the units change,** and the serial port and keyboard are read once afterwards. A line that
  rose meanwhile would otherwise never rise again.
  Most computers have no COM1, and a port that is not there reads as all ones: that counts as empty (DOS-295, seen on an Asus GL753VD).
- **QEMU does not refuse the old format** (seen in 8.2, and in its source up to 10.2). The code asks for it, and the model in
  `intel.rs` checks that it does. Only a real machine can show that it works.
- **AMD's entries.** All are written as blocked before the unit is turned on, and a detached device goes back to that. Each device has a
  table of interrupts of its own (1 KiB), so the binding to the device comes with it. The message itself is the ordinary one: the unit
  reads the entry's number from the vector's place.
- **What AMD's firmware asks for.** Its table can say that a device needs NMI, INIT and other special messages. Only the I/O APICs and
  timers get them, since a driver could use them against the CPUs. An "exclusion range" is given to the device by its page tables,
  so that nothing goes past them.
- **System management interrupts** pass AMD's units unless a filter of their own is on. It is left as the firmware set it.
- **Pins that go by level** behind AMD's: the kernel ends the interrupt in the I/O APIC itself, since the CPU's message does not always reach it.
  Only touchpads use such pins, and this has not been tried.
- **QEMU's AMD unit** never reports what it stops in 8.2, and looks for devices behind a PCIe port under the wrong number. Both are right in
  10.2, which reports the attack but still not what a detached device tries. And 10.2 lets every device through unless it is started with `dma-remap=on`, and
  the guest cannot see that: Toren then says that the unit is on. The tests set the option.
- **Cost.** Kernel 24 KiB for step 2, 8 for step 1, 4 for step 3 and 8 for step 4 (estimate: Intel 14–22, AMD 10–16). Tables
  with one disk: 32 KiB with Intel's, 44 with AMD's.
- **Groups.** Toren asks PCI Express ports and chips with several functions to send everything up to the IOMMU, those that can
  (Access Control Services [12]). The log names the devices, except bridges, that can still reach each other or look the same to the IOMMU.
  A part that does not say that it sends everything up counts as one that does not, so a group can be larger than needed.  A port may keep to itself what goes between devices below it; those are then one group, apart from its neighbours'. Ports in Intel's
  100 and 200 series, and in 7th generation U and Y processors (and the 6th's, which have the same numbers), are like that and also have the control register at
  another place than the standard, which Intel lists as an error it will not fix. Toren knows them by number (`acs_registers`). Nothing is refused
  yet: that comes with the first card for a virtual machine.
- **Function reset.** A device that does not stop when its driver is gone used to be out of use until restart. If it can reset itself
  (Function Level Reset), the kernel now does that, puts back what the firmware had set up, frees its buffers and lets it have a driver
  again. That also holds without an IOMMU. A device that stops as it should is not reset this way: the reset of its own kind is enough. The
  older variant for conventional PCI (Advanced Features) is not used, since QEMU has no device to try it with. No device's faults in
  this reset are known to Toren.
- **Cost of step 5.** Kernel 8 KiB.

## Alternatives considered

- **Same addresses for the device as in memory.** Simpler, but it tells drivers where memory lies and hides errors.
- **Let unknown devices through and confine only those with a driver.** Fewer surprises at boot, but a forgotten or newly plugged-in
  device is just what should be stopped.
- **Check the addresses in the kernel instead.** Works without an IOMMU, but needs a system call for every request and knowledge of every
  device's format in the kernel. ADR-0026 rules it out.
- **Refuse disk and USB drivers without an IOMMU.** Then the ThinkPad could not run Toren at all.
- **The IOMMU in a process of its own.** That process could reach all memory, so nothing would be gained.

## Consequences and accepted drawbacks

- **There is a gap at boot.** From when Limine turns the firmware's protection off until Toren turns its own on, a device can reach memory.
  No program runs then, but a hostile device that was plugged in from the start could use it. Closing it needs a change in Limine or an
  earlier start in the kernel. `security` must not claim otherwise.
- Protection between two devices in the same group is not promised.
- A device that is itself malicious can lie about its number where the bridges do not check it. The protection is against drivers first.
- What a driver legitimately handles, it can still read and change: the disk driver sees what goes to the disk. That is what
  encryption in TFS is for.
- Wrong firmware tables can stop a device that works today. For that there is the log and `iommu=off`.
- Two hardware designs give two sets of code to keep right.

## Checked against the specifications

Read on 2026-12-25: Intel's 5.20 (April 2026) [9] and AMD's 2.62 (February 2015) [10], and before step 4 also AMD's
3.10 (February 2025) and what changed in 3.11 (April 2026) [11]: nothing that Toren uses. What matters for the code:

- AMD: after a device's entry has changed, the pages of its domain must be forgotten too, also if other devices have the domain. 2.62 did not say so.
- AMD: the unit reads an entry in one piece, so an entry whose last write is the one that opens it is never seen half open.
- Intel, turning on: set the root table, empty the caches unless the unit does that itself (`ESRTPS`), then enable. The interrupt table likewise.
- Intel: old-format interrupts are refused only if `CFI` is 0. Interrupt remapping requires the command queue.
- Intel: when `ECAP.C` is 0 the unit does not see the CPU's caches, so each table that the kernel writes must be flushed to memory.
- Intel: a context entry of the ordinary kind refuses addresses that a device says it has translated itself (fault LCT.5).

Still open: whether AMD's integrated graphics reads the picture through the IOMMU. To be tried on the HP laptop with `iommu=off` at hand.

## Sources (fetched 2026-12-25)

1. Limine, "Disable Intel VT-d and AMD-Vi IOMMUs before kernel entry": <https://iczelia.net/git/limine/commit/db5c4fd991e23e8c3678ddd15dd8f30cec1ce94d>
2. Linux, relaxable RMRRs for USB and graphics: <https://lore.kernel.org/lkml/20190527085541.5294-9-eric.auger@redhat.com/>
3. Linux, x86 IOMMU support: <https://docs.kernel.org/arch/x86/iommu.html>
4. i5-7200U: <https://www.intel.com/content/www/us/en/products/sku/95443/intel-core-i57200u-processor-3m-cache-up-to-3-10-ghz/specifications.html>
5. i7-7700HQ: <https://www.intel.com/content/www/us/en/products/sku/97185/intel-core-i77700hq-processor-6m-cache-up-to-3-80-ghz/specifications.html>
6. i7-8750H: <https://www.intel.com/content/www/us/en/products/sku/134906/intel-core-i78750h-processor-9m-cache-up-to-4-10-ghz/specifications.html>
7. i5-4200U: <https://www.intel.com/content/www/us/en/products/sku/75459/intel-core-i54200u-processor-3m-cache-up-to-2-60-ghz/specifications.html>
8. i5-4300U: <https://www.intel.com/content/www/us/en/products/sku/76308/intel-core-i54300u-processor-3m-cache-up-to-2-90-ghz/specifications.html>
9. Intel VT-d specification: <https://cdrdv2-public.intel.com/919688/D51397-019-vt-directed-io-spec.pdf>
10. AMD I/O Virtualization Technology specification 2.62: <https://kib.kiev.ua/x86docs/AMD/IOMMU/48882-2.62.pdf>
11. The same, 3.10: <https://kib.kiev.ua/x86docs/AMD/IOMMU/48882-3.10.pdf>, and 3.11: <https://kib.kiev.ua/x86docs/AMD/IOMMU/48882-3.11.pdf>
12. PCI-SIG, change notice for Access Control Services, 2006: <https://pdos.csail.mit.edu/%7Esbw/links/ECN_access_control_061011.pdf>. The reset is in section 6.6.2 of the PCI Express specification, which is not public; its registers and the wait of 100 ms were checked against FreeBSD: <https://github.com/freebsd/freebsd-src/blob/main/sys/dev/pci/pci.c>
