# ADR-0056: The network sets the clock, through one capability that only the network service has

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Kernel interface, privacy
- **Supplements:** [ADR-0032](0032-network-stack-and-browser-track.md)
- **Date:** 2026-12-23

## Context

A Raspberry Pi 5 has no battery for its clock, so it starts without knowing the date: files get no time, and later no certificate can be checked. A PC has a clock (the RTC), but it drifts, and Windows keeps local time in it while Toren reads it as UTC.

`net-service` parses what comes from the network, so it is the program most likely to be taken over. It should be able to do as little as possible with a clock.

## Decision

1. **Who.** A capability `clock` (kind 17) with `SEND` allows `wall_clock_set` (ABI 0.63). The kernel gives it to `net-service` and to nobody else, and no call makes one. No program of the user can set the clock.
2. **What the kernel takes.** Only a time between a date just before this version of Toren (`EARLIEST_NS`) and 2100. Replayed old answers cannot bring back certificates that ended long ago. A step of a second or more is a line in the system log, with its size.
3. **The RTC is not written.** Another system on the machine may count on what it shows. The kernel compares: if the RTC is a whole number of hours (or a zone in between) from the network's time, it is in local time, and the clock on the desktop goes on showing local time. Without an RTC it shows UTC, until Toren has time zones.
4. **How.** Simple NTP, one question at a time (`user/net-service/src/ntp.rs`). Every question goes from a new random port with 64 random bits, and only an answer with the same bits from the server that was asked counts. A server that has no good time itself, or that asks to be left alone, is not used.
5. **When.** Once when the machine comes online, then every four to six hours. If nobody answers: after 16 seconds, then twice as long each time, up to an hour. The log says why, once for each new reason. All waits have a random part.
6. **A large change needs two answers.** Once the clock is set, a change of more than ten seconds is made only when a second question gives the same time.
7. **Whom to ask.** The time servers that the network names (DHCP option 42) first. If there are none, or none answers, `time.cloudflare.com`. It is open to everyone, anycast and one operator. The NTP pool's rules forbid an operating system to use the ordinary pool names; it has to apply for a zone of its own.
8. **It can be turned off.** `time=off` on the boot line, or `time = "off"` in `toren/boot.conf`. The service then does not get the capability, and without it asks no server at all.

## What this does not protect against

- **NTP is not signed.** Whoever controls the network that the machine is on (its router, a Wi-Fi operator) can give it a wrong time within the limits above. NTS (RFC 8915) signs the answers, but needs TLS, which Toren does not have yet. Until then nothing may trust the clock for more than the user would trust the network.
- The time server sees the machine's public IP address and when it asks. Nothing else is in the question.

## Consequences

- One system call and one kind of capability. `wall_clock_get` works without an RTC once the network has set the clock.
- The time can go backwards within a boot, by any amount the first time and by a confirmed one later. File times are only stamps, and nothing in TFS relies on their order. Intervals and deadlines use `clock_get`, which nothing can set.
- Time zones are the next step for a clock that is right on a machine without an RTC.
