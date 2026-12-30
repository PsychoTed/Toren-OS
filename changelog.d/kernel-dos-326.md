### Kernel: waits end on time (DOS-326)

- A program that waits a short time no longer sleeps until the next tick, up to 10 ms later. Each core's timer is set to the
  next tick or to the end of a wait, whichever comes first (ADR-0018 RT4). A guest's own timer is as exact.
- A graphics driver waits for the card 160 µs at a time, so this was most likely what limited Direct3D programs to about 250
  pictures a second on an RTX 2060.
- A core has at most one such interrupt each 50 µs, however short and many the waits that programs ask for.
- `linux linux-speed` also shows how long a sleep of 160 µs takes.
