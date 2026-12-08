# Boot, uppdateringar och återställning

Status: design (planerat till v0.9). I dag (v0.2) startar Limine kärnan utan någon verifiering.
Signaturformatet står i [CRYPTO.md](CRYPTO.md), garantierna i [SECURITY_MODEL.md](SECURITY_MODEL.md).

## Kedjan

```
Firmware (UEFI/BIOS eller Pi 5:s EEPROM)  ← utanför vår kontroll
   │  verifierar (om Secure Boot är på) med firmwarens nycklar (RSA-2048)
   ▼
Limine (signerad med ägarens nyckel)
   │  verifierar kärnans hash (BLAKE2B i limine.conf, konfigurationen inbäddad i den signerade binären)
   ▼
Kärnan (signerad: SLH-DSA-SHA2-256s + ML-DSA-87)
   │  verifierar systemvolymens rothash (signerad likadant)
   ▼
Systemvolym, skrivskyddad, Merkle-träd av SHA-384 (som dm-verity)
   ▼
Tjänster och program
```

## Verifierad systemvolym

- Systemvolymen är skrivskyddad. Varje block verifieras mot ett Merkle-träd vid läsning. En ändrad bit
  ger läsfel, inte tyst körning av ändrad kod.
- **Vad det ger:** skadlig kod kan inte ligga kvar *i systemvolymen* efter omstart.
- **Vad det inte ger:** skydd mot skadlig kod i skrivbar användardata, konfiguration och autostart, eller
  i firmware (se SECURITY_MODEL.md). Därför ska autostart och konfiguration vara få, synliga och
  capability-styrda.

## A/B-uppdateringar

- Två platser för systemet (A och B). En uppdatering skrivs till den inaktiva platsen och verifieras
  innan den markeras som nästa.
- Startar den nya platsen inte korrekt tre gånger går systemet automatiskt tillbaka till den gamla.
- "Startar korrekt" = kärnan och de kritiska tjänsterna rapporterar friska inom en tidsgräns. Exakt
  definition är en öppen fråga.
- Stegvis utrullning: uppdateringskällan kan släppa en version till en liten andel först (lärdom från
  CrowdStrike 2024).

## Versioner: installerad, bekräftad och lägsta tillåtna

Automatisk återgång (A/B) och anti-rollback får inte motverka varandra. Därför finns tre olika
versionsbegrepp, och det är definierat exakt när vart och ett flyttas fram.

| Begrepp | Vad | Var det lagras |
|---|---|---|
| **Installerad version** (per plats A/B) | Det som ligger på platsen | I platsens signerade manifest |
| **Bekräftad version** (G) | Den plats som senast startat och rapporterat frisk | Bootstatus på disk |
| **Lägsta säkerhetsversion** (M) | Den lägsta *säkerhetsversion* som får starta. Anti-rollback-golvet | TPM NV-räknare där det finns, annars på disk (svagare) |

Varje utgåva har två nummer i sitt signerade manifest: **utgåveversion** (0.9, 0.10, ...) och
**säkerhetsversion** (SV, ett heltal). SV höjs bara när en utgåva rättar ett säkerhetsfel som gör
äldre versioner farliga att starta. De flesta utgåvor höjer inte SV.

**När varje värde flyttas fram:**

1. **Installation:** uppdateringen skrivs till den inaktiva platsen och verifieras. Den installeras bara
   om dess SV ≥ M. Den markeras som "försök nästa" med tre försök. G och M ändras inte.
2. **Start:** laddaren startar platsen som ska försökas och räknar ned försöken. Tar de slut går den
   tillbaka till platsen med G. Det är alltid tillåtet, eftersom invarianten nedan garanterar att G:s SV ≥ M.
3. **Bekräftelse:** när kärnan och de kritiska tjänsterna rapporterat friska blir den nya platsen G.
   M ändras fortfarande inte.
4. **Höjning av M** sker först efter bekräftelsen, och bara om den nya utgåvan har högre SV. Ordningen
   är: bekräfta den nya platsen → uppdatera återställningsavbilden om dess SV är för låg → höj M →
   markera den gamla platsen som ej startbar om dess SV < M.

**Invarianter:** M ≤ SV(G) och M ≤ SV(återställningsavbilden), alltid. Det finns därför alltid minst
en startbar version, och återgång bryter aldrig anti-rollback.

**Konsekvens att acceptera:** efter en utgåva som höjer SV finns ingen återgång till versionen före.
Det är meningen: den versionen hade ett säkerhetsfel.

## Anti-rollback, lagring

- M lagras i TPM NV-minne där det finns, annars på den krypterade volymen (svagare: en angripare som
  återställer hela disken återställer också räknaren).
- Lärdom från BlackLotus: gamla men fortfarande signerade versioner med kända fel måste kunna stoppas.
- Pi 5 har ingen TPM. Där finns anti-rollback i Raspberry Pis egen EEPROM-kedja, men inte för vår del.

## Ägarens nycklar (princip 5)

- **System Owner** (se [IDENTITY.md](IDENTITY.md)) väljer förtroenderot:
  1. projektets officiella nycklar,
  2. egna nycklar (eget systembygge), eller
  3. båda.
- På x86 skrivs ägarens nyckel in i UEFI Secure Boot (db) i stället för, eller utöver, Microsofts.
  Som GrapheneOS på Pixel: låst, men med *din* nyckel.
- **Ägaren kan stänga av verifieringen helt.** Då visar systemet det tydligt vid varje start och i
  `security`, och nyckeln för automatisk upplåsning via TPM släpps inte (som en olåst bootloader på
  Android). Systemet ska inte kunna låsa ute sin ägare.

## Mätt boot (x86 med TPM 2.0)

- Varje steg mäts in i TPM:ens PCR-register. Den valfria TPM-inpackningen av huvudnyckeln (se
  CRYPTO.md) släpps bara om mätningarna stämmer.
- Ändrade boot-komponenter → disken låses inte upp automatiskt, återställningsnyckeln eller lösenordet
  krävs.
- **Begränsning:** om mätkedjans rot (firmwarens tidigaste del) är komprometterad kan mätningarna
  förfalskas. Mätt boot upptäcker en del angrepp, den förhindrar inga.

## Raspberry Pi 5

- Pi 5:s secure boot använder en RSA-2048-nyckel vars hash bränns in i OTP-minne och verifierar
  bootloader och kärnbild. **Bränningen går inte att ångra.** Installationen ska varna tydligt och kräva
  bekräftelse innan något bränns.
- Ingen TPM, så ingen mätt boot och svagare anti-rollback.
- Vår kedja verifierar allt efter Pi:ns bootloader med vårt eget format.

## Återställningsläge

- En separat, skrivskyddad och verifierad återställningsavbild (egen plats på disken eller USB).
- Kan: rulla tillbaka till en ögonblicksbild, byta tillbaka A/B, låsa upp med återställningsnyckeln,
  köra `dfs-recovery`, byta ägarnycklar (kräver ägarens bekräftelse).
- Kan inte: reparera firmware.

## Öppna frågor

- Exakt kriterium för "lyckad start" i A/B (bestämmer när en plats blir G).
- Limine behålls tills ett konkret behov av att ersätta den uppstår (t.ex. om signaturverifiering i
  första steget visar sig nödvändig, eftersom Limine i dag bara verifierar hash).
- Uppdateringsformat: eget manifest eller TUF (The Update Framework)? TUF hanterar nyckelrotation och
  frysattacker och är värt att utvärdera.
