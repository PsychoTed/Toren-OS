# ADR-0067: A network card is lent to the driver VM, and only its memory with it

- **Status:** Decided (John, 2026-12-26)
- **Type:** Security boundary, kernel interface
- **Supplements:** [ADR-0022](0022-driver-strategy.md) section 6, [ADR-0044](0044-virtual-machine-capability.md), [ADR-0062](0062-devices-reach-only-their-drivers-memory.md)
- **Date:** 2026-12-25
- **Amended:** 2026-12-28, [computers that cannot shield the card](#amendment-computers-that-cannot-shield-the-card). It replaces what sections 3, 5 and 8 say about refusing.
  And [two registers of Broadcom's cards](#amendment-two-registers-of-broadcoms-wi-fi-cards)

Steps 1 to 4 are built and tried in QEMU, for wired cards. On real computers since 2026-12-28, see "Tried" at the end.

## Context

Toren gets online through Linux for Wi-Fi on USB. Most laptops have their Wi-Fi card on PCI Express instead, and most
wired ports sit there too. Linux has the drivers. But a PCI card reads and writes memory by itself, so the guest that
controls it could reach all of Toren. ADR-0022 therefore demands an IOMMU, a group of its own and a reset that works. The
IOMMU part is done (ADR-0062). This document decides how a card gets into the guest.

**The guest is an enemy.** What follows must hold when Linux has been taken over and does its worst with the card.

### What the cards in our machines need

| Card | Seen in | Registers | Interrupts | Resets itself (FLR) |
|---|---|---|---|---|
| Intel Wireless 7265, `8086:095a` | Asus GL753VD | One range, 8 KiB | MSI, one message | Yes [1] |
| Realtek 8111/8168, `10ec:8168` | Asus GL753VD | 4 KiB, and 16 KiB with the MSI-X table; ports not needed | MSI and MSI-X | **No** [2] |

The columns come from lists that others have published of the same models, not from our machine. What the mini PC, the HP and the
i7-8750H laptop have is not written down; `hwinfo` shows it.

### Tried

A guest kernel with PCI and without ACPI, on 2026-12-25 in plain QEMU: Linux 6.18.70 finds the bus through the ports `0xcf8` and
`0xcfc`, takes the addresses that the card already has, and starts its drivers for two imitated Intel cards (`e1000e`, `igb`). So the guest needs
neither ACPI nor firmware. PCI and five drivers (three wired Intel, Realtek, Intel Wi-Fi) made the guest's kernel 0.48 MB larger, 2.66 instead of 2.18.

## Decision

### 1. Who gets what

| | Has |
|---|---|
| Linux | The card's registers, directly. Its own memory, also through the card |
| `vm-host` | An imitated PCI bus with a host bridge and the card; the capability to the card |
| Kernel | The real configuration registers, the IOMMU, the real interrupt and the reset |

**Linux never writes a real configuration register.** `vm-host` answers those accesses itself: identity from the card, addresses
of its own choice, one capability for MSI. A write changes the imitation and nothing else. Reason: configuration decides whether the card answers
at all, its power state, where its registers lie and whom it may send to, and mistakes there reach the whole machine.
Turning on bus mastering is passed on, as the call that every driver has.

**The registers themselves are mapped into the guest,** uncached. An exit to `vm-host` for each access would cost two switches of process, and
drivers do many. The kernel uses the rules it already has for `pci_map_mmio`: whole pages, nothing shared with another
device, and never the page with the MSI-X table. An access to what is not mapped ends up in `vm-host`, which answers with ones and
ignores writes.

### 2. The card sees the guest's memory at the guest's addresses

Its domain in the IOMMU holds the guest's RAM, each page at the address where the guest sees it, and nothing else. Linux then needs no
knowledge of the IOMMU. The card cannot reach `vm-host`, the registers of other devices or the rest of Toren.

- The guest's RAM is at the bottom, below 192 MiB, far from the addresses that mean an interrupt. The card's reserved ranges (RMRR, IVMD)
  must not touch the guest's RAM. If one does, the card is not lent.
- The kernel holds on to the RAM until the IOMMU has confirmed that the card is detached, or the card has been reset, also if `vm-host` has died
  or the memory's capability is revoked. That is the rule for driver buffers today.
- All of the guest's RAM is open to the card for as long as the guest lives. It cannot be narrower without a virtual IOMMU in the
  guest, and it would protect Linux only from itself.

### 3. One new call, before the guest first runs

`vm_lend(vm, device, windows)` does everything or nothing:

1. The device is of the class network, wired or wireless. No disk, graphics or USB controller, whatever `vm-host` asks for.
2. Both DMA and interrupts are checked for it (ADR-0062), and nobody else in its group has a driver (section 5). *Since the amendment this
   is refused only if the user has asked for it.*
3. The card is reset (section 4).
4. The registers get their places in the guest's page tables, and the RAM in the card's domain. Then the domain is attached.

It is refused once the guest has run. So the nested tables and the domain still never change while they are in use, and neither needs a
way to take away a single page. The price is that a card cannot be added later: a new one means a new guest.

A card that `vm-host` has can only be lent. It cannot ask for DMA buffers for it or map its registers into itself.

### 4. Reset before and after

**Before,** so that Linux gets a card without traces of the firmware or an earlier guest. **After,** always, also when the card
stopped by itself: an ordinary driver of ours is trusted to have set it up sensibly, Linux is not.

- **Function Level Reset** where the card has it. The kernel has the code.
- **Otherwise a reset of the link** from the port above (Secondary Bus Reset), if everything behind that port goes with the loan. This is new, and
  the Realtek cards need it.
- **A card that no reset reaches** is only stopped: its access to memory and its interrupts are turned off, and a Realtek 8111/8168 also gets its
  own command, which ends sending and receiving. That goes for cards that ignore their port, as the RTL8168H of an Asus GL753VD (DOS-296) and the
  RTL8723DE Wi-Fi card of an HP laptop, which kept every register, and for those whose port leads to other devices too.
  **Decided** (John, 2026-12-27, first for `10ec:8168` and the same day for all network cards): such a card may be lent all the same, since people
  must not be left without a network. **What remains:** a guest that has been taken over can leave traces in the card, for example in the
  firmware that Linux loads into it, and the next guest gets the card with them, until the computer is switched off. The card never reaches Toren's memory:
  the guest's memory is free only when the IOMMU has confirmed that the card is detached, and bus mastering is off until the next guest has its memory.
- **Refused** is a card that cannot be stopped either, or that comes back damaged. If that happens after a loan it stays out of use until Toren restarts.

A reset does not undo everything. Many network cards have a flash memory with an address and settings, some with firmware, and a hostile guest
may be able to write there. It would last over a restart and reach whatever system uses the card next. The IOMMU still confines the card in Toren.
This is the same for every system that lends out a card, and it is not solved here. **Accepted** (John, 2026-12-26).

### 5. The rest of the group stays free

Devices that can reach each other without passing the IOMMU are one group (ADR-0062 section 6). The card is lent only if no other device
in it has a driver, and none gets one while the loan lasts. Bridges do not count: they have no driver. The log and `hwinfo` name the device that
stands in the way.

**Lent cards do not count as each other's neighbours** (added 2026-12-27). They all go to the one driver VM, whose Linux may let them reach each other
anyway. Without this a computer whose wired and wireless card are one group, as an HP laptop with an AMD E2-9000e, could use only one of them.

ADR-0062 said that the whole group must *go with* the guest. Holding the others back gives the same protection, and Linux is not handed devices
that it has no use for.

**Intel's chipsets need an exception to work at all.** In the 100 and 200 series the control register of a root port's Access Control Services is at
`0x148`, not at `0x146` where the standard has it, and Intel does not plan to fix it [3][4]. The same goes for the 7th generation's U and Y
processors [5]. Toren writes at the standard place today. That does nothing, so the ports count as leaking: correct, but
on the GL753VD all cards behind the chipset would then be one group, perhaps with the wired and wireless card as each other's
hindrance. Toren gets a list of those ports, by number. The mini PC (i5-7200U) has that kind of processor too.

Those ports also cannot send up what goes between two devices below the same port (Upstream Forwarding, "not supported" in the
datasheets). So such a port is one group with all that is behind it, but no longer with the ports beside it. A card alone behind its
port can be lent; one that shares a switch with another device that has a driver cannot.

### 6. Interrupts: one, through what exists

The kernel binds the card's MSI to a notification of `vm-host`'s (`pci_irq_bind`), which calls `vm_interrupt` with the vector that Linux wrote in the
imitated MSI register. The real message is the kernel's, and interrupt remapping refuses any other. An interrupt then costs two switches to
`vm-host`. If measurements on a real card say that this is too slow, the kernel can pass it on itself, without a change to what Linux sees.

- Linux gets one MSI message. Cards with several queues work with one. MSI-X is hidden, also on cards that have it.
- **A card with MSI-X only, or with neither, is not lent.** The old interrupt line is shared between devices and would need more on both sides.
- A flood of interrupts ends the loan, as it ends any driver today.

### 7. When it happens

The kernel looks for network cards that have no driver of Toren's own, and gives `vm-host` those that can be lent, up to four. That starts the
guest at boot with its 64 MiB, as a USB network adapter does today: **decided** (John, 2026-12-26). The same guest serves the cards and one USB device at
a time. A guest for each device would isolate them from each other and cost 64 MiB more; it can come later without any change to the call.

`wifi`, the frames to `net-service` and remembered networks work as with USB. The guest already waits for any network card.

### 8. When it is not possible

`hwinfo` says why in words: no IOMMU, no interrupt remapping, no reset, or which device shares the group. (`security` shows the state of the IOMMU.) There is no setting
to lend a card anyway. The ways online that remain are USB and the native drivers that are planned ([NETWORK.md](../NETWORK.md)).

## Steps

Each is a PR of its own.

1. **Intel's misplaced register** (section 5). Useful also without this ADR, since it separates Toren's own drivers.
2. **Kernel: `vm_lend`** with cards that can reset themselves. Off until something uses it.
3. **`vm-host` and the guest:** the imitated bus, PCI in the guest's kernel, and a case where Toren gets online in QEMU through a lent card. Built together with
   step 2, because only the two together can be tested. Wi-Fi cards are left out until step 5, when the guest has firmware for one.
4. **Reset of the link,** for Realtek. A reset clears the card's command register and addresses. If they are not clear afterwards, it did not
   reach the card, which is then only stopped (section 4).
5. **A real machine,** the GL753VD's Wi-Fi first, with firmware for it in the guest (1.0 MB, `iwlwifi-7265D-29.ucode`, if the card is the later of the two
   variants that share the number). Then more cards. Works since 2026-12-27. Firmware for
   the others is handed to the guest when its driver asks (docs/DRIVER_VM.md).

### Tests

In CI, with QEMU's emulated virtualization, an IOMMU and an imitated card:

- **The attack:** a test guest tells the card to write outside the guest's RAM. The page is untouched and the attempt is reported.
- The guest is killed in the middle of traffic: all memory comes back, the card reaches nothing, and a new guest can have it.
- Refused: without an IOMMU, without interrupt remapping, with a neighbour in the group that has a driver, a disk controller, and after the first `vm_run`.
- Configuration writes with every offset, width and value leave the real card's registers alone.
- Toren gets an address and ping answers through Linux and the card.

QEMU cannot show the misplaced register, real resets, or timing. Those need the machines.

## Cost

- **Kernel:** 8–14 KiB, an estimate. It is at 712 of at most 768.
- **IOMMU tables:** about 140 KiB for 64 MiB of RAM, calculated, and only while a card is lent.
- **Guest:** 0.48 MB for the kernel, measured, plus firmware for each kind of Wi-Fi card.
- **RAM:** the guest's 64 MiB from boot on machines with such a card. Not known: whether 64 MiB is enough with Intel's Wi-Fi driver.

## Alternatives considered

- **Every register access through `vm-host`.** Nothing mapped, and everything could be checked. But nobody can say which writes to an unknown card are
  harmful, so there would be nothing to check against, and each access would cost an exit and two switches.
- **Pass configuration writes on through a filter.** Some drivers set registers of their own there, for power saving. A list of what is harmless for
  each card is long and easy to get wrong. If a card turns out not to work without it, that card gets an entry.
- **A virtual IOMMU for Linux.** Protects Linux from its own drivers, which gains Toren nothing.
- **Give the guest everything in the group.** See section 5.
- **Native drivers instead.** Planned for one or two wired families. Wi-Fi needs far more code for each card.

## Consequences and accepted drawbacks

- Mapped registers let a hostile guest do anything that the card can be told to do: disturb the network, wear out its flash, answer slowly. An access
  that a card never answers can hold up a CPU for as long as the chipset waits. Whether some card can bring down the machine this way is not known.
- The guest sees all traffic and learns the Wi-Fi password, as today.
- Toren depends on the IOMMU doing what it says. For a machine without one, see the amendment.
- The card draws power as the firmware left it, since Linux cannot reach its power states through the imitation.

## Open questions

1. Do any of our machines report errors on the PCI bus in a way that stops the machine (NMI)? To be looked at before step 5.
2. Interrupt latency through `vm-host`, and throughput, on a real card.
3. ~~More than one card at a time, such as wired and Wi-Fi in the same laptop. Which one is used if both can be lent?~~ Answered 2026-12-27: the guest gets
   up to four, and passes on the frames of one: a wired one with a cable, then a Wi-Fi card that has joined a network.

## Amendment: computers that cannot shield the card

**Decided** (John, 2026-12-27): such computers get their network from the first start too. The user is told what it costs, and can turn the card off.

| The computer | The card is lent | A guest that has been taken over reaches |
|---|---|---|
| IOMMU on, card alone in its group, interrupts checked | As above | Its own memory |
| IOMMU on, but the card can reach a device in use past it, or interrupts are not checked | Yes, with the notice | Also that device (a USB controller has the keyboard and the mouse), or it can send false interrupts. Not Toren's memory directly |
| No IOMMU, one that is off, or a card that goes past it | Yes, with the notice | **Everything in the computer's memory,** also the kernel and the key to an unlocked disk |

**The last level is a real loss.** The VM still contains Linux's mistakes there, but not an attacker. An attack over Wi-Fi on the driver, or on
the card's own firmware, could take the whole computer; that such attacks exist has been shown [7]. Systems with the driver in their
kernel are no better off, since whoever takes the driver has the kernel. Toren loses its advantage there, and says so.

A computer without VT-x or AMD-V cannot run the guest at all. Only a driver of Toren's own helps it.

### Without an IOMMU

The card uses real addresses, and Linux tells it the guest's. If those differ, the card writes over somebody else's memory. So:

1. **The guest's memory has the same address inside and outside.** The kernel sets aside 64 MiB in one piece below 3.25 GiB, and the guest sees it at its
   real address. Only the guest's first MiB is somewhere else: Linux never lets a device use that (`reserve_real_mode`). Linux needs no change,
   and with a driver that does right the card reaches only the guest's memory.
2. **The piece is never given back** until Toren restarts, because nobody can confirm that the card has stopped. The next guest gets the same piece.
   It costs nothing extra while a guest runs.
3. **Bus mastering is off** except while a guest has the card, and the card is reset or stopped as in section 4.
4. **Only when needed.** Where the IOMMU works for the card, none of this is used, and no setting chooses it.

### What the user sees

The installer says it before the disk is touched, and asks. It never stops an installation. The answer is `cards = "shielded"` in `toren/boot.conf` if the
card is not to be used; `cards=shielded` on the boot line does the same. Then sections 3, 5 and 8 hold as they were written.

> **The network card is less protected on this computer**
>
> Toren keeps the network card's driver apart from the rest of the system. To also keep the card out of the memory, the computer needs an IOMMU, and
> Toren finds none that is on. If someone takes over the driver or the card, they could read and change everything on this computer.
>
> The computer may have one that is turned off. Look for VT-d, AMD-Vi or IOMMU in its BIOS/UEFI settings.
>
> 1 Use the network card. 2 Do not use it: no Wi-Fi or cable through it. A USB network adapter still works.

For the middle level: "But the card can reach another part of the computer, or send signals that nothing checks. If someone takes over the driver or the card, they could
disturb that part, and for example see what you type. `hwinfo` says which."

Toren cannot tell for certain whether an IOMMU is missing or only off, so the text claims neither. `security`, `hwinfo` and the log say what is missing on the running
system.

On the desktop the panel under the network icon says it too, for as long as it is so. That is also what someone sees who starts Toren from USB without installing it.

After the installation the choice is on the page Network in Settings (2026-12-28), or `settings set network.cards shielded` (or `all`) in a shell. Since 2026-12-29 going back to `all` needs the password (ADR-0028 section 8). It is
kept only in `toren/boot.conf` (ADR-0028).

*2026-12-30.* The choice applies at once, as John decided for all protections (ADR-0028 section 8). A guest keeps the cards that it was started with. So if the choice means other
cards, the kernel ends the guest, waits until each card has been reset, and starts the next one with the cards that it may have. The network is gone for some seconds, and connections and downloads stop; Settings
says so before. If every card is shielded, or there is none, nothing restarts. The guests for sound and graphics never have such a card and are not touched. A device that was not started because
a card could reach it stays off until Toren restarts.

**Tried** on two real computers with the IOMMU turned off (`iommu=off`), an Asus GL753VD and an HP with an AMD E2-9000e: Wi-Fi works (2026-12-28).

### Tests

In QEMU without an IOMMU: online through the card; `vm-host` killed in traffic, and the next guest online with the same memory; and the guest
that attacks **must succeed** in changing Toren's memory, so that the notice stays true.

## Amendment: two registers of Broadcom's Wi-Fi cards

**Decided** (John, 2026-12-28): build it without a card to try it on, so that people who have one can report. Nobody has seen it work.

Until now nothing that the guest writes to the configuration reaches the card. Linux's `brcmfmac` cannot work like that: it chooses which 4 KiB of the card's inside
it sees in the first page of the registers by writing to `0x80` of the real configuration, and wakes the card's processor for a message by writing 1 to `0x98`.
Both are registers of Broadcom's own, not of the PCI standard's.

`pci_config_write(device, offset, value)` lets `vm-host` pass these two on, and nothing else. The kernel checks all of it itself: the card is
one of those that `brcmfmac` drives and that there is firmware for (the guest's list says which, ADR-0071), it is the caller's, `0x80` gets a multiple of 4 KiB and `0x98` gets 1.

**What it adds for a guest that has been taken over:** all of the card's inside, where before it saw a part. There it can reach:

- **The computer's memory, through the card.** That is the card's ordinary way to memory, which the IOMMU limits to the guest's, as before.
- **The card's own configuration,** through registers inside the card: the kernel's rule for configuration writes does not hold against this card. It can turn off its
  interrupts or move its addresses. The port above passes on only what belongs to the card, the kernel maps registers only at the addresses that the card had when
  Toren started, so one that has moved is useless to the next guest until the computer is switched off, and interrupt remapping refuses others' interrupts. On a computer without this shield the card reaches everything anyway (the amendment above).
- **The card's settings memory.** Accepted in section 4 for all cards.

The driver also turns off the link's power saving while it restarts the card's inside. The kernel turns it off before the loan instead, and it stays off. That costs some
battery.

**Left out:** cards whose drivers (`brcmsmac`, `b43`) only use the old kind of interrupt, the BCM4360, which no free driver supports, and those in Apple's computers whose
firmware only Apple distributes. A guest for them would start in vain.

**Tests:** which cards and writes are allowed, in the kernel's self-test and in `vm-host`. QEMU imitates no such card. Tried once by hand (2026-12-28): with QEMU's Intel card
marked as Broadcom's, the guest that writes everywhere in the configuration reached `0x80` with an allowed value and nothing else.

## Sources (fetched 2026-12-25)

1. `lspci` of an Intel Wireless 7265: <https://gist.github.com/istepaniuk/afd7808b03915875e211>
2. `lspci` of two Realtek 8111/8168: <https://lkml.indiana.edu/2005.3/08196.html>
3. Intel 100 and C230 series, specification update, erratum 23: <https://www.intel.com/content/dam/www/public/us/en/documents/specification-updates/100-series-chipset-spec-update.pdf>, and datasheet volume 2, sections 12.1.48 and 12.1.49: <https://cdrdv2-public.intel.com/332691/100-series-chipset-datasheet-vol-2.pdf>
4. Intel 200 series, datasheet volume 2, sections 13.1.48 and 13.1.49: <https://cdrdv2-public.intel.com/335193/200-series-chipset-pch-datasheet-vol-2.pdf>
5. 7th generation I/O for U and Y platforms, specification update, erratum 22: <https://www.mouser.com/pdfdocs/useries-i-o-spec-update.pdf>
6. How Linux treats groups: <https://docs.kernel.org/7.3/driver-api/vfio.html>
7. Google Project Zero, "Over The Air", from the Wi-Fi card into the memory of a phone (fetched 2026-12-27): <https://projectzero.google/2017/10/over-air-vol-2-pt-3-exploiting-wi-fi.html>
