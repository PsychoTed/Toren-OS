# Identitet och ägarskap

Status: design. Hur rättigheter ges står i [CAPABILITIES.md](CAPABILITIES.md). Beslut:
[ADR-0014](adr/0014-agarskap.md).

## Tre nivåer i stället för root

| Nivå | Vad | Hur |
|---|---|---|
| **User** | Vanlig användare och dagligt arbete | Egen huvudnyckel, egna volymer, program får bara de capabilities användaren ger dem |
| **Administrator** | Tillfälliga, specifika administrativa åtgärder (installera program, lägga till användare, ändra nätverk) | Ges som tidsbegränsade capabilities för en viss åtgärd, efter bekräftelse via den **säkra vägen** |
| **System Owner** | Äger systemets förtroenderot och säkerhetspolicy: signeringsnycklar, uppdateringskällor, egna systembyggen, om verifierad boot är på | Inte ett konto man loggar in som. En ägaridentitet som bekräftas via säker systemdialog eller återställningsläget |

**Ägande och körrättigheter är två olika saker.** Att ägaren är inloggad ger inga program ägarens makt.
Ett vanligt program kan aldrig få System Owner-capabilities, bara *be* om en åtgärd som ägaren
bekräftar via den säkra vägen.

Princip 5 kräver att ägaren verkligen äger: hen kan byta nycklar, installera eget bygge och stänga av
verifiering (se [BOOT.md](BOOT.md)). Annars har vi bara ersatt root med en annan makthavare, t.ex.
projektet självt.

## Säker väg

En tangentkombination som bara systemet kan fånga (som Ctrl+Alt+Del i Windows NT). Lösenords- och
bekräftelsedialoger för Administrator och System Owner visas bara där, så att ett program inte kan visa
en falsk dialog.

## Identiteter

| Objekt | Identitet | Kommentar |
|---|---|---|
| Installation | Lokalt genererad slumpad identitet | **Skickas aldrig automatiskt till externa tjänster.** Får inte bli ett spårningsverktyg |
| Användare | Internt, permanent ID (slumpat) | Användarnamnet är bara en etikett och kan bytas utan att rättigheter byggs om |
| Program | Paketidentitet + verifierad utgivare (utgivarens publika nyckel) | Behörigheter följer med uppdateringar från samma utgivare. En annan utgivare med samma programnamn ärver ingenting |
| Process | Temporärt process-ID | Återanvänds inte under en körning |
| Volym | Permanent volym-UUID | Ingår i krypteringens AAD (se DFS.md) |
| Systemtjänst | Definierad tjänsteidentitet, del av den signerade systemvolymen | |
| Enhet | Hårdvaruidentitet + lokal tilldelning | Hårdvaru-ID:n (serienummer) visas inte för program utan capability |
| Capability | Oförfalskbart handtag i kärnan | Se CAPABILITIES.md |

## Öppna frågor

- Hur bevisar man att man är System Owner på en maskin utan TPM (Pi 5)? Förslag: ägarlösenord +
  återställningsnyckel som reserv.
- Flera ägare (familjedator)? Förslag: en ägare, flera administratörer.
- Ska användar-ID:n vara globalt unika (för att flytta en hemvolym mellan maskiner)?
