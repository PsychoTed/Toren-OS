# ADR-0014: User, Administrator och System Owner

- **Status:** Beslutad
- **Typ:** Grundprincip
- **Datum:** 2026-12-08

## Sammanhang

Utan root måste någon ändå äga förtroenderoten. Annars blir projektet själv den nya makthavaren.

## Beslut

Tre nivåer (IDENTITY.md). System Owner äger nycklar och policy, kan installera eget bygge och stänga av verifiering (synligt). Ägande ger inga körrättigheter: program får aldrig ägarens makt för att ägaren är inloggad.

## Alternativ som övervägdes

Root (allsmäktigt konto), tillverkarkontroll (låst som iOS).

## Konsekvenser och accepterade nackdelar

Säker väg och ägardialoger måste byggas. Svårare att bevisa ägarskap utan TPM.
