### Docs: documentation matches main

- README, SECURITY and CONTRIBUTING describe the state on `main` (user-mode drivers, TFS on disk,
  installer mode A, desktop, power off and restart, `hwinfo`), the current shell commands and
  limitations, and private vulnerability reporting.
- ROADMAP: the 0.5 checklist lists what has landed and the known open items; kernel size 540 KiB
  against the 512/640 KiB budget.
- Status lines in ARCHITECTURE, SECURITY_MODEL, CAPABILITIES, MEMORY, HARDWARE_PORTABILITY,
  THREAT_MODEL, CRYPTO, BOOT, TFS, TESTING, BARE_METAL and GUI no longer describe 0.2-0.4.
- Fix the broken ADR-0010 link in the ADR index.
