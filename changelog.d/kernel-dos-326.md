### Kernel: waits end on time (DOS-326)

- A program that waits a short time no longer sleeps until the next tick, up to 10 ms later. Each core's timer is set to the
  next tick or to the end of a wait, whichever comes first (ADR-0018 RT4). A guest's own timer is as exact.
  In QEMU a Linux program that sleeps 160 µs gets 0.3 ms instead of 20 ms (median of 41, busy host).
- A graphics driver waits for the card 160 µs at a time, so this was most likely what limited Direct3D programs to about 250
  pictures a second on an RTX 2060.
- A core has at most one such interrupt each 50 µs, however short and many the waits that programs ask for.
- `linux linux-speed` also shows how long a sleep of 160 µs takes.

### Linux programs: a helper that has ended no longer counts (DOS-328)

- A program that changed its folder right after its helper ended could be refused. And the first program of an app now sees
  that it shares its folder with a helper.
