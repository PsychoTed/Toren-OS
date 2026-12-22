# Hypervisor prototype validation

John ran the three hypervisor tests on December 11, 2026 on commit
`5e66cd57821d40af69cf51b3c110730d718d28a7`. The test runner booted Toren
in QEMU with KVM and one virtual CPU. Toren then ran its own nested test guest.

| Linux Mint host | Toren paging mode | Basic | Extended | Restrictions |
| --- | --- | --- | --- | --- |
| AMD E2-9000e Radeon R2 | SVM / NPT | Pass | Pass | Pass |
| Intel Core i5-3230M | VMX / EPT | Pass | Pass | Pass |

- `make test-virtual-guest` completed all four guest runs and passed the physical
  frame accounting and host timer checks on both systems.
- `make test-virtual-guest-extended` completed the warm-up and all four measured
  runs. The logs show `timer_during_guest pass; worker pass; x87 pass`.
  The test also checks frame usage, heap bytes outside slab pages and live slab
  allocations after each measured run.
- `make test-virtual-guest-restrictions` passed the CPUID, CR4.OSXSAVE, XSETBV
  and AVX probes. Both logs include `guest_xsetbv_exit pass`, which exercises
  the intercepted XSETBV path and checks that XCR0 is unchanged.

This result covers the single-vCPU test guest with nested KVM. Bare-metal Toren,
a Linux guest, device passthrough with IOMMU, and ARM virtualization were outside
this run. The next design milestone is a VMM in userspace once capabilities
and IPC are available.

## December 22, 2026: with SSE for user programs

John ran the extended and restrictions tests again after user programs got x87 and SSE
(PR #685), which makes the kernel save and load those registers at every thread switch.

| Linux Mint host | Toren version | Extended | Restrictions |
| --- | --- | --- | --- |
| Intel Core i5-3230M | `2f10e9e` (`main` with PR #685) | Pass | Pass |
| AMD E2-9000e Radeon R2 | `main` after `git pull`, commit not confirmed | Pass | Pass |

The basic test was not run again. The results are the test runner's verdicts; the logs were
not collected.
