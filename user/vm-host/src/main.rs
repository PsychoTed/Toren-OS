// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs the driver VM (docs/DRIVER_VM.md): loads Linux into a virtual machine and imitates the few devices it
//! needs. The kernel enters and leaves the guest (ADR-0044); everything here is an ordinary program.
//!
//! What the guest writes, says and asks for is hostile input.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(any(test, target_os = "none"))]
mod boot;
#[cfg(any(test, target_os = "none"))]
mod console;
#[cfg(any(test, target_os = "none"))]
mod devices;
#[cfg(any(test, target_os = "none"))]
mod feed;
#[cfg(any(test, target_os = "none"))]
mod firmware;
#[cfg(any(test, target_os = "none"))]
mod graphics;
#[cfg(any(test, target_os = "none"))]
#[path = "../../graphics-link.rs"]
#[allow(dead_code)] // shared with the graphics guest's program
mod graphics_link;
#[cfg(any(test, target_os = "none"))]
#[path = "../../graphics-protocol.rs"]
#[allow(dead_code)] // shared with the programs
mod graphics_protocol;
#[cfg(any(test, target_os = "none"))]
mod growth;
#[cfg(target_os = "none")]
mod host;
#[cfg(any(test, target_os = "none"))]
mod ioapic;
#[cfg(any(test, target_os = "none"))]
mod known;
#[cfg(target_os = "none")]
#[path = "../../link-device.rs"]
mod link_device;
#[cfg(any(test, target_os = "none"))]
mod login;
#[cfg(any(test, target_os = "none"))]
mod memory;
#[cfg(any(test, target_os = "none"))]
mod nearby;
#[cfg(any(test, target_os = "none"))]
mod net;
#[cfg(target_os = "none")]
#[path = "../../net-device.rs"]
mod net_device;
#[cfg(target_os = "none")]
#[path = "../../net-link.rs"]
#[allow(dead_code)] // shared with net-service
mod net_link;
#[cfg(target_os = "none")]
mod painter;
#[cfg(any(test, target_os = "none"))]
mod pci;
#[cfg(any(test, target_os = "none"))]
mod port;
#[cfg(any(test, target_os = "none"))]
mod sound;
#[cfg(any(test, target_os = "none"))]
#[path = "../../sound-link.rs"]
#[allow(dead_code)] // shared with the sound guest's program
mod sound_link;
#[cfg(any(test, target_os = "none"))]
mod sound_pipe;
#[cfg(target_os = "none")]
#[path = "../../sound-protocol.rs"]
#[allow(dead_code)] // shared with sound-service and the programs
mod sound_protocol;
#[cfg(any(test, target_os = "none"))]
#[path = "../../sound-ring.rs"]
#[allow(dead_code)] // shared with sound-service and the programs
mod sound_ring;
#[cfg(target_os = "none")]
mod speaker;
#[cfg(target_os = "none")]
mod store;
#[cfg(target_os = "none")]
#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // shared with the file service
mod tfs_protocol;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(target_os = "none", allow(dead_code))] // nothing is sent to the guest's console yet
mod uart;
#[cfg(any(test, target_os = "none"))]
mod uplink;
#[cfg(target_os = "none")]
mod usb;
#[cfg(any(test, target_os = "none"))]
#[path = "../../usb-link.rs"]
#[allow(dead_code)] // shared with xhci-driver
mod usb_link;
#[cfg(any(test, target_os = "none"))]
mod virtio;
#[cfg(target_os = "none")]
mod wifi;
#[cfg(any(test, target_os = "none"))]
#[path = "../../wifi-protocol.rs"]
#[allow(dead_code)] // shared with the shell
mod wifi_protocol;

#[cfg(target_os = "none")]
libtoren::entry_on_stack!(host::map_stack, enter);

#[cfg(target_os = "none")]
extern "C" fn enter(block: *const u8) -> ! {
    // SAFETY: the kernel's startup block, as the entry got it.
    unsafe { libtoren::enter(block, host::run) }
}

#[cfg(target_os = "none")]
#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    libtoren::panic_exit(info)
}
