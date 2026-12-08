# Kompatibilitet: Linux, Windows, emulatorer

Status: långsiktig plan. Inget av detta ska styra kärnans konstruktion. Kompatibilitet är ett **separat
delsystem** ovanpå det egna API:et.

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

- Översätter Linux-systemanrop till egna anrop och IPC, som FreeBSD:s Linuxulator eller WSL1.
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

- Ska Linux-lagret ligga i en egen tjänst (en process per Linuxprogram plus en delad tjänst) eller som
  ett bibliotek i varje program? Det första ger bättre isolering, det andra bättre prestanda.
- Vilken Linux-ABI-version siktar vi på (kärnversion som `uname` rapporterar)?
