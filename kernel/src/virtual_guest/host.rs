// SPDX-License-Identifier: MIT OR Apache-2.0
//! Starts `vm-host`, the program that runs the driver VM (docs/DRIVER_VM.md), when the boot medium has a
//! guest for it. Only the test case `driver_vm` does so today.

use crate::cap::{Object, rights};
use crate::programs::{BootModuleGrant, Grant, StartError, Target};
use alloc::sync::Arc;

/// The guest's 64 MiB and its page tables.
pub(crate) const GUEST_PAGES: u64 = 16 * 1024 + 256;
/// Boot modules. Neither is part of Toren (tools/driver-vm builds them).
const LINUX: &str = "driver-vm-linux";
const RAMDISK: &str = "driver-vm-ramdisk";
const MAX_LINUX: usize = 32 << 20;
const MAX_RAMDISK: usize = 16 << 20;

/// `None` without the program or a guest.
pub(crate) fn start(args: &str) -> Option<Result<Arc<crate::process::Process>, StartError>> {
    let Some(Target::Module(program)) = crate::programs::find_any("vm-host") else { return None };
    let files = [
        BootModuleGrant::find(LINUX, "linux", MAX_LINUX)?,
        BootModuleGrant::find(RAMDISK, "ramdisk", MAX_RAMDISK)?,
    ];
    let creator = Grant { name: "vm-creator", object: Object::VmCreator, rights: rights::SEND, under: None, flags: 0 };
    let mut grants = alloc::vec::Vec::from([creator]);
    // The guest's network card becomes Toren's.
    grants.extend(crate::net::driver_grant());
    Some(crate::programs::start_module_with_boot_modules(program, args, &grants, &files))
}

/// The case `driver_vm`: Linux boots until its first program says that it runs.
pub(crate) fn test() -> bool {
    use crate::process::ExitStatus;
    let start_ms = crate::time::ticks();
    let status = match start("check") {
        Some(Ok(process)) => process.wait(120_000),
        other => {
            crate::test::line(format_args!("driver_vm start={:?}", other.map(|result| result.err())));
            return false;
        }
    };
    crate::test::line(format_args!("driver_vm status={status:?} ticks={}", crate::time::ticks() - start_ms));
    status == Some(ExitStatus::Exited(0))
}
