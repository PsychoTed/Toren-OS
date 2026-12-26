### Linux: programs can ask for the network interfaces

- `AF_NETLINK` sockets answer which interfaces and addresses there are, so that `getifaddrs` works, and so do the `SIOCGIF…` requests of `ioctl`. Programs see the loopback and one card, without its hardware address. Wine's `ipconfig` waited forever without this.
- `socket` makes `AF_UNIX` datagram sockets, which programs use for such an `ioctl`. Connecting them to a name is still not supported.
