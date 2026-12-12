### Kernel hardening
- Pin x86 CR0.WP, EFER.NXE and supported SMEP, SMAP and UMIP bits on each CPU.
- Reject protected register writes centrally and verify the rejection on all online CPUs in the self-test kernel.
