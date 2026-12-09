# Kompatibilitet: Linux, Windows, emulatorer

Status: långsiktig plan. Kompatibilitet är ett **separat delsystem** ovanpå det egna API:et. Kärnan
styrs bara av ABI-kraven i [ADR-0017](adr/0017-personligheter-och-abi-forberedelser.md), som egna
program också behöver.

Tre lager (ADR-0017): (1) minimal kärna med capabilities, mappning och IPC, (2) egna program via mlibc
och ett eget Rust `std`-target ovanpå systemanrop och IPC, där omkompilering är det normala, och (3)
oförändrade Linuxprogram via en Linux-personlighet.

```
┌──────────────────────────────────────────┐
│               Program                    │
├─────────────────────┬────────────────────┤
│ Egna program        │ Linuxprogram       │
│ Disruption API      │ Linux ABI-lager    │
├─────────────────────┴────────────────────┤
│           Systemtjänster                 │
├──────────────────────────────────────────┤
│   Capability-baserad mikrokärna          │
├──────────────────────────────────────────┤
│               Hårdvara                   │
└──────────────────────────────────────────┘
```

## Linux-lagret

- Översätter Linux-systemanrop till egna anrop och IPC. **Personlighet per process:** kärnan väljer
  tabell efter processens personlighet och hanterar bara några heta anrop själv (vänta/väcka, minne,
  trådar, avslut). Resten reflekteras till en Linux-runtime **i programmets egen process** (som
  Fuchsias Starnix), och delade tjänster används bara för tillstånd som flera processer delar (pid:ar,
  `/proc`, `fork`, Unix-sockets). Ett IPC-hopp per anrop riskerar att bli dyrt (gVisor, som gör så,
  mätte 2–3× dyrare systemanrop 2019; en illustration, inte en förutsägelse för oss). Den förfiningen
  kommer från utredningen bakom ADR-0017. Vilka anrop som får snabbväg i kärnan avgörs av mätningar.
- **Behovsstyrd:** lagret ingår som standard men är inaktivt i vila. Ingen Linux-runtime eller
  kompatibilitetstjänst körs förrän det första Linuxprogrammet startar, och resurserna kan frigöras när
  det sista avslutas (ADR-0017, krav 8).
- Linux-konstanter och structar tas från crate:n `linux-raw-sys` (Apache-2.0/MIT), aldrig från
  GPL-kod. Statiskt länkade musl-program är det första testmålet.
- **Licenser** (ADR-0017): BSD/MIT/Apache-kod får tas in, med licensen verifierad per komponent och
  version. MPL/CDDL bara som inspiration. Ingen GPL-kod i vår kodbas, men fristående GPL-program,
  verktyg och drivrutins-VM:ar får köras. Tillåtande testsviter (t.ex. gVisors syscall-tester)
  återanvänds.
- **Linuxprogram får inga särskilda privilegier** bara för att de förväntar sig en traditionell
  Linuxmiljö. De får capabilities som alla andra program, och lagret visar dem som en vanlig
  Linuxmiljö (t.ex. en egen rotkatalog som bara innehåller det programmet fått).
- Det lagret måste hantera, och som är svårt: processmodellen och `fork()` (vi har bara `spawn`,
  se MEMORY.md), filrättigheter och UID/GID, signaler, `/proc`, `/dev`, sockets, `ioctl`, `mmap` med
  W^X (program som kräver RWX behöver en synlig capability, se MEMORY.md), futex, trådar, och
  skiftlägeskänsliga filnamn (därför volymer med Linuxpolicy, se DFS.md).

### Milstolpar

1. Ett litet **statiskt länkat** Linuxprogram (t.ex. en "hello world" byggd med musl) kör utan att veta
   att det kör på Disruption OS.
2. BusyBox (statisk) med skal och filverktyg.
3. Dynamiskt länkade program (ld.so, glibc).
4. Program med trådar och nätverk.
5. Grafiska program (Wayland-protokollet mot vårt fönstersystem). Långt bort.

Inte webbläsare, Steam eller grafik först.

## Windows (Wine)

Wine körs ovanpå Linux-lagret när det är moget. Vi behöver inte besegra Windows på tisdag.

## Emulatorer

- Emulatorer med öppen källkod körs sandlådade och kopplas till filtyper, så att en `.rom` öppnas i rätt
  emulator.
- De får capability till ROM-filen, skärm, ljud och handkontroll, inget annat.
- JIT-emulatorer fungerar under W^X via dubbelmappning (se MEMORY.md).

## Öppna frågor

- ~~Ska Linux-lagret ligga i en egen tjänst eller som ett bibliotek i varje program?~~ Besvarad i
  ADR-0017: runtime i processen på den heta vägen, delade tjänster för gemensamt tillstånd.
- Vilken Linux-ABI-version siktar vi på (kärnversion som `uname` rapporterar)?
