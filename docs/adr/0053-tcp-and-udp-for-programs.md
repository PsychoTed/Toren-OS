# ADR-0053: TCP and UDP for programs

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one). Decided earlier: who gets which right (points 2 and 3) was decided by John on 2026-12-23
- **Implementation:** Partly built (2026-12-29): connections, datagrams, names, the grant `network` in app manifests, and the question about the home network (`local`) for installed Linux and Windows programs. **Not built:** that question for Toren's own apps, broadcast and multicast, and `listen` for apps.
- **Type:** Architecture
- **Supplements:** [ADR-0027](0027-app-sandboxing-policy.md) (network is a capability), [ADR-0032](0032-network-stack-and-browser-track.md) (all network code in user mode), [ADR-0036](0036-app-manifests-and-the-apps-menu.md) (manifests), [ADR-0037](0037-powerbox-file-open-and-save.md) (badges)
- **Date:** 2026-12-23

## Context

`net-service` gets an address and answers `ping`, but no program can open a connection. Apps, Linux programs and a browser all need it, and all should go through the same rules. Steps 1 to 3 and 5 are built, and step 4 but for the question.

## Decision

1. **A program without the capability `net` has no network.** What its owner may do is in the badge that the launcher gives the capability, so a program cannot change it, and `net-service` checks it at every call. A program started by another one gets at most the rights of its parent.

   | Right | Allows |
   |---|---|
   | `connect` | Connections and datagrams to the internet, and looking up names |
   | `local` | The same to the home network: private and link-local addresses, broadcast, multicast (the last two are not built yet). Printers, routers and other people's machines are there |
   | `listen` | Waiting for others to connect |
   | `ping` | Ping. The shell has it today |

2. **Apps.** `connect` is given when the app's manifest asks for it, and is shown before the app is installed. `local` and `listen` are asked for the first time that the app uses them.
3. **Linux programs.** `linux <program>` gives `connect`, because the user started it by hand. `local` and `listen` need a flag to the command: `linux --home <program>` adds `local`. `linux --listen <program>` adds `listen`. Programs that it starts get the same capability.
4. **A name is judged by the address it leads to.** Otherwise `connect` and a name that points to `192.168.0.1` would reach the router. The machine's own addresses count as `local`.
5. **`127.0.0.1` never leaves a program and those it started.** Two apps that may not know of each other could otherwise talk there. `net-service` connects them, for TCP: each badge has loopback addresses of its own, and what goes over them never reaches the network code. It needs no right, and works while the machine is offline.
   *Changed 2026-12-30:* before, this said that the service of a Linux command (ADR-0051) would do it, as for sockets with file names. But a new socket belongs to nobody yet: one program can make it and pass it on (Wine does so for every socket), and only then does it get an address, 127.0.0.1 or one in the internet. So one service has to know both kinds. What an app can reach is the same.
6. **A socket is a capability.** It can be passed on, and `net-service` closes the socket when the last holder is gone, also after a crash.

   | Call | Does |
   |---|---|
   | `OPEN` | A new socket, TCP or UDP. A local port of one's own choice comes with `listen` |
   | `WATCH` | Registers a notification and the bits to raise. Each holder has its own, so two processes that share a socket after `fork` are both woken. One notification can serve many sockets |
   | `CONNECT` | An address or a name, and a port. Does not wait: `STATE` tells how it went. For UDP it only notes the other side, for `ADDRESS`: another process with the socket can ask. Every datagram has its address all the same |
   | `BIND` | An address in 127.0.0.0/8 and a port, for TCP. `LISTEN` lets in only the program itself then, and needs no right |
   | `LISTEN`, `ACCEPT` | Needs `listen`. Only TCP. `ACCEPT` answers with a new socket, which counts for the limits since somebody connected |
   | `SEND`, `RECEIVE` | Never wait. UDP: one datagram a call, with its address. |
   | `PEEK` | `RECEIVE` without taking |
   | `STATE` | What can be done now (read, write, accept), how many bytes wait, and why it ended: refused, unreachable, reset and timed out are different answers. With it come two counts of what changed, one for each direction, so that a program sees if something happened since it last asked |
   | `LEND_STATE` | A page of memory to read, where the service keeps the answer to `STATE`, so that a program that looks at its sockets all the time does not have to ask. The page is written before the call that changed something is answered, and before the bits of `WATCH` are raised. It has only this socket, and its holder cannot write there. Added 2026-12-31, measured with Firefox |
   | `SHARE` | Another capability for the same socket, for another process. The socket ends with the last one, and what one of them registered with `WATCH` goes when it ends |
   | `ADDRESS` | The socket's own address and port, and the other side's |
   | `SHUTDOWN`, `OPTIONS` | Ends one direction; no delay (keep alive is not built) |
   | `LIMIT` | Answers with a new network capability that has only the rights asked for, and its badge. Only for the system, which has all rights |
   | `CHANGE` | From now on the capability with this badge has these rights. What it may no longer do ends at once: connections, sockets that listen, waiting questions about names. Only for the system |

   A change after the last `STATE`, `SEND` or `RECEIVE` raises the bits again, so a program that asks and then sleeps misses nothing. Addresses have 16 bytes from the start, so IPv6 needs no new protocol.
7. **`net-service` looks up the names,** also for Linux programs: their resolver asks `127.0.0.1`, as it does without a `/etc/resolv.conf`. `net-service` takes a datagram to port 53 of this machine as a question for the network's name servers, checks it, and gives the answer to the same socket. That makes a later rule such as "only example.com" (ADR-0027) possible.
8. **Data goes in messages.** One holds about 4 KB and a round trip took about 20 µs on a machine with an i5-7200U, which bounds it at roughly 200 MB/s, more than Wi-Fi or a gigabit cable. Shared memory would be faster, and is more code that reads what an untrusted program writes. It comes only if a measurement asks for it.
9. **Limits:** 256 sockets on the network in all and 192 for each program (64 and 32 before DOS-345: Firefox holds about 30 for one page with many pictures). A new TCP socket, and each end of a connection at 127.0.0.1, counts elsewhere: 256 in all and 128 for each program, with 32 KiB each once it is connected. All of them together have at most 576 holders, 384 for a program, and 384 notifications. On the network TCP gets 128 KiB for what comes in and 32 KiB for what goes out, at most 43 MiB, taken when a socket is opened. `net-service` keeps the most that it has needed. What fits in the first bounds a download to that much for each round trip: 32 KiB would be 13 Mbit/s at 20 ms, 128 KiB are 50. What a program does not read fills only its own socket.
   The first connections that a program opens get 512 KiB for what comes in, four of one program and eight in all (DOS-384), so that a
   single download from far away is not bounded: smoltcp cannot give a connection more room later. One that somebody else opens never gets it.
   A UDP socket keeps up to 64 KiB of datagrams that wait for the program, and loses the ones after that.
   Eight sockets in all, and four of one program, get room for 512 KiB when 64 was not enough (DOS-364): a film over HTTP/3
   comes through one socket.
10. **No firewall is needed for what comes in:** nothing listens unless a program has `listen`, and everything else is dropped. A UDP socket hears only the machines and ports that it has sent to, the latest 16.
    Who listens is reached by everybody who reaches the machine: on a home network usually only the others there, on a public address everybody. At most 16 connections wait to be accepted, those included that have not answered yet, for all programs together. So a stranger who begins many connections can keep others from connecting to Toren for as long as that goes on, but takes at most 16 of the 256 sockets from Toren's own programs. An unanswered one goes after ten seconds.
11. **TLS is a library in the program,** never in `net-service` or the kernel (ADR-0032).

## To solve before the first socket

- **Predictable numbers.** Local ports and TCP's first sequence numbers protect a connection from somebody who cannot see it. smoltcp 0.14 takes the sequence numbers from a small generator (PCG, 64 bits of state) that is seeded once and is not made for secrets: a server that sees a few of them can work out the following ones, for connections to others too. They must come from the kernel's generator (`random_fill`). smoltcp takes them, and the number and port of a question about a name, from the interface that it is given for the call. So every connection and every question gets an interface of its own for that moment, with a seed that nobody has seen, and smoltcp stays unchanged. We choose the local ports ourselves. A connection that somebody else opens would get its number from the real interface. So `net-service` picks out the first packet of each, before smoltcp sees it, and gives it to an interface of its own too, together with a new socket. Nothing is kept for one that nobody listens for or that is damaged.
- **One silent machine must not hold up the others.** smoltcp asks for one hardware address a second for all sockets together. `net-service` asks for them itself instead, once a second for each machine that something waits for.

## Steps, one small pull request each

1. The two points above.
2. `connect` for TCP, with a shell command that fetches a page over HTTP. In the test a server in QEMU's own network answers.
3. UDP, and the questions of a program's own resolver.
4. The rights in the app manifest, the question for `local`, then `listen`. **Built:** the grant `network` in a manifest, which gives `connect`. Apps come with Toren today, so there is no installation yet to show it at. `LISTEN` and `ACCEPT` for TCP, which Linux programs use. For installed Linux and Windows programs the user is asked about the home network when the program first tries to reach it, and has a switch for the internet and one for the home network
   ([ADR-0065](0065-an-app-library-with-flathub.md#what-an-app-may-do)). Left: the question to the user, `listen` for apps, a UDP port of one's own choice.
5. The Linux library. **Built:** connections, datagrams and names. A process that `fork` makes gets its sockets as capabilities when it starts, one `SHARE` for each.
6. IPv6.

## Consequences

- An app with `connect` can send what it knows to anybody on the internet. The right says so before it is installed; rules for single destinations come later.
- A program that brings its own encrypted name lookup (DNS over HTTPS) gets past rules by name, but not past `local`, which is judged by the address.
- Data is copied more often than in a kernel with its own network stack. That is the price for keeping it out of the kernel, and point 8 says when to look at it again.
