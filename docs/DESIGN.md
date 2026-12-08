# Design och färdplan

Version 0.1 är bara en bootbar terminal. Men några beslut är billiga att ta nu och dyra
att ändra senare, så de står här från början.

## Principer

1. **Din data är din.** Användaren håller nyckeln, inte tillverkaren och inte systemet.
2. **Alltid återställbart.** Systemet ska kunna rullas tillbaka till ett känt läge.
3. **Minsta möjliga privilegium.** Ingen kod får mer åtkomst än den uttryckligen fått.
4. **Liten kärna.** Det som inte måste ligga i ring 0 ska inte göra det.

## Säkerhetsmodell: capabilities från start

- Processer får **ingenting** som standard. All åtkomst (filer, nätverk, enheter, andra
  processer) ges som explicita capabilities (oförfalskbara referenser/handtag), inte via
  globala sökvägar och en root-användare. Tänk GrapheneOS/Android-sandlådor, men inbyggt i
  kärnans API i stället för påbyggt.
- Konsekvens för kärnans design: systemanrop tar handtag, inte sökvägar. Det finns inget
  "allsmäktigt" konto; `whoami` = `root` i 0.1 är bara en platshållare.
- Drivrutiner ska på sikt köras i användarläge (mikrokärne-riktning, som Redox/seL4),
  så att en buggig drivrutin inte äger hela maskinen. Det här är skillnaden mot Windows,
  där mycket tredjepartskod (drivrutiner, anti-fusk) kör i ring 0.
- W^X (minne är aldrig både skrivbart och körbart), ASLR och stack-skydd när vi har egna
  sidtabeller.

## Skript i terminalen

- Skalet ska få ett inbäddat skriptspråk för automatisering och felsökning.
- Förslag: **Rhai** (skrivet i Rust, sandlådat som standard: skript kan bara göra det
  värdprogrammet uttryckligen exponerar, vilket passar capability-modellen). Reserv: **Lua**
  (litet, beprövat, lätt att bädda in).
- Inte Python: stort, svårt att sandlåda, kräver mycket av ett OS (filsystem, dynamisk
  laddning, libc) innan det ens startar.

## Lagring: snapshots och kryptering

- Filsystemet ska vara **copy-on-write** (som ZFS/btrfs/bcachefs), så att ögonblicksbilder
  är nästan gratis och systemet alltid kan rullas tillbaka.
- Allt användardata krypteras med en nyckel som härleds från användarens lösenord och en
  **återställningsnyckel på 24 ord** (samma idé som BIP-39 i hårdvaruplånböcker).
- Vid installation tvingas användaren skriva ned/spara återställningsnyckeln (papper eller
  USB) och bekräfta den, innan något krypteras. Ingen tyst automatisk kryptering à la
  BitLocker där nyckeln ligger någon annanstans. En förlorad nyckel är förlorad data, och
  det ska sägas rakt ut.
- Disken ska kunna flyttas till en annan dator och låsas upp med återställningsnyckeln.

## Program och kompatibilitet (långsiktigt)

- **Linux-kompatibilitetslager**: översätt Linux-systemanrop till egna (som FreeBSD:s
  Linuxulator eller WSL1). Ger tillgång till befintliga program utan att bli Linux.
- **Emulatorer** (öppen källkod) som körs sandlådade och kopplas till filtyper, så att en
  `.rom` öppnas direkt i rätt emulator.
- Windows-kompatibilitet via Wine ovanpå Linux-lagret är tänkbart men långt bort.

## Språk och region (i18n)

Bestämt i 0.1.1 så att det inte blir en överraskning senare:

- **Ingen hårdkodad text.** Allt användaren ser går via ett meddelande-ID
  (`kernel/src/i18n.rs`). Makrot kräver en text per språk, så bygget stoppas om en
  översättning saknas.
- **Engelska är källspråk och reservspråk.** Svenska är en översättning bland andra.
- **Översätts aldrig:** kommandonamn, flaggor, filnamn, felkoder och tekniska namn
  (t.ex. `#PF Page fault`). Skript ska fungera likadant oavsett språk, och skript ska
  aldrig tolka översatt utskrift (strukturerad utdata kommer senare).
- **Fyra separata inställningar:** språk, tangentbordslayout, tidszon och format
  (datum, tal). Svenska som språk betyder inte svenskt tangentbord. I dag sätts språk
  och tangentbord via bootraden (`lang=sv keymap=se`). Senare skriver installationen en
  konfigurationsfil.
- **Datum** skrivs i ISO 8601 (`2026-12-08 18:49:00`) tills vi har formatinställningar.
- **Plural och grammatik:** dagens enkla tabell klarar inte "1 fil / 2 filer" på alla
  språk. När kärnan har en heap byter vi till Fluent (projectfluent.org, finns i Rust).
- **UTF-8 överallt.** Konsolen ritar i dag latinska tecken (ASCII + Latin-1).
  Kyrilliska och grekiska är enkelt (större typsnitt). Kinesiska, japanska och koreanska
  kräver dubbelbreda tecken i konsolen. Arabiska och hebreiska (höger-till-vänster och
  formning av tecken) är ett stort jobb och hör hemma i ett grafiskt gränssnitt med en
  riktig textformare (t.ex. rustybuzz).
- **Filnamn:** bevara skiftläge, jämför skiftlägesokänsligt med Unicodes standardregler
  (oberoende av språk, så turkiskans i/İ inte ger olika resultat på olika maskiner), och
  normalisera till NFC när filer skapas. Annars kan "å" lagras på två sätt och ge två
  filer som ser identiska ut.

## Arkitekturer

- x86_64 först (QEMU), sedan aarch64 (QEMU `virt`), sedan Raspberry Pi 5.
- Allt CPU-specifikt bakom `kernel/src/arch/`. Ny arkitektur = ny mapp med samma funktioner.

## Färdplan (grov ordning)

1. ✅ 0.1: boot, konsol, tangentbord, skal, felskärm
1. ✅ 0.1.1: flerspråkigt gränssnitt (en, sv), språk och tangentbord som separata inställningar
2. ✅ 0.2: buddy-allokator, egna sidtabeller med W^X, KASLR, skyddssidor, heap, JIT-minne,
   avbrott (APIC, timer, tangentbord). Se `docs/MEMORY.md`
3. Flera kärnor, slab-cachar, återta bootladdarens minne (se ARCHITECTURE.md avsnitt 5)
4. Egna sidtabeller, W^X, användarläge (ring 3), första systemanropen (capability-baserade)
5. Processer och schemaläggare
6. Lagring: virtio-blk, sedan copy-on-write-filsystem med snapshots och kryptering
7. Skriptspråk (Rhai) i skalet
8. aarch64 i QEMU, sedan Raspberry Pi 5
9. Nätverk, Linux-kompatibilitetslager, emulatorer
