### Kernel hardening
- Pin x86 CR0.WP, EFER.NXE and supported SMEP, SMAP and UMIP bits on each CPU.
- Reject protected register writes centrally and verify the rejection on all online CPUs in the self-test kernel.
- Restore missing bits and halt if a post-write check fails (DOS-050).
- Derive the pin policy from immutable CPU capabilities and kernel constants (DOS-051).
- Verify host protection bits on VMX and SVM exit before dispatching it (DOS-052).
