# ADR-0032: Network stack in user mode and the browser track

- **Status:** Proposal
- **Type:** Architecture
- **Supplements:** [ADR-0017](0017-personalities-and-abi-preparations.md), [ADR-0022](0022-driver-strategy.md), [ADR-0026](0026-user-space-driver-abi.md), [ADR-0027](0027-app-sandboxing-policy.md), [ADR-0029](0029-app-facing-rust-api.md)
- **Date:** 2026-12-18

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
* The license policy ([ADR-0008](0008-license.md), project rule) allows BSD/MIT/Apache code in the
  codebase; MPL is inspiration only; separate programs under any license may run on Toren.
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
* adblock-rust is MPL-2.0. Using it as an unmodified dependency of the browser (a separate program)
  fits the policy. Linking it into `net-service` (a system component) needs either John's explicit
  exception for MPL or an own host-list engine. **Open question.**

### 3. The browser track

**Target:** a native Toren browser that embeds Servo, with process isolation built on capabilities.
Not a Chromium port.

Prerequisites, in order:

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

## Not chosen

* **Porting Chromium:** GN/Ninja, a large C++ codebase and hundreds of Linux interfaces; the work is
  out of proportion for a small team and gives a browser that does not use the capability model.
* **TCP/IP in the kernel:** more attack surface in ring 0 for no proven gain. Moving hot paths into the
  kernel needs measurements first (ADR-0017 requirement 9).
* **TLS termination in `net-service`:** the service would see every user's plaintext.

## Consequences

* The roadmap gets a browser row after networking and the std port, and 0.9 names `net-service`.
* `net-service` becomes part of the trusted computing base for network policy, not for data
  confidentiality (TLS is end to end in the program).
* Servo is MPL-2.0 and stays a separate program; its source is not copied into system components.

## Open questions

* MPL exception for adblock-rust in `net-service`, or an own host-list engine?
* Which NIC on each test machine comes first after virtio-net (`hwinfo` reports in
  [HARDWARE.md](../HARDWARE.md))?
* rustls crypto provider and whether its C/assembly parts are acceptable under the dependency policy.
* DNS privacy default (DNS over HTTPS or TLS) and who chooses the resolver.
