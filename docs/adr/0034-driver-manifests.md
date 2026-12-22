# ADR-0034: Driver manifests and a generic driver starter

- **Status:** Proposal
- **Type:** Architecture
- **Supplements:** [ADR-0026](0026-user-space-driver-abi.md), [ADR-0022](0022-driver-strategy.md), [ADR-0030](0030-user-space-process-creation.md), [ADR-0027](0027-app-sandboxing-policy.md)
- **Date:** 2026-12-18

## Context

Drivers already run as user processes with only the grants of ADR-0026, so a bug in one does not
crash the kernel. Adding a driver still means editing kernel code in three places:

* `DriverClass` and `driver_class()` in `kernel/src/arch/x86_64/pci.rs` decide which functions may
  get MMIO, DMA and bus mastering, and `dma_page_limit()` sets the DMA ceiling per class.
* `kernel/src/fs.rs` and `kernel/src/main.rs` name each boot module (`ahci-driver`,
  `nvme-driver`, the USB host driver) and decide when it starts and which endpoints it gets.
* `limine.conf` lists the module.

Two different things are mixed in that code:

1. **Policy:** which program drives which device, which grants it gets, when it starts and what it
   serves. This can live outside the kernel.
2. **Mechanism:** how the kernel stops a device it took away from a driver (xHCI `HCRST`, NVMe
   `CC.SHN`, AHCI reset, PCIe transaction drain, quarantine). `DriverClass` exists because the kernel
   must know how to quiesce a device before it frees DMA pages (ADR-0026, "Driver exit and
   revocation"). This must stay in the kernel.

Owner condition (John, 2026-12-18): this must not weaken the security of the system.

## Decision

### 1. A manifest per driver

Each driver ships as a folder with its binary and a small manifest, in the same plain `key = value`
style as the other configuration files. Exact keys and the wire format come with the implementing
PR and [ABI.md](../ABI.md). It declares:

- **Identity:** name, version, the binary and its SHA-256 hash.
- **Match:** PCI vendor/device ids, or class/subclass/prog-if with a mask. A USB match (class or
  vendor/product) is reserved for USB function drivers served by the USB host driver later.
- **Requests:** which BARs it maps, DMA pages, interrupt vectors, and whether it needs bus mastering
  at all.
- **Services:** which endpoints it serves (`block`, `input-source`, later `net-link`, a driver's offer of
  a network link to `net-service`, [NETWORK.md](../NETWORK.md)) and which it needs.
- **Start:** boot stage (`early` for input and disk before the file service, `normal` otherwise),
  mode arguments, restart policy.

A manifest is a **request, never a grant**, as with app manifests in ADR-0027.

### 2. Who may supply a manifest

Manifests and binaries are only trusted from the **verified system image**: today the boot modules
on the ESP/ISO, later the signed system volume and verified packages. The starter never reads
drivers from a user-writable folder, and no process other than the installer or the package service
can write where it reads. The starter checks each binary against the hash in its manifest before it
asks the kernel for an assignment.

Drivers from outside the system image (a contributor's driver before it is merged, a vendor driver)
come through a verified package. Installing one needs the owner's explicit approval in the trusted
UI (ADR-0025 path), and the approval names the device and the requested grants. Until a package
service exists, the only way in is to merge the driver into the repository, where review happens.

### 3. A kernel ceiling the manifest cannot exceed

The kernel keeps a closed set of **retire profiles** instead of `DriverClass`: what it knows how to
stop. Each profile fixes the highest rights and DMA pages a driver of that kind may get.

- **Device-specific profiles:** today's `Xhci`, `VirtioBlock`, `Ahci`, `Nvme`, with the limits of
  `dma_page_limit()`.
- **Generic PCIe profile (new kernel work):** for functions with Function Level Reset. The kernel
  drains pending transactions and issues FLR on retire. Many new devices (network, audio) can use it
  with no kernel change.
- **No profile:** the function gets configuration reads and, at most, MMIO without bus mastering or
  DMA. If the kernel cannot stop a device, it does not let a driver arm it.

The assignment call carries the manifest's requests. The kernel grants the smaller of the request
and the profile ceiling, and refuses a request for anything the profile does not allow. The kernel
never reads manifests: parsing stays out of ring 0.

**New capability kinds** (a new object type, new rights, a new device-specific profile) still need a
kernel PR reviewed against ADR-0026. A manifest can only choose among kinds the kernel already has.

### 4. The driver starter

A small user-space service, `driver-manager`, replaces the per-driver wiring in `fs.rs` and
`main.rs`. It enumerates functions, matches them against the manifests, asks the kernel for each
assignment and starts the driver with the derived grants (ADR-0030 spawner). It holds the PCI
assignment capability, so it is part of the trusted computing base: keep it small, with no network
and no file access beyond the read-only drivers directory.

- **Matching:** exact vendor/device beats class match. Two manifests at the same level for one
  function is an error: log it and start neither. The owner can disable a driver in system settings
  (ADR-0028), but settings cannot add one.
- **Restart:** after a driver exits, the kernel retires the assignment first (ADR-0026). The starter
  then waits for the retirement (as `fs::wait_retired` does today) and starts a fresh instance with
  a fresh grant, at most 3 times in 60 s with back-off. A quarantined device is not restarted. Its
  clients see a closed endpoint and recover as they do today (GUI-025 for input).

### 5. Security tiers

- **Full:** the IOMMU confines each driver's DMA to its own domain, so a driver from a verified
  package is isolated like any other process.
- **Basic:** DMA drivers are part of the trusted computing base (ADR-0026). Only drivers from the
  system image get bus mastering by default. A packaged DMA driver needs a separate owner approval
  that says plainly that it can read and write all memory on this machine, and `security` lists it.
  Drivers without DMA are unaffected.

### 6. Migration

1. **Build-time table (no runtime parser):** a build step reads `drivers/*/driver.conf` and
   generates the match and start table the kernel uses now. Contributors add a folder instead of
   editing `fs.rs`, and the kernel keeps its current boot order. Retire profiles replace
   `DriverClass` with no change in behaviour.
2. **Generic PCIe profile:** FLR and transaction drain for functions that advertise FLR, with
   self-tests for retire, quarantine and DMA reuse.
3. **`driver-manager` in user space**, after ADR-0030's spawner lands: the kernel starts one
   service instead of each driver, and the generated kernel table goes away.

## Alternatives considered

- **The kernel parses manifests at boot.** It puts a parser for untrusted input in ring 0 and grows
  the kernel with each format change.
- **A drop-in folder anyone can write to (as on many Linux systems).** A program that can write there
  gets a driver with DMA on the next boot. It is rejected because it breaks the owner's condition.
- **Keep the hard-coded wiring.** It works with four drivers but makes every contributor touch kernel
  code and makes review harder as the list grows.
- **Linux-style loadable kernel modules.** They are rejected by ADR-0022: drivers stay out of ring 0.

## Consequences and accepted drawbacks

- A driver contribution becomes a folder plus a manifest. Kernel review is needed only for a new
  retire profile or capability kind.
- `driver-manager` joins the trusted computing base and needs the same review care as the kernel's
  PCI code.
- The generic profile only covers devices with FLR. Others need a kernel profile or run without DMA.
- Matching and start order move from code to data, so a bad manifest can stop a device from working.
  It cannot give a driver more than the kernel ceiling. Boot logs the match decisions, and `hwinfo`
  should show which driver owns each function.
- Third-party drivers outside the image wait for a package service with signatures. This ADR does
  not define one.
