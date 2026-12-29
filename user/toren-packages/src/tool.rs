// SPDX-License-Identifier: MIT OR Apache-2.0
//! What Toren itself starts and that Flathub has among its runtimes, since it was made as a part of another app. Here it is
//! installed, updated and removed as an app of its own.

use crate::extension::Extension;
use alloc::format;
use alloc::string::String;
use toren_flatpak::{Manifest, PROCESSOR};

/// Runs Windows programs that draw with Direct3D (ADR-0072). For Flathub it is a part of Steam, which it does not need.
pub const PROTON: &str = "com.valvesoftware.Steam.CompatibilityTool.Proton-GE";
/// The programs that draw for it (Vulkan), for all graphics hardware and for none. A runtime only says where they would be.
const DRIVERS: &str = "org.freedesktop.Platform.GL.default";
/// Where they are among its files.
const DRIVERS_FOLDER: &str = "graphics";

/// What the server's list calls the app `id`.
pub(crate) fn full_name(id: &str) -> String {
    let kind = if id == PROTON { "runtime" } else { "app" };
    format!("{kind}/{id}/{PROCESSOR}/stable")
}

/// What the app `id` runs on, such as `org.gnome.Platform/x86_64/49`.
pub(crate) fn runtime_of<'a>(id: &str, manifest: Manifest<'a>) -> Option<&'a str> {
    match id {
        PROTON => manifest.get("ExtensionOf", "runtime"),
        _ => manifest.runtime(),
    }
}

/// The part that the app `id` needs without saying so. It is made together with its runtime, and has the same branch.
pub(crate) fn drivers(id: &str, manifest: Manifest<'_>) -> Option<Extension> {
    let (_, branch) = crate::runtime(runtime_of(id, manifest).filter(|_| id == PROTON)?)?;
    Some(Extension::new(DRIVERS, branch, &[DRIVERS_FOLDER]))
}
