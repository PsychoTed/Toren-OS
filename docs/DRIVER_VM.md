# The driver VM: Linux drivers on the ISO

The main route to hardware support, network cards first: a small Linux guest that is on the ISO with its
drivers and firmware, owns the devices it is given and offers them to Toren. Decided in
[ADR-0022](adr/0022-driver-strategy.md); this file is the work plan. **Toren cannot start Linux yet.** What
exists is the test guest of [ADR-0021](adr/0021-hypervisor-prototype.md) and a Linux guest that works in plain QEMU
(`tools/driver-vm`): there Toren's own network code gets an address and ping answers through it.

## What exists and what is missing

The test guest (`kernel/src/virtual_guest`, feature `hypervisor`, off by default) runs one page of code
on one virtual CPU, on Intel and AMD. A Linux guest needs these things that it does not have:

| Missing | Where | Today |
|---|---|---|
| Guest memory of many pages, with its own nested page tables | kernel | One page, one fixed mapping |
| Start in 64-bit mode (Linux boot protocol) | kernel, vendored `x86_vcpu` | Real mode only. `get_cpu_mode` in the SVM backend also tests bit 13 of the segment attributes, while the VMCB keeps the long-mode bit in bit 9: to be fixed first |
| Timer and interrupts into the guest | kernel (`Host` in `runner.rs`) | Every vLAPIC timer and injection callback answers `Unsupported` |
| Guest runs as an ordinary thread next to everything else, on a machine with several CPUs | kernel | The test requires exactly one CPU online |
| VM and virtual CPU as capabilities, exits handed to user mode | kernel, ABI | Only an in-kernel test may create a guest |
| A virtual machine monitor: loads Linux, answers exits, virtual console and network card | user mode | Nothing |
| A guest image | `tools/driver-vm` | Kernel, init program and Wi-Fi login build and run in QEMU. No firmware yet |
| Handing over a USB device | `xhci-driver`, VMM | The guest's side works (`try-usb.sh`), nothing in Toren |
| IOMMU: DMA and interrupt remapping, function reset | kernel | Tables are found (DMAR, IVRS), nothing is enforced |

The guest keeps x87/SSE only (AVX stays hidden), which 64-bit Linux accepts.

**Size:** the release kernel is 540 KiB, 604 KiB with `hypervisor` (measured on 2026-12-22, main
`3617cca`). The hard limit is 640 KiB, so steps 1 to 3 below probably need a decision about the budget.
Everything that can live in user mode does.

## Steps

Each step ends with something that runs in a test. K = needs the kernel, U = user mode only.

1. **K: a 64-bit test guest in CI.** An experiment on 2026-12-22 showed that plain QEMU, without KVM,
   runs the AMD side of our prototype with nested paging, if the guest starts in 64-bit mode with paging on
   and the TLB flush uses the variant every AMD CPU has (flush by ASID is optional and QEMU lacks it). So
   the VM work can be tested in ordinary CI. The Intel side still needs a real machine.
2. **K: guest memory, timer, interrupts, and a normal thread** on a machine with several CPUs.
3. **K: VM and virtual CPU capabilities** (new ABI, its own ADR): create a VM with a memory object, run a
   virtual CPU until it exits, inject an interrupt. The kernel handles only what must be fast or privileged;
   other exits go to the VMM.
4. **U: the VMM** (`vm-host`): loads the Linux kernel and its initial RAM disk and imitates the few devices
   listed under "What the guest needs". **Goal: Linux boots to our program and it prints its first line.** This
   is the milestone that proves the route.
5. **U: a virtual network card** between the guest and `net-service`, by the same link interface as every other
   driver ([NETWORK.md](NETWORK.md)).
6. **U: USB forwarding.** `xhci-driver` passes the transfers of one chosen device to the guest. First Wi-Fi:
   the Surface Pro 2.
7. **U: choosing a Wi-Fi network** in Settings and at first start.
8. **K: IOMMU** (Intel VT-d, then AMD-Vi): DMA and interrupt remapping, device groups, function reset. Then
   PCIe Wi-Fi and wired cards go to the guest.

Steps 1 to 4 are the risk: nobody has booted Linux on this kernel. No date is promised before step 4 works.

## Which machines it covers

| Machine | What it gets from the VM |
|---|---|
| Virtualization, Wi-Fi or Ethernet on USB | Works after step 6. No IOMMU needed |
| Virtualization and IOMMU, PCIe card | Works after step 8 |
| Virtualization, **no IOMMU**, PCIe card (the i5-3230M ThinkPad) | **Nothing.** Handing over the card would let the guest read and write all memory, so it is refused |
| No virtualization, or turned off in the firmware setup | **Nothing.** Toren can only say so and name the setting |

The last two rows are left with the fallbacks in [NETWORK.md](NETWORK.md): a phone by USB cable, or a native
driver for the wired card.

**Why USB needs no IOMMU:** the guest never gets hardware that can do DMA. The USB controller, its rings and
its buffers stay with `xhci-driver`, which copies each transfer. The guest sees a virtual USB port. Linux
has the guest side already, `vhci-hcd`, with documented messages (USB/IP: submit, complete, unlink), so no
Linux driver has to be written. To be proven: speed, and that the forwarder refuses anything but that one
device.

The Surface Pro 2's Marvell 88W8797 is such a device (`1286:2043` on our machine; Linux `mwifiex_usb`,
firmware `mrvl/usb8797_uapsta.bin`). The same chip carries Bluetooth, so both follow to the guest.

## What the guest needs from the VMM

Tried on 2026-12-22 with QEMU's `microvm` machine, by taking devices away until Linux stopped:

* **Needed:** 64 MiB of memory (32 MiB was enough for the QEMU test kernel, 24 was not), a local APIC with its
  timer, an I/O APIC, `virtio` devices in memory-mapped form (named on the kernel command line) and a way to
  print (a 16550 serial port here).
* **Not needed:** a PCI bus, ACPI tables, firmware, the old interrupt controller and timer (PIC, PIT), a
  real-time clock.
* **Then the VMM must say how fast the clock is** (`tsc_early_khz=` on the command line). Without it and
  without the PIT, Linux finds no clock and hangs.
* In at least two of four such runs Linux rejected the APIC timer after checking it
  ("disabled due to verification failure") and went on without. QEMU's emulated clock may be the cause. To be
  looked at with the TSC deadline timer, which needs no such check.

## The guest image

The recipe is in [`tools/driver-vm`](../tools/driver-vm/README.md): configuration, init program and build
scripts, all our own files. Linux itself is downloaded unmodified and checked; no Linux code is in this
repository.

* **Kernel:** our own small configuration, everything built in, no loadable modules. The trial uses 7.0. A
  release needs a long-term version (6.18 has long support) with its fixes.
* **No IP in the guest.** Linux is built without TCP/IP: it only passes whole Ethernet frames between the
  card and Toren, which uses the card's hardware address as its own. That removes a large part of what
  could be attacked, and the guest has no address on the network.
* **User space:** one program of ours, plus the Wi-Fi login program. No shell, no package manager, no disk.
* **Wi-Fi login:** `wpa_supplicant` 2.11, because it needs neither D-Bus nor the kernel's own cryptography, as
  `iwd` does. Toren sends a network's name and password over a `virtio` port and hears back: joined, wrong
  password, or not found. WPA3 is used where the network has it, otherwise WPA2; WEP and TKIP are refused.
  Login messages (EAPOL) stay in the guest. **Tried on 2026-12-22** (`try-wifi.sh`) against an access point
  imitated by Linux: both kinds of login, right and wrong passwords, then an address and 20 ping answers for Toren's
  network code. Not tried: a real Wi-Fi card, an open network, company logins (802.1X, not supported). A list of
  networks to choose from is still missing (step 7).
* **USB devices** arrive through `vhci-hcd`, over a local socket and a `virtio` console port, so it works without
  IP. **Tried on 2026-12-22** (`try-usb.sh`): an imitated USB network adapter outside the guest, which plays
  the part of `xhci-driver`, is found by Linux's own driver, and Toren's network code gets an address and 20 ping
  answers through it. No real device has been forwarded yet, and a Wi-Fi card asks for more: it loads
  its firmware over USB.
* **Firmware:** unmodified files from `linux-firmware`, next to the kernel and never built into it (MediaTek's
  terms forbid that).
* **The same bytes every time:** kernel and RAM disk were built twice in different directories with identical
  results (same compiler). Anyone can check that the published source gives the published image.

Measured on 2026-12-22:

| Part | Size |
|---|---|
| Kernel with eight USB network drivers | 2.2 MB |
| RAM disk with the init program | 0.2 MB |
| Wi-Fi login program, compressed | 2.4 MB, most of it unused parts of OpenSSL; can probably shrink |
| Firmware those drivers can ask for, compressed | 1.9 MiB, without the Atheros file (not found in the maker's package) and the radio rules table |
| **Guest for Wi-Fi on USB** | **about 7 MB** |
| Firmware for *all* Wi-Fi cards, whole Ubuntu packages | 195 MiB (Intel 97, Qualcomm 47, MediaTek 27, Broadcom 11, Marvell 7, Realtek 7) |

So the first step costs the ISO almost nothing. The large number belongs to PCIe cards (step 8), and even
there the packages hold several versions of many files. Time from start to our first line: about 2 s in QEMU
without hardware virtualization. How it is on real hardware is not measured.

* **Updates:** the guest is part of the system image and is signed and replaced with it (0.8). Linux Wi-Fi bugs
  are found often, so the image must be rebuilt without waiting for a Toren release.

### Licenses

* **Linux and the GPL:** the guest is a separate program (ADR-0022 section 7), but whoever hands out the
  binary must also hand out its source. Each release therefore publishes, next to the ISO, the exact kernel
  source, our configuration, our patches if any and the build script. That is a duty for every published ISO.
* **The login program:** `wpa_supplicant` is BSD, OpenSSL is Apache-2.0. `libnl` and the C library are LGPL and
  linked in statically, so a release must also let others link the program again with their own version of
  them; publishing the source and the build script is meant to cover that, to be settled before the first release.
* **Firmware:** the terms that `linux-firmware` carries for Intel, Realtek and Marvell allow passing on the
  unmodified file with its notice and forbid reverse engineering. Intel and Realtek limit their *patent*
  license to use with an operating system under an OSI-approved license, which Linux and Toren are.
  Qualcomm, MediaTek and Broadcom also allow passing the files on, for use with their own chips only.
  MediaTek adds: not as part of the kernel. Broadcom and the newer Qualcomm terms want the agreement itself
  to come along, and Broadcom's names countries that it may not be exported to. Every file is listed in
  [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md). (Read by an engineer, not a lawyer.)

## What the guest can and cannot do

* It is **untrusted**. It cannot reach Toren's memory, files, screen or other devices.
* It sees the network traffic that passes through it, as any access point does. TLS in the programs protects the
  content.
* **It learns the Wi-Fi password** of the networks it joins, because the login happens in it. Toren stores the
  password and hands it over for one network at a time.
* If it crashes, the network is gone until it is started again. Nothing else is affected.

## Sources (read 2026-12-22)

* Code: `kernel/src/virtual_guest/runner.rs`, `kernel/third_party/x86_vcpu/src/svm/vcpu.rs` in this repository.
* Guest needs: [Firecracker's kernel policy](https://github.com/firecracker-microvm/firecracker/blob/main/docs/kernel-policy.md).
* USB/IP: <https://docs.kernel.org/usb/usbip_protocol.html>.
* Surface Pro 2 Wi-Fi: <https://bugs.launchpad.net/ubuntu/+source/linux/+bug/1319366>.
* Firmware sizes: package lists of `resolute` on <http://archive.ubuntu.com/ubuntu/>.
* Firmware terms:
  [Intel](https://kernelsources.org/source/xref/freebsd/sys/contrib/dev/iwlwififw/LICENCE.iwlwifi_firmware?a=true),
  [Realtek](https://src.oper.io/linux/linux-firmware.git/tree/LICENCE.rtlwifi_firmware.txt?h=20230117),
  [Marvell](https://scancode-licensedb.aboutcode.org/marvell-firmware).
* Qualcomm, MediaTek and Broadcom terms: the license files in Ubuntu 26.04's `linux-firmware-*` packages.
* GPL duties: [GPLv2 howto](https://landley.net/kdocs/pending/gplv2-howto.html).
