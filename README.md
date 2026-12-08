# Disruption OS 0.1.1

En egen operativsystemkärna i Rust, skriven från grunden. Ingen Linux under, ingen DOS.
Version 0.1 bootar i QEMU (BIOS och UEFI) till en textterminal med ett skal vars
kommandon finns med både DOS- och Linux-namn.

![Skärmdump](docs/screenshot.png)

## Vad som finns

- Bootar via **Limine 11** (BIOS + UEFI) på x86_64
- Grafisk textkonsol (1280x800 i QEMU) med typsnittet Noto Sans Mono, åäö fungerar
- **Flerspråkigt**: engelska och svenska (`lang en` / `lang sv`). Språk och tangentbordslayout
  är separata inställningar och sätts på bootraden i `limine.conf` (`lang=sv keymap=se`).
  Bootmenyn har ett svenskt och ett engelskt alternativ. Se `docs/DESIGN.md`.
- PS/2-tangentbord med svensk och amerikansk layout (`keymap se` / `keymap us`)
- Seriell konsol (COM1) speglar allt, och går att skriva i: `make run-serial`
- Felskärm för CPU-undantag i stället för tyst omstart (`crash` testar den)
- Skal med radredigering, historik (pil upp/ned), Tab-komplettering, Ctrl+C, Ctrl+L
- Arkitekturlager: allt CPU-specifikt bor i `kernel/src/arch/<arch>/`. aarch64 kompilerar redan (som stomme)

## Kommandon

| DOS | Linux | Gör |
|---|---|---|
| `help`, `?` | `man` | listar kommandon |
| `cls` | `clear` | rensar skärmen |
| `dir` | `ls` | listar filer (inbyggt, skrivskyddat minnesfilsystem) |
| `type` | `cat` | visar en fil |
| `ver` | `uname [-a]` | version, bootladdare, skärm |
| `mem` | `free [-v]` | minneskarta från bootladdaren |
| `time`, `date` | `date` | datum och tid från RTC (UTC) |
| | `cpu`, `lscpu` | processormodell |
| `echo` | `echo` | skriver text |
| | `whoami`, `history` | |
| `keyb` | `keymap`, `loadkeys` `[se\|us]` | tangentbordslayout |
| | `lang [en\|sv]` | språk i gränssnittet |
| | `locale` | visar språk, tangentbord, tidszon |
| `reboot` | `reboot` | startar om |
| `shutdown` | `poweroff`, `halt` | stänger av |
| | `crash` | utlöser ett CPU-undantag med flit |

Kommandonamn är skiftlägesokänsliga, som i DOS.

## Bygga och köra

Kräver Linux (eller WSL2 på Windows, eller macOS med Homebrew-motsvarigheterna).

```sh
# 1. Rust (stabil, ingen nightly behövs)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup target add x86_64-unknown-none aarch64-unknown-none

# 2. Verktyg (Debian/Ubuntu)
sudo apt install qemu-system-x86 xorriso git make ovmf

# 3. Bygg och kör
make run          # QEMU-fönster, BIOS-boot
make run-uefi     # QEMU-fönster, UEFI-boot (OVMF)
make run-serial   # ingen grafik: din terminal blir systemets konsol (Ctrl+A X avslutar)
make check-arm    # kontrollerar att kärnan kompilerar för aarch64
```

`make` hämtar Limines färdiga binärer (gren `v11.x-binary`) till `vendor/limine` första gången.
ISO-filen hamnar i `build/disruption-x86_64.iso` och kan också startas i VirtualBox/VMware
eller skrivas till ett USB-minne (BIOS/UEFI-boot på riktig PC är dock inte testat än).

## Struktur

```
Makefile, limine.conf        bygg-ISO och boot-konfiguration
kernel/
  build.rs                   väljer länkskript per arkitektur
  linker-x86_64.ld           kärnan ligger på 0xffffffff80000000
  linker-aarch64.ld
  src/main.rs                startpunkt (kmain) och välkomstbanner
  src/limine.rs              egen implementation av Limine-protokollet
  src/console.rs             textkonsol på bildbuffert + seriell spegling
  src/shell.rs               skalet och alla kommandon
  src/i18n.rs                alla texter, per språk
  src/fs.rs                  inbyggda filer (platshållare)
  src/panic.rs               kärnpanik och CPU-undantag
  src/sync.rs                spinnlås
  src/arch/mod.rs            arkitekturgränssnittet
  src/arch/x86_64/           seriell port, PS/2, IDT, RTC, omstart/avstängning
  src/arch/aarch64/          stomme
docs/DESIGN.md               designprinciper och färdplan
```

## Ärliga begränsningar i 0.1

- Ingen minneshantering än: ingen heap, inga egna sidtabeller. Allt är statiska buffertar.
- Inga hårdvaruavbrott: tangentbord och seriell port läses med polling (CPU:n spinner).
- Ingen lagring: "filerna" är inbakade i kärnan.
- Allt kör i ring 0, det finns inga processer eller användarläge. Säkerhetsmodellen i
  `docs/DESIGN.md` är alltså en plan, inte något som skyddar dig idag.
- aarch64 kompilerar men bootar inte.

## Licens

Dubbellicens: du väljer själv **MIT** ([LICENSE-MIT](LICENSE-MIT)) eller **Apache 2.0**
([LICENSE-APACHE](LICENSE-APACHE)). Det är samma upplägg som Rust själv använder.
Sharing is caring.

Om inget annat sägs uttryckligen licensieras bidrag till projektet under samma två
licenser, utan ytterligare villkor.

Tredjepartskod: Limine (bootladdare, hämtas vid bygget) är BSD-2-Clause, och typsnittet
Noto Sans Mono (via noto-sans-mono-bitmap) är under SIL Open Font License.
