### Network

- `net-service` hands out network capabilities with fewer rights (`LIMIT`, ADR-0053): the internet, the home network, listening and ping each on their own. It is what Linux programs and apps will get. `fetch` and `udp` already use one.
- One program can no longer take all eight waiting requests of `net-service`: it gets four. Programs with such a capability are not told the network card's hardware address.
- For Linux programs: a socket tells its addresses (`ADDRESS`), can show data without taking it (`PEEK`), and counts its changes in `STATE`.
