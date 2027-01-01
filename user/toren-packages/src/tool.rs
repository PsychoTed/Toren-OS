// SPDX-License-Identifier: MIT OR Apache-2.0
//! What Toren itself starts and that Flathub has among its runtimes, since it was made as a part of another app. Here it is
//! installed, updated and removed as an app of its own.

use crate::extension::Extension;
use alloc::format;
use alloc::string::String;
use toren_flatpak::{Manifest, PROCESSOR, is_name};

/// Runs Windows programs that draw with Direct3D (ADR-0072). For Flathub it is a part of Steam, which it does not need.
pub const PROTON: &str = "com.valvesoftware.Steam.CompatibilityTool.Proton-GE";
/// Runs all other Windows programs. Those that draw with OpenGL or Direct3D need what draws for that, which Wine does not ask for: Flatpak
/// gives it to every app.
pub const WINE: &str = "org.winehq.Wine";
/// What the app library says about it, in the form of `toren-shelf`. The server's catalogue has no parts of apps.
pub(crate) const ABOUT_PROTON: &str = "\
name Proton
summary For Windows games
summary.sv För Windows-spel
summary.de Für Windows-Spiele
summary.fr Pour les jeux Windows
developer GloriousEggroll, Valve
licence LGPL-2.1-or-later AND Zlib AND BSD-3-Clause AND others
category Game
keyword Direct3D
keyword DirectX
keyword Windows
paragraph Wine with other libraries for Direct3D 8 to 12. Toren starts Windows programs that draw with Direct3D in it, and all others in Wine, which has to be installed too.
paragraph In the Apps menu, the right mouse button on a Windows program lets you choose one of the two.
paragraph.sv Wine med andra bibliotek för Direct3D 8 till 12. Toren startar Windows-program som ritar med Direct3D i det, och alla andra i Wine, som också behöver vara installerat.
paragraph.sv I Apps-menyn kan du med höger musknapp på ett Windows-program välja ett av de två.
paragraph.de Wine mit anderen Bibliotheken für Direct3D 8 bis 12. Toren startet darin Windows-Programme, die mit Direct3D zeichnen, und alle anderen in Wine, das auch installiert sein muss.
paragraph.de Im Apps-Menü lässt sich mit der rechten Maustaste auf einem Windows-Programm eines der beiden wählen.
paragraph.fr Wine avec d’autres bibliothèques pour Direct3D 8 à 12. Toren y lance les programmes Windows qui dessinent avec Direct3D, et tous les autres dans Wine, qui doit aussi être installé.
paragraph.fr Dans le menu Apps, le bouton droit de la souris sur un programme Windows permet de choisir l’un des deux.
";
/// The programs that draw for it (Vulkan), for all graphics hardware and for none. A runtime only says where they would be.
pub(crate) const DRIVERS: &str = "org.freedesktop.Platform.GL.default";
/// What a runtime says about them.
const DRIVERS_HEADING: &str = "Extension org.freedesktop.Platform.GL";
/// Where they are among the files of [`PROTON`].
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
pub(crate) fn drivers_of(id: &str, manifest: Manifest<'_>) -> Option<Extension> {
    let (_, branch) = crate::runtime(runtime_of(id, manifest).filter(|_| id == PROTON)?)?;
    Some(Extension::new(DRIVERS, branch, &[DRIVERS_FOLDER]))
}

/// Whether the app `id` shares the drivers of its runtime also when it does not draw with the graphics card. Proton has its own.
pub(crate) fn always_draws(id: &str) -> bool {
    id == WINE
}

/// The branch of the drivers that apps on this runtime share.
pub(crate) fn shared_drivers<'a>(runtime: Manifest<'a>) -> Option<&'a str> {
    let first = runtime.list(DRIVERS_HEADING, "versions").next();
    first.filter(|branch| is_name(branch))
}

/// What the server's list calls them.
pub(crate) fn drivers_name(branch: &str) -> String {
    format!("runtime/{DRIVERS}/{PROCESSOR}/{branch}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proton_is_an_app_here() {
        // As Flathub has it.
        let text = "[Runtime]\nname=com.valvesoftware.Steam.CompatibilityTool.Proton-GE\nsdk=org.freedesktop.Sdk/x86_64/26.08\n
[ExtensionOf]\nref=app/com.valvesoftware.Steam/x86_64/stable\nruntime=org.freedesktop.Platform/x86_64/26.08\n";
        let manifest = Manifest::new(text);
        let own = "org.freedesktop.Platform/x86_64/26.08";
        assert_eq!(runtime_of(PROTON, manifest), Some(own));
        assert_eq!(full_name(PROTON), format!("runtime/{PROTON}/x86_64/stable"));
        let parts: Vec<_> = crate::extension::extensions(PROTON, manifest).collect();
        assert_eq!(parts.len(), 1);
        let drivers = "runtime/org.freedesktop.Platform.GL.default/x86_64/26.08";
        assert_eq!(parts[0].name, drivers);

        assert!(!always_draws(PROTON));

        // Nobody else becomes one by saying the same.
        assert_eq!(runtime_of("org.example.Other", manifest), None);
        assert!(drivers_of("org.example.Other", manifest).is_none());
        assert_eq!(
            full_name("org.example.Other"),
            "app/org.example.Other/x86_64/stable"
        );
    }

    #[test]
    fn the_app_library_can_read_what_is_said_about_it() {
        let text = format!("app {PROTON}\n{ABOUT_PROTON}");
        let about = toren_shelf::apps(&text).next().unwrap();
        assert_eq!(about.name("sv"), Some("Proton"));
        assert_eq!(about.description("").len(), 2);
        for language in ["sv", "de", "fr"] {
            assert_ne!(about.summary(language), about.summary(""));
            assert_eq!(about.description(language).len(), 2);
            assert_ne!(about.description(language), about.description(""));
        }
    }
}
