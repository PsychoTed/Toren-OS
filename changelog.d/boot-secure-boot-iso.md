### An ISO for Secure Boot, with your own key (#324)

- `make iso SECURE_BOOT_KEY=... SECURE_BOOT_CERT=...` makes an ISO that starts with Secure Boot on, on a computer that trusts
  that certificate. The signature covers Limine, its menu, the kernel and every program: one changed byte stops the start. An ISO made without
  a key is as before.
- `make test-secure-boot` tests it in QEMU with keys made for the run, also in CI.
- Not yet: an installed disk still needs Secure Boot off ([docs/BOOT.md](../docs/BOOT.md)). Not tried on a real computer.
