//! Ett litet, inbyggt och skrivskyddat filsystem i minnet.
//! Platshållare tills vi har en riktig lagringsdrivrutin och ett riktigt filsystem.

pub struct File {
    pub name: &'static str,
    pub data: &'static str,
}

pub static FILES: &[File] = &[
    File {
        name: "readme.txt",
        data: "Välkommen till Disruption OS!\n\
               \n\
               Det här är en egen kärna skriven i Rust, från grunden.\n\
               Ingen Linux under huven, ingen DOS, bara din kod.\n\
               \n\
               Skriv 'help' för att se vad som finns.\n",
    },
    File {
        name: "roadmap.txt",
        data: "Färdplan\n\
               --------\n\
               [x] Bootar via Limine (BIOS och UEFI) i QEMU\n\
               [x] Textkonsol, tangentbord (se/us), seriell port\n\
               [x] Felskärm för CPU-undantag\n\
               [ ] Fysisk minneshantering + heap (alloc)\n\
               [ ] Avbrott: APIC, timer, tangentbord utan polling\n\
               [ ] Sidtabeller i egen regi, användarläge (ring 3)\n\
               [ ] Processer och schemaläggare\n\
               [ ] Lagring (virtio-blk / NVMe) och ett riktigt filsystem\n\
               [ ] Ögonblicksbilder (snapshots) + kryptering med användarens nyckel\n\
               [ ] aarch64: QEMU virt, sedan Raspberry Pi 5\n",
    },
    File {
        name: "motd.txt",
        data: "Omöjligt är bara ett ord som ännu inte har fått en kärna.\n",
    },
];

pub fn find(name: &str) -> Option<&'static File> {
    FILES.iter().find(|f| f.name.eq_ignore_ascii_case(name))
}
