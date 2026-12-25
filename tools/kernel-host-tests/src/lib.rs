// SPDX-License-Identifier: MIT OR Apache-2.0
//! Kernel modules that are pure logic, compiled for the build host so that `cargo test` runs their
//! unit tests. Add a module here when it uses nothing from the rest of the kernel.

extern crate alloc;

#[path = "../../../kernel/src/virtual_guest/lapic.rs"]
pub mod lapic;

#[path = "../../../kernel/src/arch/x86_64/iommu/tables.rs"]
pub mod iommu_tables;

#[path = "../../../kernel/src/syslog/ring.rs"]
pub mod syslog_ring;

#[path = "../../../kernel/src/arch/aarch64/fdt.rs"]
pub mod fdt;
