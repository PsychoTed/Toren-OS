### Added
- **The page Security lists every protection against flaws of the processor,** and says of each whether this processor needs it and whether it is on: two threads in one core,
  the barrier between programs, Spectre v2 against the kernel, Meltdown, and traces in the processor's buffers.
- **From whom the kernel is protected against Spectre v2 is a choice there** (`security.branches`), on a processor where that costs speed: all programs, Linux and Windows programs, or nobody. It
  applies at once, belongs to the three levels, and less of it needs the password (ADR-0076).
