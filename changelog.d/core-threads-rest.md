### One thread per core on processors that leak between them (DOS-267)

- On processors that leak data between the two threads of a core (L1TF, MDS, TAA, MMIO Stale Data) one thread of each works, and the others rest from the start. That takes some speed, more the more CPUs a program uses.
- `threads = "one"` or `"shared"` in `toren/boot.conf`, or `threads=` on the boot line, chooses for any processor: `shared` lets both work on anything. `security` shows what is used.
- Not covered yet: programs beside each other on other processors ([ADR-0075](docs/adr/0075-the-threads-of-a-core.md)).
