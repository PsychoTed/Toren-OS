# The driver VM: Linux drivers on the ISO

The main route to hardware support, network cards first: a small Linux guest that is on the ISO with its
drivers and firmware, owns the devices it is given and offers them to Toren. Decided in
[ADR-0022](adr/0022-driver-strategy.md); this file is the work plan. **None of it is built yet** beyond the
test guest of [ADR-0021](adr/0021-hypervisor-prototype.md).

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
| A guest image | build | Nothing |
| Handing over a USB device | `xhci-driver`, VMM | Nothing |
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
4. **U: the VMM** (`vm-host`): loads a Linux kernel and its initial RAM disk, minimal virtual hardware
   (console, `virtio-net`, no PCI bus, no firmware). **Goal: Linux boots to a program of ours and prints a
   line.** This is the milestone that proves the route.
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

## The guest image

* **Kernel:** a long-term Linux release, our own small configuration, no modules that no listed device needs.
  Built from unmodified source in a repository of its own, not in this one.
* **User space:** one small program of ours plus the Wi-Fi login program (`iwd` or `wpa_supplicant`, chosen
  at step 6). No shell, no package manager, no disk.
* **Firmware:** unmodified files from `linux-firmware`.
* **Size:** the firmware decides it. Ubuntu 26.04's packages, compressed, on 2026-12-22:

  | Wi-Fi firmware | MiB |
  |---|---|
  | Intel | 97 |
  | Qualcomm/Atheros | 47 |
  | MediaTek | 27 |
  | Broadcom | 11 |
  | Marvell | 7 |
  | Realtek | 7 |
  | **All** | **195** |

  Those packages keep several versions of many files, and some hold more than Wi-Fi, so the real need is
  lower. The image has one file per maker, and only the one for the machine is loaded.
* **Updates:** the guest is part of the system image and is signed and replaced with it (0.8). Linux Wi-Fi bugs
  are found often, so the image must be rebuilt without waiting for a Toren release.

### Licenses

* **Linux and the GPL:** the guest is a separate program (ADR-0022 section 7), but whoever hands out the
  binary must also hand out its source. Each release therefore publishes, next to the ISO, the exact kernel
  source, our configuration, our patches if any and the build script. That is a duty for every published ISO.
* **Firmware:** the terms that `linux-firmware` carries for Intel, Realtek and Marvell allow passing on the
  unmodified file with its notice and forbid reverse engineering. Intel and Realtek limit their *patent*
  license to use with an operating system under an OSI-approved license, which Linux and Toren are.
  Qualcomm, MediaTek and Broadcom are still to be read. Every file is listed in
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
* GPL duties: [GPLv2 howto](https://landley.net/kdocs/pending/gplv2-howto.html).
