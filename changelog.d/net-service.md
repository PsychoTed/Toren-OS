### `net-service`: DHCP, DNS and ping in user mode (not started yet)

- New `user/net-service` (ADR-0032, [docs/NETWORK.md](../docs/NETWORK.md)): gets an address by DHCP, looks up names and
  sends pings, with smoltcp 0.14 (0BSD). It has no device, no files and no display.
- New link protocol (`user/net-link.rs`) for anything with a network card, a driver or the Linux driver
  VM: one call, then frames through shared memory. Neither side can crash the other.
- New protocol for programs (`user/net-protocol.rs`): status, name lookup, ping.
- Host tests against a small network of their own, with damaged frames and a hostile driver. The kernel
  does not start the service yet, and no driver offers a link.
