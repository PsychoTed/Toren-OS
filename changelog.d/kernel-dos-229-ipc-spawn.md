### Kernel: checked arithmetic in messages, program start and the ELF loader (DOS-229)

- `ipc.rs`, `spawn.rs` and `elf.rs` now deny arithmetic that could overflow, as the other modules do where a program's values arrive. A review of them found nothing that a program could use: every value was checked before.
