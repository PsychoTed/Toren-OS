# The driver VM: Linux drivers on the ISO

The main route to hardware support, network cards first: a small Linux guest that is on the ISO with its
drivers and firmware, owns the devices it is given and offers them to Toren. Decided in
[ADR-0022](adr/0022-driver-strategy.md); this file is the work plan. **Toren is
online through Linux's drivers: in QEMU for a USB network adapter, and on a Surface Pro 2 for its Wi-Fi card** ("Wi-Fi"
below). No real USB adapter has been tried yet. The ordinary ISO has it, and the installer puts it on the disk.

## What exists and what is missing

A program with the right capability can run a guest with one CPU and up to 192 MiB, on Intel and AMD
(`kernel/src/virtual_guest`, feature `hypervisor`, on by default since 2026-12-23; [ADR-0044](adr/0044-virtual-machine-capability.md)).
A Linux guest needs these things that Toren does not have:

| Missing | Where | Today |
|---|---|---|
| A guest image | `tools/driver-vm` | Kernel, init program and Wi-Fi login build and run in QEMU. `fetch-firmware.sh` gets the firmware for the Surface Pro 2's Wi-Fi |
| Handing over a real USB device | `xhci-driver` | Works with QEMU's network adapter and the Surface Pro 2's Wi-Fi; 721 other adapters are known but not tried ("USB devices" below) |
| IOMMU: DMA and interrupt remapping, function reset | kernel | DMA and interrupts are checked for Toren's own drivers, with Intel's and AMD's. Groups are known and a stuck device is reset. Network cards are lent ([ADR-0067](adr/0067-lending-a-network-card-to-the-driver-vm.md)) |

The guest keeps x87/SSE only (AVX stays hidden), which 64-bit Linux accepts.

**Size:** the release kernel is 672 KiB, and 616 KiB without `hypervisor` (measured on 2026-12-23). The hard limit went
from 640 to 768 KiB for it (decided by John 2026-12-22), so that other kernel work has room. It has been 850 KiB since 2026-12-29.
Everything that can live in user mode does.

## Steps

Each step ends with something that runs in a test. K = needs the kernel, U = user mode only.

1. **K: a 64-bit test guest in CI. Done.** The test guest starts in 64-bit mode with paging on, as Linux
   does, and CI runs it with QEMU's emulated AMD virtualization (`make test-virtual-guest-emulated`). The
   Intel side still needs a real machine.
2. **K: guest memory, timer, interrupts, and a normal thread** on a machine with several CPUs. **Done.**
3. **K: the VM capability. Done** ([ADR-0044](adr/0044-virtual-machine-capability.md), three calls in
   [ABI.md](ABI.md)): create a VM with memory objects, run its CPU until it exits, send it an interrupt. The
   kernel handles only what must be fast or privileged; other exits go to the VMM.
4. **U: the VMM** (`user/vm-host`): loads the Linux kernel and its initial RAM disk and imitates the few devices
   listed under "What the guest needs". **Done in QEMU:** Linux boots to our program, which prints its first
   line (the cases `driver-vm` and `driver-vm-usb` of `make test`, with emulated virtualization; `make test-driver-vm` on a machine with KVM). On an Intel i5-3230M
   (Toren in KVM) it takes 4.4 seconds. It was 12 until `vm-host` answered for an old clock that Linux waited for.
5. **U: a virtual network card** between the guest and `net-service`, by the same link interface as every other
   driver ([NETWORK.md](NETWORK.md)). **Done:** `vm-host` offers the card to `net-service` when the guest reports a real
   one.
6. **U: USB forwarding.** `xhci-driver` passes the transfers of one chosen device to the guest. First Wi-Fi:
   the Surface Pro 2. **Done in QEMU** with its USB network adapter (`driver-vm-usb` in `make
   test`): an ordinary boot of Toren gets an address through Linux and ping answers, also after the
   adapter was unplugged and plugged in again. The same path has carried a real Wi-Fi card with its firmware. Left: a
   real USB adapter.
7. **U: choosing a Wi-Fi network** on the desktop and at first start. **Begun:** the shell's `wifi` joins a network by name
   ("Wi-Fi" below), tried in QEMU with an imitated access point (`make test-driver-vm-wifi`). It remembers
   those the user wants remembered (ADR-0048). `wifi --scan` lists those in reach. **The desktop** does the same from the
   network icon in its tray (`make test-driver-vm-wifi-panel`). Left: first start.
8. **K: IOMMU** (Intel VT-d, then AMD-Vi; design in [ADR-0062](adr/0062-devices-reach-only-their-drivers-memory.md)): DMA
   and interrupt remapping, device groups, function reset. Then
   PCIe Wi-Fi and wired cards go to the guest ([ADR-0067](adr/0067-lending-a-network-card-to-the-driver-vm.md)). The guest has drivers for wired cards from Intel and
   Realtek (`tools/driver-vm/pci.config`). **Done in QEMU** with an imitated Intel card ("Network cards on PCI" below).
   Left: Wi-Fi cards, and real machines.

What is left of the risk: Linux in Toren directly on real processors, tried on one (a Surface Pro 2 with an Intel CPU), and
the speed of USB forwarding.

## Which machines it covers

| Machine | What it gets from the VM |
|---|---|
| Virtualization, Wi-Fi or Ethernet on USB | Works after step 6. No IOMMU needed |
| Virtualization and IOMMU, PCIe card | Works after step 8 |
| Virtualization, **no IOMMU**, PCIe card (the i5-3230M ThinkPad) | Works, with less protection: a guest that has been taken over could reach all memory through the card. The user is told and can turn the card off ([below](#less-protected)) |
| No virtualization, or turned off in the firmware setup | **Nothing.** Toren can only say so and name the setting |

The last two rows are left with the fallbacks in [NETWORK.md](NETWORK.md): a phone by USB cable, or a native
driver for the wired card.

**Why USB needs no IOMMU:** the guest never gets hardware that can do DMA. The USB controller, its rings and
its buffers stay with `xhci-driver`, which copies each transfer. The guest sees a virtual USB port. Linux
has the guest side already, `vhci-hcd`, with documented messages (USB/IP: submit, complete, unlink), so no
Linux driver has to be written. How it is done: "USB devices" below. To be proven: speed.

The Surface Pro 2's Marvell 88W8797 is such a device (`1286:2043` on our machine; Linux `mwifiex_usb`,
firmware `mrvl/usb8797_uapsta.bin`). The same chip carries Bluetooth, so both follow to the guest.

## What the guest needs from the VMM

Tried on 2026-12-22 with QEMU's `microvm` machine, by taking devices away until Linux stopped:

* **Needed:** 64 MiB of memory, and 96 with more than one card (32 MiB was enough for the QEMU test kernel, 24 was not), a local APIC with its
  timer, an I/O APIC, `virtio` devices in memory-mapped form (named on the kernel command line) and a way to
  print (a 16550 serial port here).
* **Not needed:** a PCI bus, ACPI tables, firmware, the old interrupt controller and timer (PIC, PIT), a
  real-time clock.
* **Then the VMM must say how fast the clock is** (`tsc_early_khz=` on the command line). Without it and
  without the PIT, Linux finds no clock and hangs.
* **The hypervisor must be one that Linux knows**, or it turns the x2APIC off and crashes. Ours says KVM in
  CPUID and offers none of KVM's features.
* **On an Intel CPU, `IA32_MISC_ENABLE` must be readable.** Linux reads it before it can handle an exception, so a
  refused read ends the guest without a word. AMD CPUs do not have it, and Linux does not ask there.
* In at least two of four such runs Linux rejected the APIC timer after checking it
  ("disabled due to verification failure") and went on without. QEMU's emulated clock may be the cause. Our APIC
  offers only the TSC deadline mode, which needs no such check.

## When the guest runs

`vm-host` starts with Toren, but the guest and its 64 MiB only when `xhci-driver` offers a device or somebody names a
Wi-Fi network. From then on it runs until Toren restarts, or until it ends (below). Until then `wifi` says that there is no card. What
Linux prints goes to the hardware log (`log hw`), which also gets the latest 32 KiB from a time when it was turned off.
Half of each network address, and USB serial numbers, are replaced with `x`. On the screen it comes only if the guest ends by itself. On a machine
without virtualization `vm-host` does not start, and the USB driver uses the adapters it can itself.

**When Linux ends, it is started again**, as long as Toren runs (DOS-344): three times in a row at once, and after that with a pause first,
10 seconds and then twice as long each time, up to five minutes. A Linux that has run for ten minutes starts from the beginning. The kernel starts a new `vm-host`, and the log says
`Driver VM: ended (...); starting it again`. The programs at the other end of its links (`xhci-driver`, `net-service`)
look every two seconds whether it still runs, with a `notify_signal` that signals nothing. So Toren says that there is
no network instead of waiting for one, and the USB driver offers its device to the new guest. A Wi-Fi network that is
remembered on the disk is joined again. Any other went with the old guest, password included: `wifi` then says that
Linux ended and that the network has to be named again. During a pause there is no network through Linux.

## USB devices

`xhci-driver` hands over one device, and only one whose vendor and product are on a list ("Which USB adapters" below). An
adapter that Toren has a driver for it keeps itself, and without a guest on the boot medium it hands over nothing.

```text
Linux: driver, vhci-hcd -- init program -- virtio port `usb` | vm-host -- user/usb-link.rs -- xhci-driver -- device
                                                        guest | Toren
```

* **`vm-host` only carries bytes.** The messages are USB/IP; `xhci-driver` reads them. The parser never touches the
  controller and has tests with arbitrary input (`forward.rs`); the controller's side is
  `target/endpoint0/forward.rs`.
* **The guest names an endpoint and a length, never an address.** Every byte is copied through a buffer of the USB
  driver: 64 KiB for each of the first three endpoints that receive bulk data, and one page for each other. An endpoint that the device does not have is answered with an error, and a message
  that makes no sense ends the connection.
* **Three requests are more than data:** choosing a configuration, choosing an interface's setting and clearing a halted
  endpoint. For them the driver also tells the controller to start those endpoints over, as the device does. Setting the
  address is refused: the address is Toren's.
* **A closed port means unplugged.** The init program closes its end too, and only then does the next device come.
* **A new guest gets a new device.** When the guest has ended or broke the protocol, `xhci-driver` resets the device's port, on
  the controller or on a hub, and finds the device again. It would otherwise still have in it what the last Linux told it (DOS-342).
* **A USB driver that is started again** (`log save`) offers its device anew. `vm-host` knows the driver by the badge of
  its capability, and unplugs the old device first.

Limits today: one device at a time; bulk, interrupt-in and control transfers; one transfer on each endpoint at a time, of
at most 64 KiB in and 4 KiB out for bulk data, and 1 KiB of control data to the device. A control request that the
device does not answer holds up the keyboard on the same controller for up to two seconds. USB 3 speed is written but not
tried: QEMU's network adapter has USB 2 speed at most.

In QEMU with emulated virtualization and one CPU, ping took 7 to 26 ms this way, against 0.6 ms with Toren's own driver
for the same adapter. Nothing waits for a clock there: the answer passes the guest in four steps of 1 to 4 ms, which is
computing time on the emulated CPU. On the i5-3230M, with Toren itself in a virtual machine, it took 15 to 32 ms.

**QEMU without KVM could end the guest** under load, and the network with it (DOS-259, DOS-288). The error is QEMU's
(seen in 10.2.0; 8.2.2 shows the same symptoms): when any CPU loads floating point registers, `cpu_clear_ignne` reads
and writes back flags that belong to the first CPU, without a lock. If the first CPU enters or leaves a guest at that
moment, the flag for nested paging gets its old value back: the guest goes on without its nested page tables, or the
host with them. Toren therefore runs guests on another CPU than the first when it sees that emulator (CPUID leaf
0x40000000 says `TCGT`) and has more than one CPU. With a flood of packets to the USB adapter, on four QEMU at a time, 3
of 4 guests ended within two minutes on a QEMU with tracing built in; none of 4 did in four minutes with only the error
in QEMU corrected, and none of 4 with an uncorrected QEMU and Toren's change. Real CPUs and KVM do not have the error.

### Which USB adapters

The list is `user/xhci-driver/src/adapters.rs`: the numbers that these drivers know in Linux 6.18. It is a list and no guess
from the device's class, because a fingerprint reader or a security key also calls its class its maker's own, and must
never reach Linux.

| Kind | Linux drivers | Tried |
|---|---|---|
| Wired, Realtek RTL8152 to RTL8156 | `r8152` | no |
| Wired, ASIX | `asix`, `ax88179_178a` | no |
| Wired, Microchip LAN75xx, LAN95xx, LAN78xx | `smsc75xx`, `smsc95xx`, `lan78xx` | no |
| Wired, Aquantia AQC111 and Davicom DM9601 | `aqc111`, `dm9601` | no |
| Wi-Fi, Marvell 88W8797 | `mwifiex_usb` | Surface Pro 2, 2026-12-22 |
| Wi-Fi, Realtek | `rtl8xxxu`, `rtw88` | no |
| Wi-Fi, Ralink and MediaTek | `rt2800usb`, `mt7601u`, `mt76x0u`, `mt76x2u`, `mt7921u` | no |

"No" means that Linux's own driver and its firmware are in the guest, and that nobody has seen it work in Toren. What does not
work or is left out:

* **Adapters that first show up as a CD with Windows drivers,** until something tells them to change over. Nothing in Toren does.
* **Adapters whose description is longer than 1024 bytes.**
* **Realtek's Wi-Fi 6 and 7 (`rtw89`), MediaTek's Wi-Fi 7 (`mt7925u`) and Atheros (`ath9k_htc`):** their firmware is not in the guest.

## Network cards on PCI

The kernel lends the network cards that qualify to the guest, up to four,
and the guest starts at boot with its 64 MiB ([ADR-0067](adr/0067-lending-a-network-card-to-the-driver-vm.md)).

* **Linux uses the card's registers directly.** The card reaches the guest's memory at the guest's addresses, and nothing else, if an IOMMU shields it.
* **Linux never sees the card's real configuration.** `vm-host` imitates a small PCI bus with a host bridge and the card
  (`user/vm-host/src/pci.rs`), or the cards; what Linux writes there changes the imitation only. The kernel catches the card's interrupt, and `vm-host` passes
  it on with the number that Linux chose.
* **The card is reset** before Linux gets it and when Linux is gone, by itself or, when it cannot, through the port that it alone is behind. A card that ignores that or has no such port
  is only stopped, and what a guest loaded into it stays until the computer is switched off ([ADR-0067](adr/0067-lending-a-network-card-to-the-driver-vm.md), section 4). The guest's memory is held until then, whatever becomes of `vm-host`.
* **What the card can reach without passing the IOMMU** is named in the log and in `hwinfo`. Other lent cards do not count: the same Linux has them.
* `hwinfo` says why a card is not lent, and the log which device is in the way. If the reset failed, `log hw all` has the card's registers
  from before and after it.
* A network card that nobody else has is used like the one on USB: the same frames, the same link to `net-service`.

### Less protected

A card is lent also where nothing shields it fully (ADR-0067, the amendment). The installer says so and asks; the network panel on the desktop, `security` and `hwinfo` show it.

* **No IOMMU for the card:** it uses real addresses. The guest's memory is then 64 MiB that the kernel has set aside below 3.25 GiB, at the same address
  inside the guest (`guest-memory`; `user/vm-host/src/boot.rs` puts Linux there), except for the first MiB. It is kept for the next guest and never given back.
* **An IOMMU, but another device in use beside the card, or interrupts that nobody checks:** the memory is as shielded as otherwise.
* **`cards = "shielded"`** in `toren/boot.conf`, or `cards=shielded` on the boot line: such a card is not lent, and `hwinfo` says why. A device that the card
  can reach and the card are then not in use at the same time. The user can change it while Toren runs: if that means other cards, `vm-host` ends and starts again with those
  (`protection_set`, `set_only_shielded` in `kernel/src/virtual_guest/host.rs`), and this does not count toward the restarts after failures.

### The lists of devices

`tools/driver-vm/devices/` has a list for each guest: the PCI devices that its drivers take. `tools/driver-vm/device-list.py` makes them from the tables that
Linux's build leaves, and GitHub checks that they are what the built guest says. So a card is added by adding its driver to the guest's configuration, never by writing its number. `rules.txt`
holds the exceptions with their reasons: cards whose firmware the guest lacks, for example.

`user/toren-drivers` looks a device up in them. The system has all three
lists as the boot module `driver-list`, and the kernel looks each network card, sound controller and graphics card up in it once, when it starts. **Only a card in the
list goes to a guest.** One that is not in it shows as a device without a driver. Without a list that can be read, no card goes to any guest, and the kernel says so.

The list decides what would work, never what is safe. That stays in the kernel: which kinds of devices can be lent at all, the resets and the shielding
([ADR-0067](adr/0067-lending-a-network-card-to-the-driver-vm.md)), which sound controllers it can stop itself, and up to which NVIDIA card it knows the registers that no guest may reach.

The list is the one of the sources, and the guest the one that `image.txt` names. When a new guest gets or loses a driver, the two differ until `image.txt` has the
new guest. Then a card is lent in vain, or not yet, and nothing worse.

### Driver packages

A guest does not have to be in the system: it can be fetched later as a driver package (ADR-0071, section 3). `tools/driver-vm/packages/`
says what each package consists of, and `tools/driver-vm/package-list.sh` makes the boot module `driver-packages` from that and the lists of devices. So the system knows, signed
with it, which cards a package would drive, and the length and SHA-384 of each file.

The kernel (`kernel/src/virtual_guest/packages.rs`) gives each card at most one package: that of the first in the list which has a driver for it, and none when the system has a guest of
its own for that card. A package only ever gets its own cards. A program with the capability `driver-packages` hands in the files with the system call `driver_package`
([ABI.md](ABI.md), 67). The kernel copies them, checks its copy against the list, and starts `vm-host` with it, by the same rules as for the system's own guests: kinds, reset, shielding.

**What fetches them** is the service `driver-service` (`user/driver-service`), which runs only when a device here needs a package. It

1. looks in `/system/drivers` on Toren's disk. A file counts only with the right SHA-384, each time;
2. fetches what is missing from the release of that name on Toren's GitHub page, when there is a network and room on the disk. Without a disk of Toren's own, as on a stick that only tries Toren, it fetches
   nothing. An attempt that failed is repeated after 15 seconds, then after longer and longer pauses, at most an hour, and without a network at most two minutes;
3. hands the files to the kernel, which checks its own copy.

The user decides whether anything is fetched: with a box in the installer, which is ticked and only there when a device needs a package, and in Settings, Drivers, which also shows how
far it is. On a computer where nobody was asked, because it was installed before a package for it existed, the desktop says that a driver is fetched from GitHub and where to
turn that off, and it begins 20 seconds later. Turning it off stops what is under way, and keeps what is there. A later
version of a package replaces the files, but those that the system in the other slot used stay, so that a return to it does not need a network.

If the computer stops, or is turned off, within 20 seconds after a package was started, the package is not started again by itself: Settings says why, and has a button to try again. The same goes for
one whose guest has failed three times in a row.

Not done: the same files from a USB stick, for a computer without a network, and firmware in parts.

What a guest that starts so late is connected to:

| Kind | Programs' way to it | Before it starts, and after it has failed |
|---|---|---|
| Graphics | The endpoint `graphics` is made when Toren starts, if a card here has a package. So the shell has the way to it from the beginning | Calls fail at once (`PEER_DEAD`), since nobody can receive them, and programs draw without the card. A later start uses the same endpoint |
| Sound, network | Cannot be packages yet: the sound service only starts together with the guest in the system. Lists with them are refused, except in the tests | |

Each guest is started again when it ends, at most three times in a row. Then the card is reset and nobody has it, and the memory of the files is given back. A second NVIDIA card's other functions, its
sound and its USB-C port, stay with Toren's own drivers until the package is started: nobody knows whether it ever is. If one of them is in use then, the
package is refused, and `hwinfo` names it. From the start until the package has failed they are not given out.

### Which cards

| Maker | Linux driver | Tried |
|---|---|---|
| Realtek 1 to 10 Gbit | `r8169` | RTL8168H in an Asus GL753VD, 2026-12-27 |
| Intel 1 and 2.5 Gbit | `e1000e`, `igb`, `igc` | `igb` in QEMU |
| Intel 10 Gbit | `ixgbe` | no |
| Aquantia and Marvell 1 to 10 Gbit | `atlantic` | no |
| Atheros and Killer | `alx`, `atl1c` | no |
| Marvell Yukon 2 | `sky2` | no |

"No" means that Linux's own driver is in the guest, and that its source needs nothing that the imitated bus lacks (one old
revision in `atl1c` wants to change a setting that it cannot reach). Nobody has seen it work in Toren. Left out:

* **Broadcom (`tg3`, `bnx2`) and Nvidia (`forcedeth`)** write settings to the card's real configuration, which the guest cannot reach.
* **Cards that only have the old kind of interrupt** (Intel's `e1000`, Realtek's RTL8139, Atheros' `atl1e`): Toren needs MSI.
* **Server cards above 10 Gbit.**

**Built-in Wi-Fi** is lent when it is from Intel, Realtek, MediaTek, Qualcomm Atheros or, for some cards, Broadcom. The guest has the drivers `iwlwifi`, `rtw88` (8723DE,
8821CE, 8822BE, 8822CE), `mt76x2e`, `mt7921e`, `ath9k` (Atheros' Wi-Fi 4 cards) and `ath10k` (QCA6174, QCA9377 and others with Wi-Fi 5),
and `brcmfmac` (Broadcom's BCM4350, 4356, 4358, 43567, 43570, 43602, 4366, 4371 and 54591).
Tried, each with the IOMMU on and off: Intel's 7265 in an Asus GL753VD and Realtek's 8723DE in an HP with AMD's E2-9000e, 2026-12-28. Of the Atheros and Broadcom cards nobody has tried any. If you have one: `wifi`
and `hwinfo` say what became of it, and a hardware log (`log save`) of the start tells the rest. Left out:

* **Qualcomm's Wi-Fi 6 and 7 (`ath11k`, `ath12k`):** the driver reads from the configuration where the card is to send its interrupts and tells
  the card itself. The imitated configuration has another address than the real one.
* **Broadcom's other cards:** those of Wi-Fi 4 and older (`brcmsmac`, `b43`) have drivers that only use the old kind of interrupt, the BCM4360 has no free driver,
  and for those in Apple's newer computers only Apple has the firmware. Some tablets with a BCM4356 also need a file of settings for their own board, which the
  guest does not find. For the cards that are lent, two registers of the real configuration are passed on (ADR-0067).
* **Atheros' oldest cards (`ath5k`):** the driver only uses the old kind of interrupt. `ath9k` does too unless told otherwise, so `vm-host` starts Linux with
  `ath9k.use_msi=1`.

**Firmware.** What wired cards and USB adapters need is in the guest's RAM disk. For built-in Wi-Fi it is 22 MB packed, for about 60
kinds of cards, and does not fit into the guest's memory. So it stays outside, in the archive `driver-vm-firmware`: Intel's cards from
the 1000 to the BE200, MediaTek's MT7922, and what `ath10k` and `brcmfmac` drive. When a driver asks for a file that Linux does not find, the init program
(`init/src/firmware.rs`) asks for it by name through the virtio port `firmware`, `vm-host` (`src/firmware.rs`) sends it, and the init program
unpacks it for the driver. Neither side has a list of cards. `vm-host` reads the archive where the boot loader put it, without a copy.

**With several cards** Linux passes on the frames of one: a wired one with a cable, then a Wi-Fi card that has joined a network, then the others. Of equal
ones it keeps the one it has. Of several Wi-Fi cards only the one it has had the longest joins networks; the others are left
alone. Each card has its own address, so Toren asks for a new one when the card changes.

## Wi-Fi

```text
wpa_supplicant -- init program -- virtio port `wifi` | vm-host -- user/wifi-protocol.rs -- shell, desktop
                                               guest | Toren
```

`wifi <network>` asks for the password, `wifi` says what became of it, and `wifi --leave` leaves. `wifi --list` names the
remembered networks and `wifi --forget <network>` removes one. The kernel gives the endpoint `wifi` to the shell and to the
desktop's compositor (ABI `desktop-wifi`), to nobody else, and only when the boot medium has a guest.

**On the desktop** the network icon in the tray shows the state: a cross without a network, dots while joining, nothing beside
it when joined, and a question mark when no card is known. A click opens a panel with the networks in reach. One that is
remembered or open is joined at once, and any other asks for its password there. A box beside the password, chosen from the start,
says if the network is to be remembered (Tab or a click changes it). It is remembered once it is joined, also if the panel is closed by then. While a wired card with a cable carries the traffic, the panel and `wifi` say so. It also searches again and disconnects. Hidden networks, and forgetting one, need the shell's `wifi`.

* **The compositor draws the panel and takes its keys,** so no program can read the password. It lies above every window, has
  the fixed colours and the mark `System` of a trusted surface, and closes when the secure attention key is pressed. A program
  can still draw something like it inside its own window: what tells the real one is that it hangs under the tray's icon,
  outside every window.

* **The password goes from the shell or the panel to `vm-host` to the guest,** and `net-service` never sees it. The shell shows a star
  for each character and does not put it in its history. Our programs overwrite their copies once it is passed on; the
  copies the kernel makes on the way (console keys, messages) are not overwritten. The test looks for it in the log.
* **Remembered networks** ([ADR-0048](adr/0048-remembered-wifi-networks.md)): after a login the shell asks if the network is
  to be remembered; the panel has a box for it beside the password. `vm-host` keeps it in `/system/secrets/wifi`, which only it can reach, and joins the one used last after
  the next start. Another one is tried when that is not in reach. On a disk that is not
  encrypted `tfs-server` encrypts that file itself, but with a key that lies on the same disk: **whoever takes the disk can read the
  password**, and the shell and the panel say so before the user answers. No call gives a password back. Without a disk, as when Toren runs from the
  installation image, nothing is remembered.
* **The name of a network is called out only when the user says that it is hidden** (`wifi --hidden <network>`), because
  everybody nearby can hear it. All others are only listened for. Toren remembers which are hidden.
* `wifi --scan` lists the networks in reach, the 32 strongest, with their strength. Whoever has an access point nearby
  chooses its name and the list comes through Linux, so `vm-host` checks its form and the shell shows no control
  characters. The names are not in the log.
* **Searches are kept short for the user,** because a card takes some seconds to listen on all channels. The guest does it once
  on its own as soon as it has the card, and sends nothing meanwhile (a passive scan). Whoever opens the panel within three minutes gets that list
  at once; every search after that is a new one. A network from the list is then looked for only on the channels where it was heard, and on
  all of them if it is no longer there. With the imitated access point the list went from 3.9 s to 0.02 s, and joining 12 seconds after
  the search from 4.0 s to 0.3-0.5 s.
* The guest searches all channels twice before it says that a network is not there, because the first search may have begun before the
  network was named. All a bad guest can do with its answers is to claim a wrong state or wrong networks.
* `wifi` alone also says whether Linux has a card that it can use.
* **Tried on a real card** on 2026-12-22: a Surface Pro 2 (Marvell 88W8797 on USB), with Toren directly on the hardware.
  Linux loaded the firmware, joined a WPA2 network and Toren got an address. Most answers from the internet took 9 ms.
  The first pings after joining took 150 to 800 ms. The guest now turns the card's power saving off, and 23 of 24 pings
  took 9 ms, one 210 ms. That costs battery, and there is no setting for it yet (DOS-249, #774).

## Sound

**Begun:** a second guest that plays on the computer's built-in sound controller what the sound service mixes ([SOUND.md](SOUND.md), ADR-0071). With the boot
option `sound-tone` it plays a tone and measures itself instead. The images have the guest since `driver-vm-6.18.70-9`.

It is a guest of its own because it can hear the microphone: its Linux is built without any network (`sound.config`), and the
network guest's has no sound. The program (`tools/driver-vm/sound`) opens the playback device only.

```text
sound controller -- snd_hda_intel -- program -- virtio port `sound` | Toren -- user/sound-link.rs
                                                              guest | Toren
```

* **Toren sends whole periods,** 48000 frames a second, two channels of 16 bits. The guest reports each period that the controller has
  played, and Toren sends one more for each report, so that sound never piles up. A period that has not come in time is silent.
* **The guest is driven by the controller's interrupt,** never by its own clock, which can be late (ADR-0044).
* **Every report says how late the program was:** how many frames the controller had gone on since the period ended. That is the whole way
  from interrupt to program, measured with the controller's own clock. Reports also count the times that the sound broke off.
* **Volume:** drivers start silent. The program turns on the outputs that it knows by name, all of them at full, since Toren sets the volume ([SOUND.md](SOUND.md)), and leaves
  everything else alone, such as the switches that play the microphone in the loudspeakers.

| Kind | Linux driver | Tried |
|---|---|---|
| HD Audio, built into most PCs since about 2005 | `snd_hda_intel`, with the codecs of Realtek, Conexant, IDT, Analog Devices, VIA, C-Media, Cirrus, Senary and Creative's CA0110 | in QEMU |
| AC'97, the kind before it | `snd_intel8x0` | in QEMU |

Not in it: sound over HDMI (it needs the graphics driver), laptops whose loudspeakers hang on Intel's signal processor or on SoundWire, and USB.

**Size** (2026-12-27): kernel 1.5 MB and RAM disk 0.2 MB, so 1.7 MB on an ISO of about 130 MB. AC'97 is 0.03 MB of it.

In QEMU without hardware virtualization the program ran 0.5 to 0.7 ms after the interrupt on average, and up to 5 ms. Periods of 5 ms and more held;
1.33 ms did not, there or in the imitated controller. **None of this says anything about a real computer.**

### Lending the controller

`vm_lend` takes HD Audio controllers of the chipset, from Intel and from AMD. Sound over HDMI is left out. What differs from a network card:

* **Only behind an IOMMU** that checks its accesses and its interrupts, and never beside a device in use that it can reach, whatever `cards` says in
  `toren/boot.conf`. `hwinfo` says why a controller is not lent.
* **It is stopped, not reset.** Few of these controllers have a reset that PCI knows. The kernel turns off its messages and its accesses, and then uses the
  controller's own reset (`GCTL.CRST`), before a guest gets it and after. The IOMMU has to confirm that it reaches no memory any more. What else a
  hostile Linux left in it may stay until the computer is switched off. That was accepted on 2026-12-28, as for network cards.
* **The kernel turns snooping on,** because the guest never reaches the real configuration. Linux's driver would clear the bit that lets Intel's controllers
  pass by the CPU's caches (`0x78`, bit 11) and the traffic class (`0x44`), and turn snooping on for AMD's (`0x42`). Without that, old memory may be played.
* **The imitated capabilities are elsewhere.** The same driver writes to `0x42`, `0x44` and `0x48`, where network cards have their MSI in `vm-host`. For sound it
  is at `0x80`.
* **AC'97 has only the old interrupt line,** and Toren lends nothing without MSI. The driver is in the guest, but no real AC'97 controller can be lent
  until that changes. Computers that have one are mostly older than virtualization, too.

### Listening and measuring

`sound-tone=SECONDS[:PERIOD,PERIOD...][+THREADS]` on the boot line starts the guest, if the image has `driver-vm-sound-linux` and
`driver-vm-sound-ramdisk` as modules. It plays 440 Hz at the left and 660 Hz at the right, for so long with each period (1024, 480, 240 and 64 frames unless others are named, two periods
in the buffer; a guest that is always too late gets a second more, and then the next one comes), and with `+THREADS` that many threads count for ever meanwhile. After each period length `vm-host` prints how many periods were
played and missed, and the time from the controller's interrupt to the guest's program: mean, 99.9 % and worst.

**First measured on 2026-12-28** on an Asus GL753VD, a minute for each length. Busy means seven of its eight threads. John heard a clean tone and
clean music down to 5 ms.

| Period | Computer | Played | Missed | Mean | 99.9 % | Worst |
|---|---|---|---|---|---|---|
| 21.33 ms | idle | 2813 | 0 | 0.916 ms | 1.5 ms | 3.666 ms |
| 10 ms | idle | 6700 | 0 | 0.916 ms | 1.166 to 1.333 ms | 1.333 ms |
| 5 ms | idle | 12000 | 0 | 0.916 ms | 1.166 ms | 1.333 ms |
| 21.33 ms | busy, twice | 5626 | 1 | 0.92 to 0.95 ms | | |
| 10 ms | busy, three times | 24500 | 4 | 0.916 to 0.924 ms | | |
| 5 ms | busy, three times | 49000 | 0 | 0.916 ms | | |
| 1.33 ms | busy, twice | 2326 | 2320 | 2.66 ms (one run) | | |
| 10 ms | busy, urgent threads | 12500 | 0 | 0.918 ms | 1.666 ms | |
| 5 ms | busy, urgent threads | 25000 | 0 | 0.917 ms | 1.166 ms | |

* **5 ms works, 1.33 ms does not:** nearly every period is missed, and the controller is started again each time, which is heard as a buzz and ticks.
  In QEMU without hardware virtualization 1.33 ms fails too.
* **All five misses** came in the first step of a busy run, while the USB driver and the rest of Toren were still starting. The scheduler knew no priorities then, which is
  the likely cause (ADR-0071). With its urgent threads one run of the same kind, also busy from the start, missed none.
* **A guest that is ended in the middle of a song** leaves the controller at rest: no more reads that the IOMMU has to stop.
* Empty places were outside the photographs. Ten minutes at 5 ms on the busy computer ended as they should, and John heard no fault. The counters were not read.

## Graphics

**Begun: Toren lends a second NVIDIA card, and programs can draw through a guest that has one. In QEMU they do, with Mesa's software driver in the place of the card. On a real card only the
guest's own test has drawn, and no image has the guest yet** ([ADR-0071](adr/0071-graphics-sound-and-other-devices.md), step 5). First came a test stick that starts the guest's Linux directly on a
computer, without Toren (`tools/driver-vm/try-graphics-stick.sh`). For each graphics unit it tells: numbers, IOMMU group, kinds of reset and memory
windows; whether Linux starts it; and whether Mesa draws 1920 × 1080 on it without a screen, how fast, and how long the copy to ordinary memory
takes. A second NVIDIA card is then taken from its driver, reset and started again three times, as when a guest ends. The log goes to the stick. Every run has a log of its own.

**Real cards, 2026-12-28.** The first was an RTX 2060 in an Asus GL504GV, whose screen is on its Intel unit. This is Linux alone, so it says nothing yet about the card
inside Toren. The figures are from a run **with the IOMMU on**; with it off they were the same within 2 percent.

| Unit | Driver | Pictures a second | Drawing | Copy to ordinary memory |
|---|---|---|---|---|
| NVIDIA RTX 2060 (`10de:1f11`) | `nouveau`, NVK of Mesa 26.2.4 | 385 | 1.63 ms | 0.73 ms |
| Intel UHD 630 (`8086:3e9b`) | `i915`, Mesa 26.2.4 | 25 | 38 ms | 1.99 ms |
| NVIDIA GTX 1050 (`10de:1c8d`), in an Asus GL753VD | `nouveau`, NVK of Mesa 26.2.4 | 28 | 33 ms | 2.89 ms |
| Intel HD 630 (`8086:591b`), in the same | `i915`, Mesa 26.2.4 | 26 | 36 ms | 1.90 ms |
| AMD Radeon R2 (`1002:98e4`), in an HP 17-ak0xx with E2-9000e | `amdgpu`, RADV of Mesa 26.2.4 | 7 | 141 ms | 1.24 ms |

The GTX 1050 is no faster than the Intel unit beside it, because the open driver cannot raise its clock. It has no reset of its own and was reset through its port, three
times of three. Linux turns the HP's IOMMU off, because the built-in unit flickers when it shows 4K out of ordinary memory with the IOMMU's delay
([ADR-0071](adr/0071-graphics-sound-and-other-devices.md), source 15). That is about pictures and not about safety, so Toren leaves it on.

For the RTX 2060: no wrong pictures, and the IOMMU reported no forbidden access. In both runs the NVIDIA card was taken from its driver, reset and started again three times, in 2.2
to 2.4 s each, and drew as fast afterwards. The driver shut the card's own firmware down before each reset; a guest that crashes does not, and that works too (below).
The card's four functions are alone in their IOMMU group, but for the port that they are behind. The driver found the card's own firmware in the card and did
not need ACPI. The copy is faster than the 1 to 3 ms that ADR-0071 estimated.

**The same card lent by Toren (2026-12-29):** as fast as with Linux alone. Seen on two photos, of one run:

| | Pictures a second | Drawing | Copy to ordinary memory | Wrong pictures |
|---|---|---|---|---|
| Linux alone, IOMMU on | 385 | 1.63 ms | 0.73 ms | 0 |
| Lent by Toren, two of the guests | 390.5 and 387.0 | 1.65 and 1.68 ms | 0.74 and 0.73 ms | 0 |

Each guest crashed on purpose in the middle of a drawing. Toren took the card back, reset it and started the next guest, which drew as before, up to the limit of three restarts.
Of the guest's 192 MiB, 88 were free. The photos show only a part of the output, so they do not say whether the IOMMU reported anything.

**NVIDIA's firmware may be passed on with Toren:** its licence lets the unmodified files be copied "solely for use on operating systems distributed under the
terms of an OSI-approved open source license", with the licence beside them (`LICENCE.nvidia` in linux-firmware, section 2.1.2; read 2026-12-28). MIT and Apache-2.0 are such
licences. For the RTX 20 series one version is 14 MB packed. AMD's terms have not been read.

### What lending a graphics card needs that a network card did not

From the source of Linux 6.18.70's `nouveau` and of Toren. **Built** means tried in QEMU with an imitated card, and on the RTX 2060:

| | Why | Where |
|---|---|---|
| Room for the memory windows | The RTX 2060 has 16, 256 and 32 MiB. **Built:** they start at 0x80000000 and can reach 0xd0000000, where `virtio` begins. A card whose window has been enlarged (Resizable BAR, 1 GiB and more) does not fit, and the guest does not start | `vm-host` |
| Large pages for windows and memory | **Built**, see below. With an entry for every 4 KiB, the list of a 256 MiB window alone took 1 MiB of the kernel's heap | kernel |
| The page at 0x88000 of the registers | It mirrors the card's real configuration, and 0x8a000 that of its sound. A guest could turn off the card's MSI or move its windows there. **Built:** the kernel keeps 0x88000 to 0x8bfff, as it keeps an MSI-X table, and `vm-host` answers there from its imitated configuration. One write goes on to the real card, checked by the kernel: 0 to 0x704, with which `nouveau` lets the next interrupt come. Cards after the RTX 40 series have the mirror in another place, and are not lent | both |
| The card's own firmware (VBIOS) | `nouveau` looks for it in the card's registers first, and then in ACPI. The guest has no ACPI. The RTX 2060 has it in its registers. The GTX 1050 in the GL753VD does not: only ACPI has it there | nothing for the first card, `vm-host` for the second |
| All functions of the card | Sound over HDMI and USB-C share its slot, and reset together with it. **Built:** when the image has a graphics guest and the card can be lent, nothing gets the other functions. The USB-C port of such a card then does not work in Toren. `xhci-driver` tried it before, and failed (#333) | kernel |
| 14 to 30 MB of firmware, 24 MB of Mesa | More than the guest's RAM disk should carry. The archive that Linux asks for files (`firmware`) exists. The guest that tries the card has everything in its RAM disk, 22 MB packed | `vm-host` |

**Which cards:** NVIDIA's GTX 16 and RTX 20 series, those that the guest has firmware for (`devices/graphics.txt`), and only when all of this holds: the firmware's picture, which Toren draws in, is
on another unit; the card can reset itself (Function Level Reset); and the IOMMU shields it. There is no way around it for a computer without an IOMMU.

**To try one:** `tools/driver-vm/try-graphics-guest.sh` makes a RAM disk whose program draws with the card and then lets the guest crash in the middle of a drawing. Toren takes
the card back, resets it and starts the guest again, three times. The boot modules are `driver-vm-graphics-linux` and `driver-vm-graphics-ramdisk`.

### Memory for the graphics guest

Games, video editing and language models need much, so the limits are lifted by design and not raised to the next number. A guest starts with at most four memory
objects, 192 MiB together for graphics, below 4 GiB, and one CPU. **Decided by John on 2026-12-29:** the guest's memory grows and shrinks as
needed, one program may have nearly all RAM, and a guest that does not give back is ended and started again. The steps:

1. **2 MiB pages** in the nested tables and in the IOMMU's, both for memory and for windows. One GiB then takes 512 entries instead of 262144.
   **Built.** The 64 MiB of today's guest take 5 tables. **Not for the memory of guests on many Intel CPUs:** there a guest that changes the size of a page that it
   runs code from can stop the whole computer (CVE-2018-12207), so its memory keeps pages of 4 KiB unless the CPU says that it is not affected. The RTX 2060 laptop's
   does not. Windows have no code and are not concerned, and neither is the IOMMU. Linux's way out, large pages without code that are split when code is run, can
   come if the speed needs it.
2. **Guest addresses above 4 GiB.** The low part stays as it is; windows and memory that comes later lie above.
3. **The guest's own memory grows and shrinks with `virtio-mem`,** which Linux has a driver for. It starts small and asks for blocks. Giving back is the hard direction:
   the kernel takes a block from the CPU's nested tables and from the IOMMU, waits until both have confirmed, and only then is it free. A guest that does not let go is ended
   when Toren needs the memory; it is never trusted to have let go.
4. **What programs share with the card is not the guest's memory.** Each program's areas belong to the program and count as its own (ADR-0039), so one program may use nearly
   all RAM. They are shown to the guest in a separate range of addresses, and taken away by the same steps as in 3 when the program ends.
5. **Several CPUs,** last: shaders are compiled in the guest, but one CPU shows whether it works.

**1 to 4 are built** (`vm_map` and `vm_unmap`, [ABI](ABI.md)), and 5 comes after measurements. They have been tried in QEMU with AMD's kind of nested tables and with both makers'
IOMMUs, but not on a real computer and not with Intel's nested tables, which QEMU does not imitate.

How 3 works (`user/vm-host/src/growth.rs`): the guest starts with 192 MiB. When a program opens the card, `vm-host` offers blocks of 8 MiB, from 192 GiB on in the guest's addresses, and goes
on as long as the guest has little free. The most is half of the computer's memory, at most 7 GiB; what programs draw with is not in this. Ten seconds after the last program has gone, it asks
for all of it back. If blocks are still there after 60 seconds, and nobody draws, `vm-host` ends and the kernel starts the guest again. Such an end is not one of the three
restarts after which Toren gives up. In QEMU with the software driver the guest got 112 to 160 MiB within 0.3 s, and gave everything back.

### How a program's drawing reaches the guest

**Built, and tried in QEMU only.** There the guest had Mesa's software driver, and test programs for Direct3D 11 and 12 in Proton drew in a window of Toren through all of the way below. That
says nothing about NVIDIA's card or about speed. The shell command `graphics` goes the same way without the Linux library: it opens a connection, shows memory, sends commands and takes the
memory back.

**Who gets the card:** only Windows programs that run in Proton. The shell asks `vm-host` for a way of its own for each app that starts, and gives it to that app's runtime
(`user/linux-runtime/src/target/graphics.rs`). Other Linux programs have no driver for it, so they find no card. If the guest has not started yet, the first program waits for it, a minute at
most. Without a guest, Proton draws with the processor.

```text
program, with Mesa's virtio driver, unchanged
   | ioctl on /dev/dri/renderD128
Toren's Linux library                         answers as a virtio-gpu card
   | IPC, with the memory objects themselves
vm-host                                       checks every number, shows the memory to the guest
   | short messages, virtio console port
guest: one render process for each connection virglrenderer, then Mesa's NVK, then nouveau
   (`tools/driver-vm/graphics`)
```

**A connection** is one opening of `/dev/dri/renderD128`. A Windows game is many Linux processes, and several of them open the card. Each connection has an endpoint of
its own to `vm-host`, so that nobody can name another's areas, and there is a limit on how many a program may have (`user/graphics-protocol.rs`).

**Memory: the program's side makes it, the guest only borrows it.** Mesa has a mode for this, *guest VRAM*, which the Linux library turns on in the `capset` that it passes on (the last
number, `use_guest_vram`): the driver first asks for a piece of memory, and then tells the renderer to import it (`VkImportMemoryResourceInfoMESA`). Without that mode the renderer picks the memory
itself, which would put it in the guest's own memory and count it as nobody's. So:

| Memory | Who makes it | Whose it is |
|---|---|---|
| What the program can reach (commands, data, finished pictures) | The Linux library, as one or more memory objects | The program's, counted as its own (ADR-0039) |
| What only the card reaches (textures, most of a game) | The guest's driver, on the card | The card's own memory; never shown to Toren |

**Where the guest sees it.** One range of guest addresses, from 4 GiB up to 192 GiB, holds nothing but such areas. The guest's own memory lies below and above it, and all of it is below
2³⁹, which is as far as some Intel processors and IOMMUs count. `vm-host` places the areas, each on whole pages, and those of 2 MiB or more on a 2 MiB boundary so that they
take large pages. Memory that consists of several objects is put in a row, and the guest sees one area. The areas are mapped without the right to run code, so the fault that keeps the guest's own memory on small pages (1 above) does not concern them.

**Taking an area away,** when the program frees it or ends:

1. `vm-host` tells the guest, whose render process lets go and answers.
2. The kernel removes the area from the CPU's nested tables and from the IOMMU's, and waits for both to confirm. Only then can the memory be anybody else's.
3. While the program goes on, the guest may take as long as other objects of the program use the memory; it counts as the program's until then. When the program has
   ended, the guest has 20 seconds. After that it is ended and started again, and the address is not used before that. Otherwise a new program's area could turn up where an old one was.

A program can also revoke its memory without telling anybody. The kernel then does step 2 at once, and a process in the guest that still reaches for the memory gets a general protection
fault and ends. The others go on.

The kernel relies on step 2 only, never on the guest's answer.

**Messages** between `vm-host` and the guest (`user/graphics-link.rs`). Each has a fixed head of 32 bytes, and at most 4 KiB follow:

| To the guest | Contents |
|---|---|
| `Begin`, `End` | A connection's number. `End` kills all that runs for it; answered with `Ended` when all its areas are free |
| `Area` | Number, address in the range, size, and whether it is for the card or for the renderer itself |
| `Drop` | Number; answered with `Dropped` |
| `Submit` | Commands for `virglrenderer`, which queue, and a number to answer with when they are done |

| From the guest | Contents |
|---|---|
| `Ready` | What the renderer can do (Venus's `capset`, 160 bytes), passed on to the program |
| `Dropped`, `Done`, `Ended` | The number |
| `Lost` | The connection's render process has ended by itself; the program is told that the device is lost |
| `Memory` | How much memory the guest has, and how much of it is free ("Memory for the graphics guest") |

`Done` on one of Vulkan's queues (1 and up) comes after the drawing that was given to that queue before: the renderer puts a fence of its own behind it. On queue 0 it only says that the
commands have been read.

Most commands never take this way. Venus puts them in a ring in one of the shared areas, which the render process reads by itself, and `Submit` only wakes it when it has gone to sleep.

**What keeps the programs apart in the guest** (`tools/driver-vm/graphics/src/cell.rs`). A render process carries out commands that a program writes, in large libraries in C, so it counts
as taken over. Each connection has a cell of its own, with a render server and its one process:

| What | How |
|---|---|
| Nobody reaches another's process or its memory | Each cell has a user of its own, whose number is never used again. `/proc` shows a user only its own processes |
| The card, and nothing else of the guest's | The card's file is open to a group that only cells are in. `/dev/toren-area` and Linux's log are for the first program alone, and there is no folder to write in |
| Few ways into Linux | A list of the system calls that the renderer and Mesa need. All others answer `ENOSYS`: `ptrace`, `process_vm_readv`, new sockets, `bpf`, `mount` and so on. The guest's Linux has no name spaces |
| It ends for sure | `End`, or the end of the process, kills everything that runs as that user, so nothing that it started lives on. If that cannot be done, the guest ends |
| It cannot use up the guest's processes | At most 512 processes and threads |

The card's driver in Linux is still shared by all (ADR-0071 section 7). `cell::tests::are_apart` is the test: one cell tries to stop, trace and read another, and leaves children that replace themselves
all the time.

**What the Linux library answers** as `/dev/dri/renderD128` (`linux/src/cards.rs`; built, but no image has it yet). This is all that the driver asks for in Mesa 26.2.8
(`vn_renderer_virtgpu.c`):

| Call | Answer |
|---|---|
| `GETPARAM`, `GET_CAPS`, `CONTEXT_INIT` | 3D, blobs that the program can reach, sizes in steps of 64 KiB, and the `capset`; the last one only checks what is asked for |
| `RESOURCE_CREATE_BLOB`, `MAP`, `RESOURCE_INFO`, `GEM_CLOSE` | New memory objects and `AREA`; the program's own mapping of it; its number and size; `DROP`. Numbers rise and are not used again within a connection |
| `EXECBUFFER` | `SUBMIT`, and a descriptor that is ready to read once `Done` has come. It can be waited for together with other events, and sent to another process. `SYNC_IOC_FILE_INFO` says whether it is ready |
| `PRIME_HANDLE_TO_FD`, `PRIME_FD_TO_HANDLE` | A descriptor for the memory, which is how a finished picture goes to the window without a copy |
| `DMA_BUF_IOCTL_IMPORT_SYNC_FILE`, `EXPORT_SYNC_FILE`, `SYNC` on that memory | The first waits until the commands behind the descriptor have been carried out; the second gives a descriptor that is ready at once. So a window never gets a picture that the card is still drawing. Without these calls the driver shows it at once |
| Sync objects (`DRM_IOCTL_SYNCOBJ_*`) | None. `GET_CAP` says so, and the driver then keeps its own, made of the descriptors from `EXECBUFFER` |

The connection to `vm-host` opens with the first call that needs it: many programs open the card only to see what it is.

This was tried on Linux on 2026-12-29: `linux/tests` ran a Vulkan program with Flathub's Mesa 26.2.8, unchanged, against `virglrenderer` 1.0.0 and Mesa's software driver. It filled 30 MiB
and waited for that. `virglrenderer` had to be changed for the test: that version cannot import memory for its own use (rings) from outside, only memory for Vulkan.

**Who uses an area in the guest** goes with it, because `virglrenderer` treats the two kinds differently: the renderer itself (rings, commands, replies; it maps them) or Vulkan (the memory of
a device; it is imported as a `dma-buf`). The library tells them apart as `virglrenderer` does: only the second kind has a name in Vulkan (`blob_id`).

**The guest's own driver for the memory** (`tools/driver-vm/toren-area.c`, `/dev/toren-area`) turns an address in the range into the kind of descriptor that `nouveau` imports (a `dma-buf`), because
Linux's `udmabuf` does it only for memory that Linux owns itself. Its mappings are cached, as the program's are. It also says when nothing uses an area any more, not even the card.

**Not known yet:**

* Whether NVK draws into imported memory of this kind, and at what speed. Its code takes it (`nvkmd_dev_import_dma_buf`), but only a real card can show it.
* What `nouveau` does when the card itself reaches for memory that a program has revoked. The IOMMU stops the access.
* Venus on NVK is not among the combinations that Mesa lists as tested.

## The guest image

The recipe is in [`tools/driver-vm`](../tools/driver-vm/README.md): configuration, init program and build
scripts, all our own files. Linux itself is downloaded and checked, one file taken out of a Makefile, and a driver of our own
(`toren-area.c`) added for the graphics guest; no Linux code is in this repository. `make iso` fetches the published guest that `tools/driver-vm/image.txt` names and checks it
(`make iso DRIVER_VM=` leaves it out). GitHub builds the guest from it, tests it in Toren and, on main, publishes the one
that `tools/driver-vm/guest.txt` names with its source (`.github/workflows/driver-vm.yml`), so that building Toren does not mean building
Linux.

* **Kernel:** our own small configuration, everything built in, no loadable modules. Linux 6.18, a
  long-term version: [kernel.org](https://www.kernel.org/category/releases.html) plans fixes for it until December 2028.
  The first trials used 7.0. 6.18 has been tried in QEMU, not yet on a real card.
* **No IP in the guest.** Linux is built without TCP/IP: it only passes whole Ethernet frames between the
  card and Toren, which uses the card's hardware address as its own. That removes a large part of what
  could be attacked, and the guest has no address on the network.
* **User space:** one program of ours, plus the Wi-Fi login program. No shell, no package manager, no disk.
* **Wi-Fi login:** `wpa_supplicant` 2.11, because it needs neither D-Bus nor the kernel's own cryptography, as
  `iwd` does. Toren sends a network's name and password over a `virtio` port and hears back: joined, wrong
  password, or not found. WPA3 is used where the network has it, otherwise WPA2; WEP and TKIP are refused.
  Login messages (EAPOL) stay in the guest. **Tried on 2026-12-22** (`try-wifi.sh`) against an access point
  imitated by Linux: both kinds of login, right and wrong passwords, then an address and 20 ping answers for Toren's
  network code. A real card has joined a WPA2 network. Not tried: WPA3 on a real card, an open network, company logins
  (802.1X, not supported). A list of networks to choose from is still missing (step 7).
* **USB devices** arrive through `vhci-hcd`, over a local socket and a `virtio` console port, so it works without
  IP. **Tried on 2026-12-22** (`try-usb.sh`): an imitated USB network adapter outside the guest, which plays
  the part of `xhci-driver`, is found by Linux's own driver, and Toren's network code gets an address and 20 ping
  answers through it. A Wi-Fi card asks for more: it loads its firmware over USB.
* **Firmware:** unmodified files from `linux-firmware`, next to the kernel and never built into it (MediaTek's
  terms forbid that).
* **The same bytes every time:** kernel and RAM disk were built twice in different directories with identical
  results (same compiler). Anyone can check that the published source gives the published image.

Measured on 2026-12-22:

| Part | Size |
|---|---|
| Kernel with eight USB network drivers | 2.2 MB; 2.5 MB with four drivers for wired cards on PCI (2026-12-26); 2.7 MB with nine, nine more for wired adapters on USB; 2.9 MB with Wi-Fi on USB from Realtek and Ralink, and 3.2 MB with Wi-Fi on PCI from Intel, Realtek and MediaTek (2026-12-27); 3.3 MB with Qualcomm Atheros (2026-12-28) |
| RAM disk with the init program | 0.2 MB |
| Wi-Fi login program, compressed | 2.4 MB, most of it unused parts of OpenSSL; can probably shrink |
| Firmware those drivers can ask for, compressed | 1.9 MiB, without the Atheros file (not found in the maker's package) and the radio rules table |
| **Guest for Wi-Fi on USB** | **about 7 MB**; 7.4 MB with the firmware of the Marvell, Realtek, Ralink and MediaTek cards that its drivers know (2026-12-27) |
| Firmware for built-in Wi-Fi, outside the guest's memory | 18 MB on the image and in Toren's memory; the largest file is 2.4 MB unpacked |
| Firmware for *all* Wi-Fi cards, whole Ubuntu packages | 195 MiB (Intel 97, Qualcomm 47, MediaTek 27, Broadcom 11, Marvell 7, Realtek 7) |

So the first step costs the ISO almost nothing. The large number belongs to PCIe cards (step 8), and even
there the packages hold several versions of many files. Time from start to our first line: about 2 s in QEMU
without hardware virtualization, 4.4 s on an i5-3230M with Toren in KVM.

* **Updates:** the guest is part of the system image and is signed and replaced with it (0.8). Linux Wi-Fi bugs
  are found often, so the image must be rebuilt without waiting for a Toren release.

### Licenses

* **Linux and the GPL:** the guest is a separate program (ADR-0022 section 7), but whoever hands out the
  binary must also hand out its source. The published guest therefore comes with `driver-vm-sources.tar`: the exact
  kernel source, our configuration and the build scripts. That is a duty for every published ISO that has the guest.
* **The login program:** `wpa_supplicant` is BSD, OpenSSL is Apache-2.0. `libnl` and the C library are LGPL and
  linked in statically, so a release must also let others link the program again with their own version of
  them; the same file has their source, from Ubuntu in exactly the version that was linked in, and `build-login.sh`.
* **Firmware:** the terms that `linux-firmware` carries for Intel, Realtek and Marvell allow passing on the
  unmodified file with its notice and forbid reverse engineering. Intel and Realtek limit their *patent*
  license to use with an operating system under an OSI-approved license, which Linux and Toren are.
  Qualcomm, MediaTek and Broadcom also allow passing the files on, for use with their own chips only.
  MediaTek adds: not as part of the kernel. Broadcom and the newer Qualcomm terms want the agreement itself
  to come along, and Broadcom's names countries that it may not be exported to. Every file is listed in
  [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md). (Read by an engineer, not a lawyer.)

### The driver package for NVIDIA's cards

The graphics guest is not in an image. It is a package of its own, to be fetched by computers that have such a card (ADR-0071, section 3): 26 MB, with the
firmware for the GTX 16 and RTX 20 series. `tools/driver-vm/build-graphics-release.sh` builds it in nine minutes on four cores, with its licenses and the source of every part, also of the
libraries that come from Ubuntu. `.github/workflows/driver-package.yml` does that, starts it in QEMU until its program is ready, and on main publishes what
`packages/graphics-nvidia.txt` names. Two builds give the same bytes. **Toren does not fetch it yet.**

NVIDIA's terms allow its firmware to be passed on "solely for use on operating systems distributed under the terms of an OSI-approved open source license", unmodified and with
the terms (`LICENCE.nvidia`, 2.1.2). The owner has agreed to publish it (2027-01-01).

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
