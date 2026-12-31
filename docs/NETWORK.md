# Networking: online from the ISO

How Toren gets a machine online without the user looking for a driver. The architecture is
[ADR-0032](adr/0032-network-stack-and-browser-track.md) (everything in user mode, network as a
capability); this file is the driver plan and the status. **Today** Toren gets online through
Linux's drivers in the driver VM, on real computers with the Wi-Fi of a Surface Pro 2, an HP and an Asus laptop and the wired card of the Asus
([DRIVER_VM.md](DRIVER_VM.md#which-cards)); through the Raspberry Pi 5's own port; and through a standard USB network adapter, tried in QEMU only (step 2).

**The rule:** the network driver is the one driver that can never be downloaded, because every other
download goes through it. So it is on every ISO and every installed disk, and nobody has to buy an adapter
to get online (owner decision, 2026-12-22).

## Routes

| | Route | Covers | Status |
|---|---|---|---|
| Main | **Linux driver VM**, on the ISO with drivers and firmware ([DRIVER_VM.md](DRIVER_VM.md)) | Wi-Fi and wired cards that Linux knows. USB devices and PCIe cards. Without an IOMMU a PCIe card is less protected, and the user is told | In the ordinary ISO since 2026-12-23: Wi-Fi and wired cards, on USB and PCI, with their firmware. Few of them have been tried |
| Fallback | **Phone by USB cable**, and USB Ethernet adapters that follow the standard (CDC-ECM/NCM in `xhci-driver`) | Any machine with a USB port Toren drives; some phones | ECM adapters written, tried in QEMU; NCM next, kept small |
| Virtual machines | `virtio-net` (`1af4:1041`) | QEMU and others | Planned |
| Wired gap | **Native drivers for one or two wired card families** | Machines without virtualization, which the VM leaves out, and better protection without an IOMMU | Decided 2026-12-22, after the VM steps |

`net-service` (addresses, names, connections) is the same for all routes and is built first.

### Native drivers for one or two wired families

On a machine without an IOMMU the VM can take a PCIe card only with less protection, and without VT-x or AMD-V there is no VM. A wired
card there needs a native driver. The owner decided on 2026-12-22 to write **one or two**, as an
exception in [ADR-0022](adr/0022-driver-strategy.md), after the VM steps. The candidates: four families cover most wired ports on ordinary PCs (an estimate, not a
measurement):

| Family | PCI IDs | Reference (license) |
|---|---|---|
| Realtek RTL8111/8168, RTL810xE | `10ec:8168`, `8161`, `8136` | FreeBSD `if_re` (BSD-4-Clause: facts only), OpenBSD `re(4)` |
| Intel 82574L, 82583V, I217, I218, I219 and older on-board parts | `8086:10d3`, `150c`, `153a`, `153b`, `155a`, `1559`, `15a0`–`15a3`, `156f`, `1570`, `15b7`, `15b8`, ... (about 60 for I219 alone) | FreeBSD `e1000` (BSD-3-Clause) |
| Realtek RTL8125, RTL8126, RTL8127, Killer E3000/E5000 | `10ec:8125`, others from the source | FreeBSD/OpenBSD `rge` (BSD-2-Clause) |
| Intel I225, I226 | `8086:15f2`, `15f3`, `125b`, `125c`, ... | FreeBSD `igc` (BSD-3-Clause) |

Each needs a retire profile in the kernel ([ADR-0034](adr/0034-driver-manifests.md)). The hardware test log
lists every network controller (`hwinfo`), so the choice follows what the machines have.

## USB: what adapters and phones really offer

* **USB Ethernet adapters.** The common chips offer a standard mode next to the vendor's own one, in
  a separate USB *configuration*. The driver looks through the first four and selects the one with ECM.
  No real adapter has been tried yet:
  * RTL8156 (`0bda:8156`): configuration 1 vendor, 2 NCM, 3 ECM.
  * RTL8153 (`0bda:8153`): an ECM mode exists (Linux has `r8153_ecm` for it).
  * ASIX AX88179A: ECM and NCM. The older AX88179 and AX88772 are not covered by this claim.
  * An adapter with only a vendor mode does not work.
  * The standard mode can be slower than the vendor mode; Linux developers call NCM on the RTL8156
    "sub-optimal". Good enough to get online.
* **Android phones as the way out** (USB tethering). This works with *some* phones, not with "almost
  any":
  * Google Pixel from the Pixel 6 tethers with NCM. Covered.
  * Others vary by maker and model: many still use RNDIS. Some can be switched to NCM with a
    developer command, which is not "out of the box".
  * **RNDIS is not planned.** It is a Microsoft protocol that Linux maintainers have tried to disable
    since 2022 because they consider it impossible to make safe against an untrusted device. (On
    2026-05-31 that patch was still not merged.) If phones without NCM turn out to matter, RNDIS is a
    separate decision: its parser would run in `net-service`, never in the USB driver.
* **iPhone:** tethering uses Apple's own protocol and a pairing step. Not planned.

## How the parts fit

```
USB adapter / phone          Linux driver VM         native driver, if any
      |                            |                         |
 xhci-driver (DMA)            VMM (no DMA)              driver (DMA)
      | raw USB transfers          | Ethernet frames         | Ethernet frames
      +----------------------------+-------------------------+
                                   v
        net-service (no DMA, no files, no display)
          NCM/ECM unpacking, smoltcp: ARP, IPv4, IPv6, DHCP, DNS, ICMP, TCP, UDP
                         |  one endpoint per client
                         v
          programs with the network capability
```

* **A driver with DMA does not parse network data.** `xhci-driver` finds the interface, does the USB
  control requests and moves whole bulk transfers. Unpacking NCM blocks and everything above happens in
  `net-service`, which has no DMA. This is the split used for disks, where `part-server` parses the
  partition table instead of the disk driver.
* **The link interface is neutral:** `net-service` does not know whether a driver, the VM or a test is behind it.
  A driver offers a link with one call to `net-service` (address, frame size, framing, shared memory and a
  notification; `user/net-link.rs`, the driver's part in `user/net-device.rs` and `user/link-device.rs`). After that no frame needs a call, so a slow or dead `net-service`
  never blocks the USB keyboard.
* **Neither side can crash the other.** There are two memory objects, one per direction. Each side writes
  only its own, which it created and nobody can take away, and maps the other's read-only: if that one is
  revoked it reads as zeros instead of faulting. Indices and lengths are checked, and a frame is copied out
  before it is parsed.
* **Programs** ask for the status, a name or a ping (`user/net-protocol.rs`). At most eight such requests wait
  at a time, for all programs together.
* **A TCP connection is a capability** ([ADR-0053](adr/0053-tcp-and-udp-for-programs.md)) with an endpoint of its own in
  `net-service` (`user/net-service/src/doors.rs`), so the kernel tells when its last holder is gone. No call waits: a
  program asks, and sleeps on a notification when the answer is `ERR_WAIT`. A lost network ends the connections.
* **127.0.0.1** (`user/net-service/src/loopback.rs`): a program can `BIND` a TCP socket there, and only the program itself and
  those that it started can connect to it. Bytes go from one end straight to the other, also while the machine is offline. Every TCP socket
  begins there, and moves to the network when it connects to another machine or listens for others.
* **UDP sockets** work the same way, one datagram a call. A socket hears only those that it has sent to. A datagram for a
  machine nearby that is not there is dropped after three seconds, with what waits behind it.
* **Questions to a name server that a program wrote itself** (`user/net-service/src/names.rs`): Linux programs bring their
  own resolver, and ask port 53 of this machine (127.0.0.0/8) with an ordinary UDP socket. `net-service` checks that it
  is one plain question, gives it a number and a port that nobody can guess, and asks the network's name servers. The
  answer comes to the same socket, and has to fit in one packet. One program can have four questions waiting.
* **A capability with fewer rights** (`LIMIT`) is what a program gets that the user starts. `net-service` makes it with the
  rights and a number of its own in the badge, and it cannot be turned into one with more. The program, with those it
  starts, may have 192 sockets on the network, 128 others and four waiting requests. The shell's `udp` uses one too. `CHANGE` gives it other rights while the
  program runs, and ends at once what it may no longer do (`rights.rs`). That is how the user takes the internet from an app.
* **`fetch` is a program of its own** (`user/fetch`), because what a server sends is a stranger's: it gets a capability for the
  internet and the home network, the page's address, and nothing else. What it receives is written as plain text, without control characters. Its
  exit code tells the shell what went wrong. `toren-net` (calls, no heap) and `toren-web` (connections with or without TLS) are for other programs too.
* **`packages`** does the same for the shell command `apps` ([ADR-0065](adr/0065-an-app-library-with-flathub.md)): it gets the internet, not the home network, and the folder `/apps`.
* **An app** gets the internet when its manifest asks for `network` (apps/README.md). The kernel makes the capability, with
  the one right `connect` and a number of the app's own in the badge.
* **The weather app** (`apps/weather`) is the first one. `user/toren-weather` asks for the forecast and reads the answer, and has no
  window, so the desktop's panel can use it later. The user chooses a country, a town and a weather service. The 92,000 towns are in the
  program (`tools/towns.py`, from GeoNames), and so is the search: nobody outside sees what is typed. Only services that cover the town are offered:

  | Service | Covers | Terms (read 2026-12-24) |
  | --- | --- | --- |
  | [Open-Meteo](https://open-meteo.com/en/terms), used until the user chooses | The world | Data CC BY 4.0. **The server is free only for non-commercial use:** no subscriptions and no advertising, and fewer than 10,000 questions a day. Keeps logs for 90 days. |
  | [MET Norway](https://docs.api.met.no/doc/TermsOfService) | The world, finest in the Nordic countries | Data CC BY 4.0, also for commercial use. Wants the program's name and a place where its makers can be reached (`User-Agent`), no new question before the answer's `Expires`, and at most 20 questions a second from all users together. The name Yr may not be used. Logs the address and the position. |
  | [SMHI](https://www.smhi.se/en/services/open-data/conditions-of-use-1.33347) | The Nordic countries except Iceland, and the Baltic ones | Data CC BY 4.0, also for commercial use. No unnecessary questions. |

  All get the town to a tenth of a degree, and see the address the question comes from. No question names a user or an installation, and only
  MET Norway is told that Toren asks. The window says so for the chosen service, with the source and the licence. An answer is kept in memory for as
  long as its service says that it is the newest, at most three hours, but not when the app is closed.
  Whoever sells Toren, or ships it with something that is sold, must pay for Open-Meteo's server or put another service first. MET Norway advises
  programs with many users to ask through a server of their own, which Toren does not have.
  To add a service, write a file like those in `user/toren-weather/src/services` and a line in `SERVICES`. It must allow questions straight from the
  users' machines without a key, and offer TLS 1.3. The national services of more countries are welcome.
* **Linux programs** started with `linux <program>` reach the internet, and the home network with `linux --home <program>`.
  With `linux --listen <program>` others can connect to it over TCP, until it ends. Whoever reaches the machine can, so also the internet if the
  machine has a public address. A port that somebody listens on belongs to one program at a time.
  An installed app that asks for the network reaches the internet, and the home network when the user allows it: a window asks when the app first tries, and its Permissions page has a switch
  ([ADR-0065](adr/0065-an-app-library-with-flathub.md#what-an-app-may-do)). Their calls are translated in `linux/src/inet.rs` ([COMPATIBILITY.md](COMPATIBILITY.md#network)). In QEMU, Ubuntu's own `curl` fetched a page (2026-12-23).
* Toren does not answer pings from others.
* **The clock** (ADR-0056): `net-service` asks a time server when the machine comes online and every four to six hours,
  and sets the clock. It asks the servers that the network names (DHCP option 42), otherwise `time.cloudflare.com`, which
  sees the machine's public address and nothing else. `time` in the shell says if the time is from the network.
  `time=off` on the boot line, or `time = "off"` in `toren/boot.conf`, turns it off: then no server is asked. The test case
  `network-time` is a network that names its own time server.

## Steps

1. **`net-service`**: link interface, DHCP, DNS and `ping`, IPv4 only so far. **Written**, with host tests
   against a small network of our own. The kernel starts it at boot (`kernel/src/net.rs`), and the shell has
   the network capability for `net` and `ping`.
2. **USB networking in QEMU** (`usb-net`, which offers ECM), so that step 1 has a real driver under it.
   **Works** (`user/xhci-driver/src/ecm.rs`, `target/endpoint0/net.rs`; test case `usb-net`): address, ping,
   unplugging and plugging in. The driver of each controller has its own sender on `net-link`. Also tried by hand:
   behind a hub, a flood of frames, a restarted `net-service`. No real adapter has been tried. Left: NCM, with
   damaged blocks in the tests, and a phone.

   Limits: one adapter at a time. A name server that is silent for two seconds, or cannot answer, goes last for five minutes, and the next one is asked. An adapter whose transfer fails is left alone until it is plugged in again. If
   `net-service` is restarted, the driver notices at the next frame from the network that nobody takes for three
   seconds.

   **The Raspberry Pi 5's own port** (`user/gem-driver`, a driver of our own like those for one or two families of wired
   cards, ADR-0022) plugs in like the USB one. It works on a Pi 5 (2026-12-23). QEMU has the same controller, but
   in no machine that runs Toren, so tests in the repository cover only its registers and buffer rules. A flood of 4000
   packets went through without a loss in a QEMU changed for that.
3. **TCP and UDP sockets** for programs, with the per-program network capability ([ADR-0053](adr/0053-tcp-and-udp-for-programs.md)).
   **TCP and UDP to others work**: the shell command `fetch` shows a page over HTTP or HTTPS ([ADR-0059](adr/0059-tls-for-programs.md)), and `udp`
   sends one datagram and shows the answers. An app gets the internet with the grant
   `network`. A Linux program can listen (TCP). Left: names in `CONNECT` itself, broadcast,
   a UDP port of one's own choice, listening for apps, and the question for the home network for Toren's own apps.
4. The VM's network card plugs in here ([DRIVER_VM.md](DRIVER_VM.md) step 5).

The VM steps do not wait for these.

## Sources (read 2026-12-22)

* USB Ethernet: RTL8156 configurations
  <https://lore.kernel.org/netdev/20230106160739.100708-2-bjorn@mork.no/t/>; RTL8153 ECM
  <https://lore.kernel.org/all/dc7fd1d4d1c544e8898224c7d9b54bda@realtek.com/T/>; AX88179A
  <https://asix.com.tw/en/product/USBEthernet/Super-Speed_USB_Ethernet/AX88179A>.
* Phones: <https://nothing.community/d/57757>, <https://zenn.dev/cyberrex/articles/55cd91137c3a5f>,
  <https://wiki.gentoo.org/wiki/Android_USB_Tethering> (user reports, not vendor statements); RNDIS
  <https://phoronix.com/news/rndis-disable-linux-2026-patch>; iPhone
  <https://synacktiv.com/en/publications/ios-a-journey-in-the-usb-networking-stack>,
  <https://wiki.gentoo.org/wiki/Iphone_USB_tethering>.
* Wired: <https://man.openbsd.org/re>, <https://man.openbsd.org/man4/rge.4>, <https://man.openbsd.org/em>,
  <https://man.openbsd.org/igc>, <https://cgit.freebsd.org/src/plain/sys/dev/rl/if_rlreg.h>,
  <https://cgit.freebsd.org/src/plain/sys/dev/e1000/e1000_hw.h>,
  <https://cgit.freebsd.org/src/plain/sys/dev/igc/igc_hw.h>,
  <https://lists.freebsd.org/archives/dev-commits-src-all/2025-December/065246.html>.
