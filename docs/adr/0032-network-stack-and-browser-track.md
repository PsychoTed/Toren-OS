# ADR-0032: Network stack in user mode and the browser track

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Implementation:** Partly built (2026-12-29): `net-service`, and TLS in the program ([ADR-0059](0059-tls-for-programs.md)). **Not built:** `virtio-net`, IPv6, content blocking, and all of the browser track: Toren has no browser of its own.
- **Type:** Architecture
- **Supplements:** [ADR-0017](0017-personalities-and-abi-preparations.md), [ADR-0022](0022-driver-strategy.md), [ADR-0026](0026-user-space-driver-abi.md), [ADR-0027](0027-app-sandboxing-policy.md), [ADR-0029](0029-app-facing-rust-api.md)
- **Date:** 2026-12-18 (amended 2026-12-21: section 5; 2026-12-22: section 6)

## Context

A web browser is the program most people open first, and it is the program that handles the most
hostile input. Toren OS has no network at all yet: the roadmap only says "basic networking" in 0.9.
This ADR records where networking and a browser fit, so later work builds toward one target instead
of being decided piece by piece.

Facts checked on 2026-12-18:

* Servo is an embeddable web engine written mostly in Rust, published on crates.io since
  [0.1.0 (April 2026)](https://servo.org/blog/2026/04/13/servo-0.1.0-release/). It is **MPL-2.0**.
  Its JavaScript engine is **SpiderMonkey (C++)**, so Servo is not pure Rust and needs a C++
  toolchain and a C library.
* [smoltcp](https://github.com/smoltcp-rs/smoltcp) (TCP/IP, `no_std`) is 0BSD. rustls is
  Apache-2.0/MIT/ISC. Brave's [adblock-rust](https://github.com/brave/adblock-rust) is **MPL-2.0**.
* The license policy ([ADR-0008](0008-license.md)) allows BSD/MIT/Apache code in the codebase.
  Amended 2026-12-18 with this ADR: MPL-2.0 is allowed as unmodified dependencies of separate programs
  and user-mode services, never copied into our own files.
* [Blitz](https://github.com/DioxusLabs/blitz) (DioxusLabs) is an HTML/CSS engine in Rust, MIT/Apache-2.0,
  **beta** (0.3.0-beta.8 on 2026-12-18). It renders many no-JS sites (Wikipedia, old Reddit) and has
  **no JavaScript engine**. It uses Stylo (Servo's CSS engine, **MPL-2.0**), Taffy (layout) and Parley
  (text), and needs `std`.
* [Boa](https://github.com/boa-dev/boa) is a JavaScript engine in Rust (0.22, Unlicense/MIT): a bytecode
  **interpreter without JIT**, more than 90 % of current ECMAScript per its own Test262 results. It
  needs `std`. Much slower than SpiderMonkey or V8.
* `vello_cpu` (Linebender, Apache-2.0/MIT) is a CPU-only 2D renderer. It builds without `std` (with
  `libm`); multithreading needs `std`. Plain `vello` needs a GPU.
* Running an unmodified Linux build of Chromium or Firefox needs most of the Linux ABI plus a GPU
  path. That is the same level as Proton (1.x), not an early shortcut.

## Decision

### 1. The whole network stack runs in user mode

No packet parsing in ring 0. The kernel only provides what [ADR-0026](0026-user-space-driver-abi.md)
already gives drivers (PCI, MMIO, DMA, MSI capabilities).

| Process | Contents | Holds |
|---|---|---|
| NIC driver | one per device: `virtio-net` first (QEMU), then a wired NIC or a USB Ethernet adapter (CDC-ECM/NCM over the existing xHCI driver; the Surface Pro 2 has no Ethernet port) | device caps, a frame ring to the network service |
| `net-service` | smoltcp (IPv4/IPv6, TCP, UDP, DHCP), DNS resolver, socket API over IPC, per-program network policy | frame rings from drivers, one endpoint per client |
| Wi-Fi | through the Linux driver VM ([ADR-0022](0022-driver-strategy.md)), never an own driver | as ADR-0022 |

* **Network is a capability** ([ADR-0027](0027-app-sandboxing-policy.md) item 4). `net-service`
  is where per-destination grants are enforced. A program without the capability has no socket API.
* **TLS stays in the program**, not in `net-service`, so the service never sees plaintext and never
  holds session keys. The default is rustls with hybrid key exchange (X25519MLKEM768 as floor, per
  [CRYPTO.md](../CRYPTO.md)). Which rustls crypto provider is used is decided with the std port,
  because the common providers contain C or assembly.
* Apps reach sockets through `toren-net` (L3 in [ADR-0029](0029-app-facing-rust-api.md)) and later
  through `std::net` in the std port.

### 2. Content blocking: two layers, honest about what each sees

* `net-service` can block by **host name** (DNS and the TLS SNI/destination). It cannot see URLs or
  page content inside TLS, so a claim that it drops ads "before a byte reaches the tab" only holds at
  host level.
* URL- and element-level blocking (EasyList-style rules, cosmetic filters) belongs in the browser's
  fetch layer, where the URL is known.
* adblock-rust is MPL-2.0. Under the amended [ADR-0008](0008-license.md) it may be used unmodified
  both in the browser and in `net-service` (a user-mode service).

### 3. The browser track

The track has two stages. Both share networking, the process model and the fetch broker below,
so the first stage is not thrown away.

**Stage 1, pure Rust (before 1.0):** Blitz for HTML/CSS/layout, rendered with `vello_cpu` into a
shared-memory surface, Boa for JavaScript. Needs only Cargo and the `std` target, no C++ toolchain.
Honest limits:

* Blitz has no JavaScript and no DOM bindings for a JS engine. Connecting Boa to Blitz's DOM (DOM
  API, events, `fetch`, timers) is **our work** and the largest part of stage 1. Until it exists,
  stage 1 is a no-JS browser (documentation, Wikipedia, news, forums), which is still useful.
* Boa is an interpreter, so heavy web apps will be slow. In exchange the content process needs **no
  JIT capability** at all: no writable-then-executable pages (ADR-0015), a smaller attack surface
  than any JIT engine.
* Stylo is MPL-2.0; like Servo, Blitz stays a separate program (see licensing below).

**Stage 2, Servo:** when mlibc and a C++ toolchain exist, the browser moves to Servo with
SpiderMonkey for full web compatibility. Stage 1 can remain as a low-attack-surface mode (no JIT,
pure Rust) for untrusted sites.

**Target:** a native Toren browser that embeds Servo, with process isolation built on capabilities.
Not a Chromium port.

Prerequisites for stage 2, in order (stage 1 needs only 1, 2 and 4):

1. Networking (section 1) and `toren-net`.
2. The Rust `std` target ([ADR-0029](0029-app-facing-rust-api.md)): threads, `Instant`, `std::net`,
   `std::sync`.
3. mlibc and a C++ toolchain for SpiderMonkey (ADR-0017 already plans mlibc).
4. A CPU rendering path into a shared-memory surface (the compositor is CPU-rendered today). Which
   software renderer Servo supports at that time is checked when the work starts, not assumed now.

**Process model.** The browser UI (address bar, permission prompts) is one process. Web content runs
in content processes, one per site (not per tab, so two tabs of the same site share one, and one tab
with frames from several sites can be split). A content process holds only:

* an endpoint to the browser's fetch broker (which holds the network capability and applies blocking
  and per-site rules),
* a shared-memory surface for its pixels ([ADR-0020](0020-surface-contract-lifecycle-and-recovery.md)),
* nothing else: no files, no devices, no direct sockets. Downloads and uploads go through the powerbox
  ([ADR-0027](0027-app-sandboxing-policy.md) item 2).

A full remote code execution in the JavaScript engine then reaches only what the broker lets that site
fetch. That is the property Linux browsers build with seccomp and namespaces after the fact; on Toren
it is the default. How far Servo's own multi-process mode supports this split is checked when the work
starts; if it is not ready, the first version runs Servo in one sandboxed process with the same
capability limits and splits later.

**Interim:** before Servo runs, a minimal text/HTML viewer on the same stack is allowed as a test
client for `net-service` and TLS. It is not a product.

### 4. Linux programs get the compat sandbox by default

Restating [ADR-0027](0027-app-sandboxing-policy.md) item 8 for networking: a Linux-personality
program gets no network capability unless its box grants one, and its sockets go through the same
`net-service` policy as native programs. A Linux browser run later through the personality gets the
same per-site limits only if it is run under the broker; otherwise it is one box with the box's grants.

### 5. No network or TLS code in the kernel, ever

This is a standing rule, not a performance trade-off waiting for measurements:

* The kernel never parses packets and never runs TCP/IP, DNS or TLS, including TLS record processing
  offloaded from user mode (Linux kTLS style) or any similar in-kernel network or crypto offload, even
  where it would be faster. ADR-0017 requirement 9 (measure before moving into the kernel) does not
  open this path.
* A faster path, if one is ever needed, is found in user mode: shared frame rings, batching, or NIC
  checksum or segmentation offload driven by the user-mode driver through its ADR-0026 capabilities.
* NIC drivers stay user-mode drivers under [ADR-0026](0026-user-space-driver-abi.md). A compromised
  NIC driver, `net-service` or program holds only the capabilities it was given; it does not gain
  kernel privileges or other programs' capabilities. This limits what a bug can reach; it does not
  make the stack bug-free.

Reason: [CVE-2026-145930 "Dirty Wrap"](https://openwall.com/lists/oss-security/2026/12/16/3)
(December 2026), a flaw in the Linux kernel's kTLS code that lets an unprivileged local user become
root. Network and TLS parsing is hostile-input code; in ring 0 one bug in it is a whole-system bug.

### 6. Online from the ISO

* **Nobody has to fetch a network driver or buy an adapter.** The drivers are on every ISO and installed disk.
* **The main route is the Linux driver VM** ([ADR-0022](0022-driver-strategy.md)) with its drivers and firmware on
  the ISO. A USB network device is handed over by forwarding its USB transfers, which needs no IOMMU; a PCIe
  card needs one. Plan: [DRIVER_VM.md](../DRIVER_VM.md).
* **The fallback is a phone or adapter by USB cable**, through one CDC-ECM/NCM class driver in `xhci-driver`.
  RNDIS and Apple's tethering protocol are left out.
* **`net-service` has one neutral link interface** for drivers and the VM alike.
* **The driver that holds DMA does not parse network data:** it moves frames or whole USB transfers;
  `net-service` unpacks them.
* **One or two wired card families get native drivers**, after the driver VM, for the machines that it leaves
  out (no IOMMU, or no virtualization). [NETWORK.md](../NETWORK.md) has the candidates.

## Not chosen

* **Porting Chromium:** GN/Ninja, a large C++ codebase and hundreds of Linux interfaces; the work is
  out of proportion for a small team and gives a browser that does not use the capability model.
* **TCP/IP, DNS or TLS in the kernel (including kTLS-style offload):** more attack surface in ring 0;
  ruled out permanently by section 5.
* **TLS termination in `net-service`:** the service would see every user's plaintext.

## Consequences

* The roadmap gets a browser row after networking and the std port, and 0.9 names `net-service`.
* `net-service` becomes part of the trusted computing base for network policy, not for data
  confidentiality (TLS is end to end in the program).
* Servo, Stylo and adblock-rust are MPL-2.0: used as unmodified dependencies per the amended
  [ADR-0008](0008-license.md), never copied into our files, the kernel or `libtoren`. `vello_cpu` and Boa are
  permissive and could also be used by the toolkit.

## Open questions

* Which one or two wired card families get the native drivers ([NETWORK.md](../NETWORK.md))? `hwinfo` in the hardware test logs lists each machine's cards.
* rustls crypto provider: [ADR-0059](0059-tls-for-programs.md) proposes one without C or assembly.
* Stage 1 scope: is a no-JS browser worth shipping before the Boa-to-DOM bindings exist?
* DNS privacy default (DNS over HTTPS or TLS) and who chooses the resolver.
