### The protection between programs can be changed without a restart

- The new system call `protection_set` changes how the two threads of a processor core share it, and the barrier between programs (IBPB), at once and while programs run. Only the settings service may use it, and it is what the Security page in Settings needs. ([ADR-0075](docs/adr/0075-the-threads-of-a-core.md))
