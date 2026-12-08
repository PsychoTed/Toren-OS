//! Ett litet, inbyggt och skrivskyddat filsystem i minnet.
//! Platshållare tills vi har en riktig lagringsdrivrutin och ett riktigt filsystem.
//!
//! Filer är innehåll, inte gränssnittstext, så de översätts inte via i18n.
//! Systemets egna dokument skrivs på engelska (källspråket).

pub struct File {
    pub name: &'static str,
    pub data: &'static str,
}

pub static FILES: &[File] = &[
    File {
        name: "readme.txt",
        data: "Welcome to Disruption OS!\n\
               \n\
               This is a kernel written from scratch in Rust.\n\
               No Linux under the hood, no DOS, just your code.\n\
               \n\
               Type 'help' to see what's here. 'lang sv' switches to Swedish.\n",
    },
    File {
        name: "roadmap.txt",
        data: "Roadmap\n\
               -------\n\
               [x] Boots via Limine (BIOS and UEFI) in QEMU\n\
               [x] Text console, keyboard (se/us), serial port\n\
               [x] Error screen for CPU exceptions\n\
               [x] Multilingual UI (en, sv)\n\
               [x] Physical memory manager (buddy) + heap (alloc)\n\
               [x] Own page tables with W^X, KASLR, guard pages\n\
               [x] Interrupts: APIC, timer, interrupt-driven keyboard\n\
               [ ] SMP, slab caches, reclaim bootloader memory\n\
               [ ] User mode (ring 3), capability-based system calls\n\
               [ ] Processes and scheduler\n\
               [ ] Storage (virtio-blk / NVMe) and a real file system\n\
               [ ] Snapshots + encryption with the user's own key\n\
               [ ] aarch64: QEMU virt, then Raspberry Pi 5\n",
    },
];

pub fn find(name: &str) -> Option<&'static File> {
    FILES.iter().find(|f| f.name.eq_ignore_ascii_case(name))
}
