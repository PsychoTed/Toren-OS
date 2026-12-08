//! Disruption OS – kärnans startpunkt.
//!
//! SPDX-License-Identifier: MIT OR Apache-2.0
//!
//! Limine laddar oss i 64-bitarsläge med sidtabeller på plats och anropar
//! `kmain`. Därifrån: arkitektur-init, inställningar, konsol, banner, skal.

#![no_std]
#![no_main]

mod arch;
mod console;
mod fs;
mod i18n;
mod limine;
mod panic;
mod shell;
mod sync;

use console::Color;
use i18n::{Msg, t};

pub const OS_NAME: &str = "Disruption OS";
pub const OS_VERSION: &str = env!("CARGO_PKG_VERSION");

#[unsafe(no_mangle)]
extern "C" fn kmain() -> ! {
    arch::init();
    apply_boot_settings();

    let fb = limine::FRAMEBUFFER.response().and_then(|r| r.first());
    console::init(fb);

    if !limine::BASE_REVISION.is_supported() {
        panic!("{}", t(Msg::BaseRevUnsupported));
    }

    banner();
    shell::run()
}

/// Läser inställningar från kärnans kommandorad, t.ex. `lang=sv keymap=se`.
/// Standard när inget anges: engelska och amerikanskt tangentbord.
/// (Senare: en konfigurationsfil som installationsprogrammet skriver.)
fn apply_boot_settings() {
    let Some(resp) = limine::CMDLINE.response() else { return };
    for opt in resp.cmdline().split_whitespace() {
        match opt.split_once('=') {
            Some(("lang", v)) => {
                if let Some(l) = i18n::Lang::from_code(v) {
                    i18n::set_lang(l);
                }
            }
            Some(("keymap", v)) => {
                if let Some(k) = arch::Keymap::from_code(v) {
                    arch::set_keymap(k);
                }
            }
            _ => {}
        }
    }
}

fn banner() {
    cprint!(Color::Cyan, "  ___  _                 _   _\n");
    cprint!(Color::Cyan, " |   \\(_)____ _ _  _ _ __| |_(_)___ _ _\n");
    cprint!(Color::Cyan, " | |) | (_-< '_| || | '_ \\  _| / _ \\ ' \\\n");
    cprint!(Color::Cyan, " |___/|_/__/_|  \\_,_| .__/\\__|_\\___/_||_|\n");
    cprint!(Color::Cyan, "                    |_|");
    cprint!(Color::Bright, "  OS {}\n\n", OS_VERSION);
    let mut buf = [0u8; 48];
    cprint!(Color::Dim, "{} · {} · {}\n", t(Msg::Tagline), arch::NAME, arch::cpu_model(&mut buf));
    cprint!(Color::Yellow, "{}\n", t(Msg::Motd));
    println!("{}\n", t(Msg::TypeHelp));
}
