### x86 platform initialization diagnostics

- Trace interrupt-controller and legacy input setup after timer calibration.
- Bound i8042 initialization, detect an absent controller and continue boot.
- Provide a PS/2 bypass in the diagnostic boot menu.
