# ADR-0003: Microkernel and no loadable modules in ring 0

- **Status:** Decided
- **Type:** Architecture
- **Date:** 2026-12-08

## Context

Most real kernel intrusions and crashes (BYOVD, CrowdStrike 2024) come from drivers and third-party code in ring 0.

## Decision

The kernel contains only memory, scheduling, IPC, capabilities, interrupt routing and time. Drivers, filesystems, networking and graphics run in user mode with MMIO, interrupt and IOMMU-restricted DMA capabilities. **No loadable modules in ring 0, never.**

## Alternatives considered

Monolithic kernel (simpler and faster, but a bug in a driver owns the machine), hybrid like Windows/macOS.

## Consequences and accepted drawbacks

More context switches, more complex driver design, graphics will be hardest. Without IOMMU, driver isolation is weaker.
