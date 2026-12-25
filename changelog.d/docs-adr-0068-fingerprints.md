### Docs: making every Toren machine leave the same browser fingerprint (ADR-0068)

- Design for protection against browser fingerprints: the library gives Linux programs one common profile of
  processors, memory, CPU, fonts, screen and time zone, the same on every Toren machine, so a web page cannot
  tell one Toren user from another. Toren still uses the real hardware itself. Nothing is built yet.
- Baseline, read from the library: `/proc/cpuinfo` reports the real host CPU, the real core count and the real
  memory today, so those three leak; `uname`, the user-agent and the software renderer are already uniform.
