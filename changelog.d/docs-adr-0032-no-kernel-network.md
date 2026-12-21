### Docs: ADR-0032 rules out network and TLS code in the kernel

- ADR-0032 (proposal) section 5: no TCP/IP, DNS or TLS in the kernel ever, including kTLS-style
  in-kernel offload, even for speed; NIC drivers stay ADR-0026 user-mode drivers and a compromised
  driver, `net-service` or program keeps only its own capabilities. Motivated by Linux
  CVE-2026-145930 "Dirty Wrap" (kTLS local root).
