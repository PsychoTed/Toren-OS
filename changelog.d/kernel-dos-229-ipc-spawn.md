### Kernel: checked arithmetic in messages, processes, capabilities and the ELF loader (DOS-229)

- `ipc.rs`, `spawn.rs`, `elf.rs`, `process.rs` and `cap.rs` now deny arithmetic that could overflow, as the other modules do where a program's values arrive. A review of them and of `mm/addrspace.rs` found nothing that a program could use: every value was checked before.
