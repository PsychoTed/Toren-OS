### Docs: making every Toren machine leave the same browser fingerprint (ADR-0068)

- Design for protection against browser fingerprints: the library gives Linux programs one common profile of
  processors, memory, CPU, fonts, screen and time zone, the same on every Toren machine, so a web page cannot
  tell one Toren user from another. Toren still uses the real hardware itself. Nothing is built yet.
- Baseline, measured in QEMU with Chromium 159 and read from the library: two Toren machines with different CPU,
  cores and memory already look identical to a web page, but `/proc/cpuinfo` leaks the real host CPU model and
  `/proc/meminfo` the real memory to a program; the core count is fixed at one. The canvas, audio and font set
  differ from ordinary Linux, so a Toren machine stands out from a non-Toren one.
