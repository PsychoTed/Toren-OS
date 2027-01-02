# ADR-0071: Graphics, sound and other devices: one way to lend a device, one service for each kind

- **Status:** Decided (John, 2026-12-28), with [priority for sound](#measured-sound-on-the-gl753vd) added; [Programs that wait](#proposal-programs-that-wait) is a proposal
- **Type:** Architecture, security boundary
- **Supplements:** [ADR-0018](0018-realtime-and-audio.md), [ADR-0022](0022-driver-strategy.md), [ADR-0067](0067-lending-a-network-card-to-the-driver-vm.md)
- **Date:** 2026-12-28

This is a design. Steps 1 and 2 of its [order](#order) are built and measured. No other figure in it is measured on Toren unless it says so.

## Context

Toren has network through Linux's drivers: a small Linux guest borrows the network card, and the IOMMU keeps the card inside the guest's
memory (ADR-0067). It works on real computers. Next are graphics, sound and the rest.

The owner's thought (2026-12-27): the logic should be the same for a network card, sound or graphics, and the difference is
how many parts each needs access to. **That is right for the lower half and wrong for the upper half.**

| | Network | Sound | Graphics |
|---|---|---|---|
| **Lower half: getting the device to its driver** | | | |
| Registers, interrupt, memory through the IOMMU, reset, restart after a crash | yes | same | same |
| Functions that must go along | the card | the controller; it shares its slot with three chipset functions | up to four: graphics, HDMI sound, USB-C, its power control |
| Help from the firmware's ACPI code | none | sometimes, for the amplifier | often on laptops: power, and the card's own firmware |
| Firmware files | 0–2 MB for one card | none or small | NVIDIA's for RTX 20–40: about 62 MB [1] |
| **Upper half: what programs do with it** | | | |
| Who talks to it | one service | one service | **every program that draws** |
| What is sent | small packets, copied | a steady, small stream | **programs** that run on the card, and gigabytes of memory shared with it |
| Hard requirement | none | never late | much data, and never late for the next picture |
| State lost in a crash | connections survive | a click | each program's textures and shaders |
| Can deceive the user | no: TLS | no, but it hears the microphone | **yes, if it owns the screen** |

A graphics card is a computer of its own that runs code from many programs at once. Lending it is the small part. The large part is a service that
lets many programs use it without reaching each other, and a rule for who owns the screen.

## Decision

### 1. One way to lend, a closed list of device kinds

`vm_lend` stays the only way a device reaches a guest. It has one list of kinds, now only *network*. *Sound* and *display controller without the
screen* (section 4) are added when they are built. Each kind says how the device is reset, which functions go along, and what happens without a
reset. Everything else in ADR-0067 holds unchanged: Linux never writes real configuration, the guest is an enemy, and memory is free only when the
IOMMU has confirmed that the device is detached.

### 2. One guest for each kind, not one for all

| Guest | Knows | Must therefore not have |
|---|---|---|
| Network | traffic, Wi-Fi password | microphone, pictures |
| Sound | what is played, and the microphone whenever it likes | network |
| Graphics | the pictures of all programs that use it | network, microphone |

A single guest would save about 64 MiB for each one spared. But then one hole in a Wi-Fi driver could listen to the room and send it away. Each
guest starts only when the computer has the device and something wants to use it.

### 3. Drivers are fetched after the installation, as whole guests

Owner's direction (2026-12-27): use Linux's drivers, and let them be loaded online after the installation.

- **The ISO has the network guest** and what gives a picture today: the firmware's framebuffer with drawing on the CPU. That is enough to install and get online.
- **A driver package is a whole guest,** kernel, programs and drivers built together, not loose Linux modules. So a module can never meet
  the wrong kernel. Firmware lies beside it in parts, and only the parts that the computer's devices need are fetched.
- **The system lists each package by name, length and SHA-384.** The list is part of the system image, which the owner's offline key signs
  (ADR-0058). So the server need not be trusted (GitHub can host them), no new key is needed, and a package always fits its
  Toren. The price: a fixed driver needs a new release of Toren.
- **Kept on Toren's own disk area, checked each time a guest starts.** The packages of both system slots are kept, or a return to the old
  version would lose its graphics.
- **Without network:** the same files from a USB stick, fetched on another computer. Everything works without them, but slower and silent.
- **Licences:** each package is published with Linux's source, as the network guest is. Firmware is passed on unmodified with its
  terms. NVIDIA's, AMD's and Intel's terms allow that (read 2027-01-01). NVIDIA's is published; AMD's and Intel's come when Toren can use those cards.

**How a device finds its package (2027-01-01).** The owner's objection: if every device has to be programmed in by hand, the design is a dead end. So:

- **Each guest comes with a list of the devices that its drivers take, made from Linux's own tables when the guest is built.** That is how Linux itself finds a
  driver. A new Linux brings the new cards, and nobody writes numbers. `tools/driver-vm/devices/rules.txt` has the few exceptions, each with its reason.
- **The lists are in the system,** signed with it, also those of packages that are not on the computer. So Toren can say of every device: it works, a package for it can
  be fetched, or there is none.
- **Nobody keeps versions by hand.** A weekly job on GitHub looks for a newer Linux and newer firmware, builds, and opens a pull request with the checksums and lists. A
  person merges it, and a signed update of Toren brings the new list. Packages that were published stay, for the versions of Toren that point to them.
- **The packages come from Toren's own GitHub releases** (the owner, 2027-01-01), also AMD's and Intel's later. Looked at first: GitLab.com's copy of linux-firmware allows 60
  anonymous requests an hour for an address, kernel.org has only whole archives to download, and nobody else has the guest itself. The checksum decides, not the
  address, so another source can be added.
- **A list gives no rights.** What kind of device may be lent at all, and how it is reset and shielded, is still decided by the kernel (section 1, ADR-0067). A
  device of a kind that was never decided stays unused, whatever a list says.
- Built so far: the lists, and the kernel lends by them instead of by lists of its own. It keeps the limits that are about safety: the kinds, the sound controllers that it can
  stop, and the NVIDIA cards whose real configuration it knows where to hide. It can also start a package whose files a
  program hands in, after it has checked a copy of its own (`driver_package`, [ABI.md](../ABI.md)). `driver-service` fetches them from Toren's releases on GitHub, with
  a box in the installer and a switch in Settings ([DRIVER_VM.md](../DRIVER_VM.md), "Driver packages").

### 4. The screen stays with Toren

ADR-0022 section 5 stands. The card draws into memory; Toren's compositor puts the result on the screen. A guest that has been taken
over can then spoil or read the pictures of programs that use it, but cannot draw a false password dialog, move a real one or see it.

This divides computers into three:

| | Computers | What happens |
|---|---|---|
| A | **Two graphics units**, the screen on one of them: most gaming laptops | The other is lent. Nothing is given up. **First** |
| B | A graphics card **and** built-in graphics in a desktop | As A, if the screen's cable is in the motherboard |
| C | **One unit** for everything | Stays on the CPU until section 8 is decided |

In C the unit that draws and the one that feeds the screen are the same PCI device. Lending it gives away the screen.

### 5. How a program uses the card

```text
program: Mesa (Vulkan)              | Toren's memory                    | graphics guest
  "/dev/dri/renderD128" (answered   |  command ring    (each program)   |  virglrenderer, one process for each program
   by Toren's Linux library)  ----> |  data            (each program)   |  Mesa's real driver -> Linux's driver -> card
                                    |  finished pictures -> compositor  |
```

**The protocol is `virtio-gpu` with Venus,** which passes Vulkan calls on. Reasons:

- **Ordinary programs already have the client.** The runtime that Flathub's programs use is built with Mesa's `virtio` driver, for both 64-bit and
  32-bit x86 [2]. Toren's Linux library has to answer as such a card; the programs are not changed.
- **It is the same for all three makers,** and one process for each program is what it was made for [3].
- It is what Mesa goes on with: Google's alternative was removed in December 2026, and the older VirGL has no maintainer [4][5].
- OpenGL comes on top through Mesa's Zink.

**The faster kind comes second.** With *native context* the program has the card's real Mesa driver, and only the kernel calls are passed on. It exists for
AMD and for Intel's `i915` driver, also in QEMU's list, but **not for NVIDIA** [6]. Flathub's runtime does not turn it on [2]. It is added for AMD and
Intel if measurements show that Venus costs too much.

This turns the usual arrangement around: normally the programs are in the guest and the card outside. The protocol does not mind, since both ends only see shared memory.

**Which app gets the card (John, 2026-12-30).** It should choose by itself, and the user can change it for each app. So the Permissions page of an app that can use a card says who draws
([ADR-0065](0065-an-app-library-with-flathub.md), "What an app may do"): *Automatic* at first, or always the card, or always the processor. Automatic means:

| The computer has | The desktop and ordinary apps | Proton |
|---|---|---|
| No graphics unit that Toren can lend | Processor | Processor |
| One built in and a card | The built-in one | The card |
| Only one | That one | That one |

Built so far: the card for Proton, and for others only when the user has chosen it. Browsers follow when they have been tried on a real card. The desktop on the built-in unit, and
computers with only one (section 8), come later; the choice can then name the built-in unit too.

### 6. Pictures without copies, and what they cost

- **Shared memory is ordinary RAM that Toren owns,** never the card's own memory. The card's memory stays with the guest. Vulkan allows this:
  the program sees one kind of memory that it can write to and one that only the card reaches.
- **Three separate areas for each program:** commands, data, and finished pictures. Another program's areas are never mapped. Toren owns the
  memory, so nobody can shorten it or take it away while it is read, which was one reason for ADR-0055's safety copy. The other remains: the guest or
  the program can draw in a picture that is being shown. The compositor reads it as pixels only, never as sizes or addresses, so the worst is a torn picture.
- **What moves, for 1920 × 1080:** a picture is 8.3 MB. The card writes it to RAM itself, the compositor draws it to the screen as it does today. One copy
  by the card, one by the CPU. At 60 pictures a second that is 0.5 GB/s each; in 4K 2 GB/s. The CPU's copy is what will hurt in 4K.
- **Delay:** the card's copy takes an estimated 1–3 ms on PCI Express 3.0 (x16 to x4). To that come two wake-ups through `vm-host` for each picture, not
  measured. A game that sends a picture just after the screen was drawn waits for the next, as everywhere.

**What the kernel lacks** (separate decisions, when their step comes):

| Lacks | Today | Needed for |
|---|---|---|
| Memory that is given to a running guest and taken back | Fixed when the guest is made. ADR-0067 relies on it | Programs that come and go. Taking back must wait for the CPU's nested tables and the IOMMU |
| Larger guests | Four objects, 192 MiB | The graphics guest, at a guess 512 MiB |
| Several CPUs in a guest | One | Venus compiles shaders in the guest. One CPU is enough to show that it works, not for games |

### 7. When it crashes, and when many share

- **The guest ends or the card hangs:** programs are told that the device is lost, which Vulkan has an error for. Many games then end. The desktop, the
  terminal and every dialog go on, since they never used the card. The device is reset and the guest is started again, at most three times, as for the network.
- **One card, many programs:** Linux's driver gives each its own address space on the card and takes turns. Toren limits what each may have in shared memory and
  how many can use it at once.
- **What does not hold:** a program that can break into the guest through the card's driver sees the pictures of the others that use it. It does not get
  Toren, files or network. A program that shows secrets can be kept on the CPU. The driver is the only way: taking over one's own render process
  is not enough, since each has a user of its own and a short list of system calls (docs/DRIVER_VM.md, "What keeps the programs apart in the guest").
- **A program can hang the card for all.** Linux resets it after a while, and does not always succeed.
- **Permission:** the card is something that a program is given, like the network. Toren's own dialogs never use it.

### 8. Computers with one graphics unit: later, and the owner's decision

Most office computers and the Raspberry Pi are here (the Pi has no guest, and gets a driver of its own for V3D). Three ways, all with a price:

1. **Lend it all, screen included.** Everything gets fast. A guest that has been taken over can then show anything and read all that is on the screen,
   the recovery key too. It never gets the keyboard, but it can place a false button under the pointer.
2. **Split it:** Toren keeps the part that feeds the screen. Intel's newer units can do it in hardware (SR-IOV), in Linux's `xe` driver only for Panther
   Lake when it was last listed [7]. Older ones would need Toren to check every access to the shared tables, which is a large driver of its own.
3. **Stay on the CPU.** Safe, and what happens until something else is decided.

Recommendation: 3 now, and investigate 2 when A works. Not 1 without asking the user on each computer.

### 9. Sound: two ways in, one service

The Toren Audio Service of ADR-0018 mixes, and programs reach only it.

- **Built-in sound: through a guest.** Each laptop wires its sound chip differently, and Linux has those corrections. Newer laptops also need signed firmware
  for a signal processor, at least for the microphone [8].
- **USB sound cards for music: Toren's own driver,** as ADR-0018 says. One public standard covers most of them, and nothing stands between. It needs
  isochronous transfers, which `xhci-driver` does not have.

The deadlines decide. A film or a game is content with 10–20 ms of buffer, music with 64 samples needs 1.3 ms. The guest's own timer could be 10 ms late when it was
idle until DOS-326 (ADR-0044), so ordinary sound is driven by the controller's interrupt. The real-time work in ADR-0018 is required for music, not for ordinary sound.

**The sound controller has no reset of the PCI kind** as far as we know, only one in its own registers. It shares its slot with the chipset's
ISA bridge, power control and SMBus, which then form one group [9]. None has a driver in Toren, so it can be lent by ADR-0067's rules. **Decided** (John,
2026-12-28): a sound controller without a reset may be lent as network cards are, when the IOMMU confirms the detach. That says nothing about computers without an
IOMMU, where sound is not lent.

HDMI sound belongs to the graphics card and follows it.

### 10. Everything else

| Device | Way | Why |
|---|---|---|
| Printers, scanners | A program for IPP and eSCL over the network or USB; no driver | Newer ones speak a common language [10]. Old ones: later, in a sandbox |
| Webcams on USB | Toren's own (USB Video Class), or a guest | One standard. Needs isochronous transfers, as sound does |
| Laptop cameras without USB (Intel IPU) | Guest, late | Large, new and different in each laptop |
| Bluetooth | The adapter to a guest with Linux's Bluetooth, over the USB forwarding that exists | Adapter often shares a chip with Wi-Fi. Keyboards over Bluetooth would pass the guest: **not allowed for passwords** without a decision |
| Gamepads, drawing tablets, touch screens | Toren's own HID | Exists for USB and I2C, needs more kinds |
| Fingerprint readers | Never to a guest | They unlock the computer |
| Card readers, Thunderbolt | Later | Thunderbolt brings new PCI devices while running, which the IOMMU must meet first |

**What each of them lacks before a downloaded driver would be of any use** (looked up in the code, 2027-01-01):

| Kind | Linux has the driver | What Toren lacks |
|---|---|---|
| Bluetooth | yes (`btusb`) | Handing such an adapter to a guest, Linux's `bluetoothd` in it, a protocol for pairing, a window for it, and the way for sound. First the decision about keyboards |
| Webcams | yes (`uvcvideo`) | Isochronous transfers in `xhci-driver`, a camera service that programs ask, a permission for it in each app's page, and its counterpart in the Linux library |
| USB sound | yes (`snd-usb-audio`) | Isochronous transfers, and the choice between our own driver and a guest |
| Sound over HDMI | yes, in the card's own driver | The card in a guest that also plays sound, or the sound function on its own. Cards that show the screen cannot be lent yet (section 8) |

### 11. Computers without an IOMMU

How a card is lent there is being designed as an amendment to ADR-0067, for network cards. What is decided there can hold for sound too. **Not for graphics:** a
graphics card runs programs' own code, so a fault there reaches all memory. That needs a decision of its own.

## Order

Each step ends in something that can be tried. K = needs the kernel. **Decided** (John, 2026-12-27): sound first, then the RTX 2060. The whole
document was decided on 2026-12-28. What it leaves to the owner, such as computers with one graphics unit (section 8), is asked when it comes.

1. **Look first.** `hwinfo` shows for graphics and sound: numbers, group, kinds of reset, size of the memory windows, and which unit has the screen. Read only.
2. **K: sound through a guest, on the GL753VD.** Its IOMMU and lending already work, with two network cards. A tone for ten minutes while the CPUs are busy.
   **Measured:** missed deadlines with 20, 10, 5 and 1.33 ms, and the time from interrupt to guest (mean, 99.9 %, worst). Those times are the ones that graphics needs to know too.
3. **The audio service** with volume, and sound for Linux programs behind PipeWire's or PulseAudio's socket. Wine and videos get sound.
4. **K: driver packages,** with sound as the first.
5. **K: a second graphics card is lent, without Toren programs.** On the laptop with the RTX 2060: Linux starts the card, draws a picture and
   writes it to shared memory; Toren shows it in a window. **Measured:** pictures a second, delay, and whether the card survives ten restarts.
6. **Venus for one program** (`vkcube`), then K: memory that comes and goes, several programs, more CPUs.
7. **Proton.** DXVK 3 needs Vulkan 1.4 [11]. Then native context for AMD and Intel, and 4K.
8. **Section 8** is decided with what has been measured.

Sound comes before graphics because it is much smaller, uses the same parts, and gives the measurements that show whether graphics this way is reasonable.

**The first graphics card is the RTX 2060, not the GTX 1050.** The open driver cannot raise the clock on the GTX 10 series, but can from RTX 20 on [12].
NVIDIA's closed driver for it ends with series 580 [13]. The card in the GL753VD may well start, but slowly.

### What can stop it

- **Laptop cards that will not start in a guest.** Some get their firmware (VBIOS) from ACPI, which a guest does not have; others have failed on just that [14]. Toren
  can run ACPI code itself (ADR-0035) and hand the result over. Step 5 shows it.
- **Venus on NVIDIA's open driver** is not among the combinations that Mesa lists as tested [3]. If it fails, NVIDIA needs another way, and AMD should go first.
- **Wake-ups through `vm-host` are too slow.** The kernel can then pass on the interrupt itself, as ADR-0067 section 6 foresees.
- **AMD's built-in graphics** of the HP's kind flickers in 4K with the IOMMU on, so Linux turns the IOMMU off there [15].

### Measured: sound on the GL753VD

2026-12-28; all figures are in [DRIVER_VM.md](../DRIVER_VM.md#listening-and-measuring). Periods of 10 and 5 ms, two in the buffer, are clean, also with seven of eight processor threads
busy. 1.33 ms is not, as expected: it stays with the real-time work of ADR-0018. **The design stands, with one addition.**

The misses that there were came in the first step of a busy run, while the rest of Toren was still starting. The scheduler lets every thread run for 10 ms in turn
and knows no priorities, so with more threads than processors the sound can wait for a whole period. That this is the cause is likely, not proven.
**So the kernel gives the sound guest and the audio service priority over ordinary threads.** It comes with step 3, with a limit, so that a guest that
never rests cannot take a processor from everything else, and with the same measurement during startup.

### Proposal: programs that wait

**Status: Proposal.** The rest of this ADR is decided; this section is not until John has said so.

With every core busy, a download from a cable fell to 0.1 MB/s (figures below). A packet passes the driver guest, `vm-host`, the network service and the
program, and each of them slept until the next tick of a busy core, 10 ms at a time. The same holds for anything that several
programs do together: a key press, a file, a window.

Priority for the network, as sound has, was tried and rejected. Anybody on the network could then take time from the desktop, it did not
help enough (the program that downloads waits as well), and it could disturb the sound.

**Instead, a thread that has used less than 10 ms of the last 40 takes a core from one that has used more, when it wakes.** It holds for every thread
and asks nobody for a right.

- **Sound is still first.** Urgent threads are chosen before all others and take a core from light ones too.
- **Who computes or polls is not light.** A thread that a tick finds after at least half a tick without a pause, or that gives its core away with `yield`,
  is an ordinary one for 40 ms. Without this, a program with two threads that take turns took 1.8 times as long on a computer with one core.
- **Nobody can take whole cores.** A core gives light threads at most 20 ms of each 40 before others, however many they are. That also bounds a flood from the
  network.
- **The rules for a core's two threads (ADR-0075) are unchanged**: they are applied to what was chosen.

Measured in QEMU with its clock tied to the number of instructions, one 1 MB download at a time, with programs that only compute on every core. The driver
guest and the emulated card are the same in both. Not measured on a real computer.

| | before | after |
|---|---|---|
| 2 cores, idle (8 MB, one run before, four after) | 9.8 MB/s | 6.7, 10.7, 11.2 and 11.8 MB/s |
| 2 cores, both busy | 0.10 MB/s | 2.3 to 2.8 MB/s |
| 2 cores with 2 threads each, idle (8 MB) | 7.9 to 8.3 MB/s | 7.9 to 8.6 MB/s |
| 2 cores with 2 threads each, all busy | 0.28 to 0.30 MB/s | 1.8 to 2.1 MB/s |
| Sound during a download, 2 cores, both busy, 5 ms periods | 246 missed, 1728 played; 214 missed, 1874 played | 97, 117 and 153 missed, 2400 played |
| Sound during a download, 2 cores, otherwise idle, 5 ms periods | 69, 104 and 123 missed, 2400 played | 128 missed, 2400 played |

What it costs, in the same way on 4 cores:

| | before | after |
|---|---|---|
| A call between two programs on one core, and back | 17 µs | 18 µs |
| There and back between two threads of a Linux program | 32.5 µs | 32.5 µs |
| A Linux program looks a file up | 95.8 µs | 95.7 µs |
| 3 threads compute, a 4th looks 200 files up | 111 to 112 ms | 111 ms |
| A program that computes on all 4 threads of 2 cores (sorting) | 4242 rounds/s | 4238 rounds/s |

The emulated sound guest misses periods even alone, so only the comparison says anything.

## Alternatives considered

- **The same for everything:** a `gpu-service` that passes packets like `net-service`. The copies alone would be gigabytes a second, and programs need shared memory.
- **Drivers of our own.** Only AMD's in Linux is over 4 million lines [16]. Redox, with many more years behind it, has none yet [17].
- **Port NVIDIA's open kernel driver (MIT)** as Haiku has, for GTX 16 to RTX 30 [18]. A real alternative for one maker, without Linux. It is kept in mind if step 5 fails. It also
  helps section 8 on computers with only an NVIDIA card.
- **Copy the project `nvdriver`.** Its code is written from a decompiled closed driver. Nothing from it is used.
- **Wait for Nova,** Linux's new NVIDIA driver. It is not ready for users, without a date [19]. When it is, a new package has it, and nothing in Toren changes.
- **Linux programs in the same guest as the card.** Faster, and simplest to build. But files, windows and permissions would be Linux's, against ADR-0017.
- **Loose modules for one common guest.** Smaller downloads, but every pair of kernel and module has to fit, and all kinds would share a guest.

## Consequences and accepted drawbacks

- The computer in front of most people (one graphics unit) gets no faster graphics from steps 1–7. That is the price of section 4.
- Memory: 64 MiB for sound, at a guess 512 MiB for graphics, while in use.
- Games on Toren will be slower than on Linux. How much is not known before step 6.
- A driver fix needs a Toren release.
- The kernel was last noted at 712 of at most 768 KiB. Memory for running guests and several CPUs will not fit without a review of its size first.

## Open questions

1. Does the sound controller of the GL753VD work with the ordinary driver, without its signal processor?
2. Does the RTX 2060 laptop have its IOMMU turned on, and are the card's four functions alone in their group? `xhci-driver` tries one of them today (#333).
3. Does the card's memory window fit below 4 GiB, where a guest's addresses end today?

## Sources (fetched 2026-12-27)

1. Size of NVIDIA's firmware: <https://www.phoronix.com/news/NVIDIA-Big-GSP-Firmware-Dump>
2. How Flathub's runtime builds Mesa, release 25.08: <https://gitlab.com/freedesktop-sdk/freedesktop-sdk/-/blob/release/25.08/elements/extensions/mesa/mesa.yml>
3. Venus: <https://docs.mesa3d.org/drivers/venus.html>; one process for each context: <https://collabora.com/news-and-blog/blog/2025/01/15/the-state-of-gfx-virtualization-using-virglrenderer>
4. <https://www.phoronix.com/news/Mesa-27.0-Drops-GFXSTREAM>
5. <https://phoronix.com/news/mesa-26.1-released>
6. Native context, what is needed: <https://www.qemu.org/docs/master/system/devices/virtio/virtio-gpu.html>
7. `xe` and SR-IOV, June 2025: <https://lkml.indiana.edu/hypermail/linux/kernel/2506.3/09825.html>
8. Intel sound and its signal processor: <https://thesofproject.github.io/latest/getting_started/intel_debug/introduction.html>
9. Group of the sound controller, 100 series: <https://forums.unraid.net/topic/54546-will-it-possible-to-isolate-hd-audio-on-skylake-in-the-future/>
10. IPP Everywhere: <https://pwg.org/ipp/everywhere.html>
11. <https://github.com/doitsujin/dxvk/wiki/Driver-support>
12. Clocks in `nouveau`, NV130 (GTX 10) and NV160 (RTX 20) on: <https://nouveau.freedesktop.org/PowerManagement.html>
13. <https://www.tomshardware.com/pc-components/gpu-drivers/nvidia-to-axe-maxwell-pascal-and-volta-gpus-with-end-of-driver-support-580-series-drivers-will-be-the-last-to-support-gtx-900-and-1000-cards>
14. An MX330 that did not start: <https://dipankardas-portfolio.pages.dev/blog/proxmox-laptop-gpu-passthrough-failure>
15. Linux, Stoney Ridge: <https://lkml.iu.edu/hypermail/linux/kernel/1912.2/06507.html>
16. GPU drivers outside the kernel (CCS 2025): <https://www.cl.cam.ac.uk/research/security/ctsrd/pdfs/202510-ccs-gpu-driver-compartments.pdf>
17. <https://doc.redox-os.org/book/ch04-09-graphics-windowing.html>
18. <https://discuss.haiku-os.org/t/haiku-nvidia-porting-nvidia-driver-for-turing-gpus/16520?page=19>
19. Nova, October 2026: <https://www.phoronix.com/news/Nova-Driver-LPC-2026>
