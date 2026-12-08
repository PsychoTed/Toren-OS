# ADR-0004: Capability-baserad säkerhet

- **Status:** Beslutad
- **Typ:** Säkerhetspolicy
- **Datum:** 2026-12-08

## Sammanhang

Användarbaserade rättigheter (Unix, Windows) ger varje program allt användaren kan. Ett kapat program når då allt.

## Beslut

Processer får ingenting som standard. Åtkomst ges som oförfalskbara handtag. Systemanrop tar handtag, inte sökvägar. Kärnan håller rättigheter, delegering och återkallelse. Tjänster håller rikare policy (omfattning, giltighetstid). Se CAPABILITIES.md.

## Alternativ som övervägdes

Unix-rättigheter + MAC (SELinux/AppArmor): påbyggt och svårbegripligt. Behörighetslistor per app (Android): grovkornigt.

## Konsekvenser och accepterade nackdelar

Allt måste designas om kring handtag, även Linux-lagret. Återkallelse kan inte göra läst data oläst.
