# ADR-0016: Konsolens färgschema är fastställt

- **Status:** Beslutad
- **Typ:** Implementation
- **Datum:** 2026-12-08

## Sammanhang

Konsolen har haft samma mörka färgschema sedan v0.1. Systemets ägare vill behålla det som
standard. Utan ett nedskrivet beslut är risken att schemat ändras i förbigående, till exempel när
konsolen flyttar till användarläge (0.5) eller när GUI:t får teman (0.12).

## Beslut

Standardpaletten för konsolen är:

| Roll | RGB | ANSI (serieport) | Används till |
|---|---|---|---|
| Bakgrund | `#10141C` | – | Hela skärmen |
| Normal | `#C8CCD4` | `0` | Vanlig text |
| Ljus | `#FFFFFF` | `1;97` | Rubriker, versionsnummer, markör |
| Dämpad | `#6B7280` | `90` | Förklaringar, tips |
| Grön | `#5FD38D` | `92` | Prompten, OK |
| Cyan | `#56C8E8` | `96` | Logotyp, kommandonamn |
| Gul | `#F2C14E` | `93` | Mottot, varningar |
| Röd | `#FF6B6B` | `91` | Fel, kärnpanik |

Källan är `kernel/src/console.rs` (`Color::rgb`, `Color::ansi`, `BACKGROUND`). Värdena ändras bara
genom en ny ADR som ersätter den här. Används samma roller i senare konsoler eller terminaler i
användarläge och i GUI:ts standardtema, så ska de ha samma värden.

## Alternativ som övervägdes

- Fri palett som justeras efter behov: valdes bort, eftersom det leder till omärkliga ändringar.
- Tema som kan väljas redan nu: för tidigt. Teman hör till GUI-arbetet ([GUI.md](../GUI.md)). Det
  här schemat blir då standardtemat, inte ett alternativ bland andra.

## Konsekvenser och accepterade nackdelar

- Kontrasten är inte provad mot WCAG. Dämpad text (`#6B7280` mot `#10141C`) är den svagaste och
  kan behöva en ny ADR om den visar sig svårläst.
- ANSI-koderna på serieporten följer terminalens egen palett, så färgerna där är närmevärden.
