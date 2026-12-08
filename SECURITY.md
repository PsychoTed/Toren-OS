# Säkerhet

## Status

Disruption OS är ett experimentellt hobbyprojekt i tidigt skede (0.x). **Det ger i dag inga
säkerhetsgarantier.** Allt kör i ring 0 och det finns ingen isolering mellan program. Använd det inte
för något som behöver skyddas.

Vilka garantier systemet *ska* ge, och deras gränser, står i
[docs/SECURITY_MODEL.md](docs/SECURITY_MODEL.md). Hotbilden står i
[docs/THREAT_MODEL.md](docs/THREAT_MODEL.md).

## Versioner som får säkerhetsrättelser

| Version | Stöd |
|---|---|
| 0.x | Bara senaste versionen, i mån av tid |

## Rapportera en sårbarhet

Projektet har ännu inget publikt repo. När det finns kommer sårbarheter att rapporteras privat via
repots funktion för säkerhetsrapporter (t.ex. GitHub Security Advisories), inte som öppna ärenden.
Den här filen uppdateras då med exakt väg.

Ta gärna med: vilken version, hur felet återskapas (helst i QEMU), och vilken invariant i
SECURITY_MODEL.md som bryts.

## Vad vi lovar

- Att svara och bekräfta så snart vi kan (det är ett hobbyprojekt, så det kan ta dagar).
- Att rätta, dokumentera i CHANGELOG.md och nämna den som rapporterade (om hen vill).
- Ingen säkerhetsmarknadsföring: problem beskrivs som de är.
