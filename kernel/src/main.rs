//! Disruption OS – kärnans startpunkt.
//!
//! Limine laddar oss i 64-bitarsläge med sidtabeller på plats och anropar
//! `kmain`. Därifrån: arkitektur-init, konsol, välkomstbanner, skal.

#![no_std]
#![no_main]

mod arch;
mod console;
mod fs;
mod limine;
mod panic;
mod shell;
mod sync;

use console::Color;

pub const OS_NAME: &str = "Disruption OS";
pub const OS_VERSION: &str = env!("CARGO_PKG_VERSION");

#[unsafe(no_mangle)]
extern "C" fn kmain() -> ! {
    arch::init();

    let fb = limine::FRAMEBUFFER.response().and_then(|r| r.first());
    console::init(fb);

    if !limine::BASE_REVISION.is_supported() {
        panic!("Bootladdaren stöder inte Limine-protokollets basrevision 3");
    }

    banner();
    shell::run()
}

fn banner() {
    cprint!(Color::Cyan, "  ___  _                 _   _\n");
    cprint!(Color::Cyan, " |   \\(_)____ _ _  _ _ __| |_(_)___ _ _\n");
    cprint!(Color::Cyan, " | |) | (_-< '_| || | '_ \\  _| / _ \\ ' \\\n");
    cprint!(Color::Cyan, " |___/|_/__/_|  \\_,_| .__/\\__|_\\___/_||_|\n");
    cprint!(Color::Cyan, "                    |_|");
    cprint!(Color::Bright, "  OS {}\n\n", OS_VERSION);
    let mut buf = [0u8; 48];
    cprint!(Color::Dim, "Egen kärna i Rust · {} · {}\n", arch::NAME, arch::cpu_model(&mut buf));
    if let Some(f) = fs::find("motd.txt") {
        cprint!(Color::Yellow, "{}", f.data);
    }
    println!("Skriv 'help' för kommandon.\n");
}
