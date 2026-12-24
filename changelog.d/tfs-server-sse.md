### Encrypted disks are read and written faster

- `tfs-server` uses the processor's instructions for AES and SSE (ADR-0060, DOS-269). On one core of a test machine an encrypted read went from 110 to 834 MB/s and a write from 108 to 1,004 MB/s; without encryption about twice as fast as before. Not measured on Toren on real hardware yet.
- `make` needs the Rust target `x86_64-unknown-linux-musl`, which `rustup` fetches by itself. Nothing of Linux is in the program.
