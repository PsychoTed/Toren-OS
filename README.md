# Disruption OS 0.2

En egen operativsystemkärna i Rust, skriven från grunden. Ingen Linux under, ingen DOS.
Version 0.2 har egen minneshantering (W^X, KASLR, skyddssidor, heap) och avbrott.
Den bootar i QEMU (BIOS och UEFI) till en textterminal med ett skal vars
kommandon finns med både DOS- och Linux-namn.

![Skärmdump](docs/screenshot.png)

## Vad som finns

**Nytt i 0.3** (detaljer i [CHANGELOG.md](CHANGELOG.md) och [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)):
- **Flera kärnor (SMP)**, upp till 16, med kärntrådar och en gemensam schemaläggare. Kärnor utöver 16
  parkeras. Sidtabellerna, låsen och TLB-shootdowns är byggda för samtidig användning
- **Automatiska tester**: `make test` bootar 18 fall i QEMU (BIOS och UEFI, 1–20 kärnor), med 26
  självtester, framkallade krascher, läck- och händelsekontroll. Körs i CI vid varje push
- **Resursbudget och mätvärdeshistorik**: kärnans storlek (mjuk gräns 230 KiB, hård 256 KiB), RAM i
  vila, per kärna och per tråd mäts i varje testkörning. `make metrics` visar utvecklingen
- Kärnan krympte från 336 till 216 KiB (konsolen flyttade till heapen), och bootladdarens minne
  återtas (ca 3 MiB i QEMU)
- Slab-cachar för små objekt, strukturerade händelsekoder (`log`) och `--json` på 14 kommandon
- Nya kommandon: `ps`, `irq`, `stress`, `log`, `cpu` med kärnor och topologi

**Nytt i 0.2** (detaljer i [docs/MEMORY.md](docs/MEMORY.md)):
- Buddy-allokator för fysiskt minne, egna sidtabeller, heap i kärnan (`Box`, `Vec`, `String`)
- **W^X** i hela kärnan, både per mappning och per fysisk sida (inga skrivbara alias till kärnkoden),
  kontrollerat av en granskning av alla sidtabeller (`security`, `selftest`). Se ADR-0015
- **KASLR**: kärnan hamnar på en ny slumpad adress vid varje start
- Skyddssidor under stackar och före heapen, nollställning av minne, SMEP/SMAP/UMIP där CPU:n har dem
- JIT-minne via dubbelmappning, så att emulatorer och JIT-motorer fungerar trots W^X
- Avbrott: APIC-timer (100 Hz), tangentbord och seriell port. Processorn sover när inget händer
- Nya kommandon: `security`, `selftest`, `pools`, `acpi`, `uptime`, `sleep`, `crash wx|hhdm|nx|null|stack`

**Från tidigare:**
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
| | `cpu`, `lscpu` | processormodell, kärnor (hårdvaru-id, kapacitet, cache, vad som kör) |
| `echo` | `echo` | skriver text |
| | `whoami`, `history` | |
| `keyb` | `keymap`, `loadkeys` `[se\|us]` | tangentbordslayout |
| | `lang [en\|sv]` | språk i gränssnittet |
| | `locale` | visar språk, tangentbord, tidszon |
| `reboot` | `reboot` | startar om |
| `shutdown` | `poweroff`, `halt` | stänger av |
| | `uptime`, `sleep <s>` | tid sedan start, vänta |
| | `security`, `sec` | vilka skydd som är aktiva (W^X, KASLR, SMEP ...) |
| | `selftest` | testar minne, heap, JIT, W^X, timer, händelser och JSON |
| | `ps`, `tasklist` | kärntrådar, tillstånd, CPU-tid och kärna |
| | `irq`, `interrupts` | avbrott per kärna (timer, tangentbord, seriell port, TLB-shootdown) |
| | `stress [s]` | stresstestar trådar på alla kärnor (delat lås, allokeringar) |
| | `log`, `dmesg` | händelseloggen (strukturerade händelser med stabila ID:n) |
| | `--json` | efter `ver`, `mem`, `cpu`, `date`, `uptime`, `locale`, `ls`, `pools`, `security`, `acpi`, `selftest`, `ps`, `irq`, `log`: maskinläsbar utdata |
| | `pools` | minnespooler |
| | `acpi` | maskinens ACPI-tabeller |
| | `crash [ud\|wx\|hhdm\|nx\|null\|stack\|yield_locked\|double_free\|bad_order]` | orsakar ett fel med flit, för att se att skydden stoppar det |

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
make test         # automatiska tester i QEMU, BIOS + UEFI (docs/TESTING.md)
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
  src/mm/                    minne: frame (buddy), heap, stack, jit, pool
  src/acpi.rs                ACPI-tabeller (MADT, IOMMU-detektering)
  src/time.rs                uptime och sleep
  src/arch/mod.rs            arkitekturgränssnittet
  src/arch/x86_64/           sidtabeller, GDT/TSS, IDT, APIC, avbrott, PS/2, seriell port, RTC
  src/arch/aarch64/          stomme
docs/                        all dokumentation, se nedan
```

## Dokumentation

Dokumentationen räcker för nu: fokus är tillbaka på koden. Öppna frågor i dokumenten tas när
respektive milstolpe börjar.

Börja med [docs/DESIGN.md](docs/DESIGN.md) (varför) och [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
(hur, med karta över alla dokument). Färdplanen finns bara i [docs/ROADMAP.md](docs/ROADMAP.md).

| Dokument | Innehåll |
|---|---|
| [DESIGN](docs/DESIGN.md) | Principer 1–7 och varför |
| [ARCHITECTURE](docs/ARCHITECTURE.md) | Översikt och dokumentkarta |
| [ROADMAP](docs/ROADMAP.md) | Färdplan |
| [SECURITY_MODEL](docs/SECURITY_MODEL.md), [THREAT_MODEL](docs/THREAT_MODEL.md) | Garantier, gränser och hotbild |
| [CAPABILITIES](docs/CAPABILITIES.md), [IPC](docs/IPC.md), [ABI](docs/ABI.md) | Rättigheter, kommunikation, gränssnitt mot kärnan |
| [MEMORY](docs/MEMORY.md) | Minne och avbrott: byggt i 0.2 och målbild |
| [DFS](docs/DFS.md), [CRYPTO](docs/CRYPTO.md), [BOOT](docs/BOOT.md) | Filsystem, kryptografi, bootkedja |
| [IDENTITY](docs/IDENTITY.md), [COMPATIBILITY](docs/COMPATIBILITY.md) | Ägarskap, Linux/Wine/emulatorer |
| [GUI](docs/GUI.md) | Skrivbordsmiljö (koncept) |
| [HARDWARE_PORTABILITY](docs/HARDWARE_PORTABILITY.md) | Antaganden om hårdvara som koden inte får bygga in |
| [TESTING](docs/TESTING.md) | Verifiering |
| [adr/](docs/adr/) | Beslut med alternativ och nackdelar |
| [CHANGELOG](CHANGELOG.md), [SECURITY](SECURITY.md), [CONTRIBUTING](CONTRIBUTING.md), [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES.md) | |

## Ärliga begränsningar i 0.3

- Högst 16 kärnor. På maskiner med fler parkeras resten, och då återtas inte bootladdarens minne.
- En gemensam körkö och ett lås för schemaläggaren: bra nog nu, inte för många kärnor.
- Ingen lagring: "filerna" är inbakade i kärnan.
- Allt kör i ring 0, det finns inga processer eller användarläge. Skydden gör kärnan
  robustare mot sina egna buggar och angrepp svårare, men det finns ingen gräns mellan program än.
  Capability-modellen ([docs/CAPABILITIES.md](docs/CAPABILITIES.md)) är fortfarande en plan, och
  garantierna i [docs/SECURITY_MODEL.md](docs/SECURITY_MODEL.md) gäller inte än.
- Testerna kör i QEMU utan KVM: tider är brusiga, och verklig hårdvara är inte provad än.
- KASLR faller tillbaka på TSC om CPU:n saknar RDRAND, vilket är svag slump.
- aarch64 kompilerar men bootar inte.

## Licens

Dubbellicens: du väljer själv **MIT** ([LICENSE-MIT](LICENSE-MIT)) eller **Apache 2.0**
([LICENSE-APACHE](LICENSE-APACHE)). Det är samma upplägg som Rust själv använder.
Sharing is caring.

Om inget annat sägs uttryckligen licensieras bidrag till projektet under samma två
licenser, utan ytterligare villkor.

Tredjepartskod och licenser: se [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
