# Färdplan

Den enda färdplanen. DESIGN.md och ARCHITECTURE.md hänvisar hit. Ordningen är reviderad efter den
externa granskningen i december 2026: säkerhetsfundament och tester före funktioner, och filsystemet
utvecklas separat.

**Dokumentationen räcker för nu (2026-12-08).** Två externa granskningar har inte hittat några
fundamentala arkitekturproblem. Fokus går tillbaka till koden. Öppna frågor i dokumenten tas när
respektive milstolpe börjar, inte i förväg.

Regel: en milstolpe är klar när dess tester finns och går igenom i QEMU (se [TESTING.md](TESTING.md)),
inte när koden "fungerar på min maskin".

## Kärnspåret

| Version | Innehåll | Status |
|---|---|---|
| 0.1 | Boot (BIOS + UEFI via Limine), textkonsol, tangentbord, skal, felskärm | ✅ |
| 0.1.1 | Flerspråkigt gränssnitt (en, sv), språk och tangentbord som separata inställningar | ✅ |
| 0.2 | Buddy-allokator, egna sidtabeller, W^X, KASLR, skyddssidor, heap, JIT-minne, APIC-avbrott och timer. Se [MEMORY.md](MEMORY.md) | ✅ |
| 0.3 | **Automatiska QEMU-tester** (BIOS + UEFI, `selftest` med utfall via `isa-debug-exit`), kärntrådar och enkel schemaläggare, flera kärnor (SMP), återta bootladdarens minne, slab-cachar, strukturerade händelsekoder och `--json` i skalet, resursbudget i testerna (kärnans storlek och RAM i vila mäts och jämförs med förra versionen) | ✅ |
| 0.4 | Användarläge (ring 3), egna adressrymder per process, minimala systemanrop, ABI v0 ([ABI.md](ABI.md)) | nästa |
| 0.5 | Capability-system, IPC och processisolering ([CAPABILITIES.md](CAPABILITIES.md), [IPC.md](IPC.md)). Skalet och översättningarna flyttar ut ur kärnan. `cap list`. **Krav: capability-budget per process** (CAPABILITIES.md). **Realtid (ADR-0018):** schemaläggningsklasser (tidsdelning + realtid med fast prioritet som capability, med takgräns), prioritetsarv i vänteprimitiv och IPC, latensmätningar med värsta fall och jitter | |
| 0.6 | Drivrutiner i användarläge, delat minne som capability, IOMMU (QEMU `intel-iommu`). Rhai i användarläge med resursgränser. **Realtid (ADR-0018):** högupplösta engångstimrar (ClockEvent), tråd- och avbrottsaffinitet, låst minne utan sidfel | |
| 0.7 | virtio-blk i användarläge, grundläggande persistent lagring (läsa DFS-avbilder skapade på Linux) | |
| 0.8 | Integration av det separat utvecklade och testade DFS: läs/skriv, ögonblicksbilder, kryptering, nyckelhierarki, återställningsnyckel vid installation | |
| 0.9 | Verifierad boot, signerade uppdateringar, A/B med installerad/bekräftad/lägsta version, anti-rollback, signerad kryptopolicy, återställningsläge ([BOOT.md](BOOT.md), [CRYPTO.md](CRYPTO.md)) | |
| 0.10 | Grundläggande nätverk (virtio-net, TCP/IP i användarläge, TLS med hybrid PQ) | |
| 0.11 | aarch64 i QEMU `virt`, sedan Raspberry Pi 5 | |
| 0.12 | Grundläggande grafiskt gränssnitt (virtio-gpu, sedan V3D på Pi 5). Designriktning: [GUI.md](GUI.md) | |
| 0.13 | USB i användarläge (xHCI, HID) som grund för ljud och indata | |
| 0.14 | Ljud (ADR-0018): Disruption Audio Service, USB Audio Class 2, USB MIDI, exklusiv kanalåtkomst, delade buffertar. Krav: missade deadlines mäts med 64 samples vid 48 kHz på riktig hårdvara | |
| senare | Linux-kompatibilitet (börja med ett statiskt länkat program), avancerad grafik, emulatorer, Wine, ASIO-brygga för Wine (ADR-0018) | |

## Parallella spår (utanför kärnan, kan göras när som helst)

| Spår | Innehåll | Krav innan det används i kärnspåret |
|---|---|---|
| **DFS-biblioteket** | Eget crate (`no_std` + `alloc`, med `std`-läge för Linux). Formatet enligt [DFS.md](DFS.md) med autentiseringstaggar, nyckelgenerationer, nonces och transaktioner **från första skrivbara versionen** | Fuzzing, simulerade strömavbrott, miljontals slumpade operationer på Linux |
| **dfs-recovery** | Fristående verktyg för Linux, Windows och macOS som läser en volym med återställningsnyckeln | Klart och testat innan 0.8 släpps. Ingen krypterad användardata utan fungerande återställning |
| **Kryptoformat och signeringsverktyg** | Nyckelpaket, manifestformat, `dsign`-verktyg ([CRYPTO.md](CRYPTO.md)) | Testvektorer, granskade bibliotek |
| **aarch64-stommen** | `make check-arm` i varje testkörning så att arkitekturlagret inte ruttnar | Körs automatiskt |

## Utredningar före en milstolpe

| Utredning | Före | Frågor |
|---|---|---|
| **GPU-strategin** ([ADR-0017](adr/0017-personligheter-och-abi-forberedelser.md)) | 0.12 | Egna drivrutiner, portade drivrutiner (LinuxKPI-liknande), Magma, Linuxbaserad drivrutinsdomän, virtio-gpu som första plattform |
| **Ljud** ([ADR-0018](adr/0018-realtid-och-ljud.md)) | 0.14 | Ableton Live och plugins i aktuell Wine, ASIO-gränssnittet och dess licens, återanvändbara UAC2- och MIDI-drivrutiner, klockdomäner med flera ljudkort |

## Öppna frågor

- Ska 0.7 ha ett enkelt tillfälligt format, eller direkt läsa DFS-avbilder? Förslaget ovan är det
  senare, för att slippa skriva ett filsystem som ska slängas.
- När behövs SMP? Det står i 0.3 men kan flyttas om det försenar testinfrastrukturen.
