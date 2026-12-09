### Rättat: en bunden tråd kunde svältas ut
- Schemaläggarens round robin hade **en markör för alla kärnor**. När varje kärna hade en egen
  snurrande tråd satte de andra kärnorna hela tiden markören till sina trådar, och en kärna vars tråd
  låg efter dem i tabellen hittade alltid sin egen tråd igen före en bunden tråd som låg tidigare: den
  bundna tråden fick aldrig köra (sågs i 20 s med 16 kärnor, i det nya testet för DOS-030). Nu har
  varje kärna en egen markör, så kärnan når varje tråd den får köra inom ett varv av sina egna val.
- **Test:** självtest `pinned_fairness` (42 självtester): en bunden tråd per kärna som sover och
  sedan ska köra inom 2 s medan lika många obundna trådar som kärnor snurrar. Underkänns varje gång
  med den gamla schemaläggaren och 16 kärnor (`parked-bios-smp20`), godkänt med den nya.
- Relevant för realtidsmålen i ADR-0018 (RT1, RT5), men ger inga garantier än: prioriteter och
  klasser kommer i 0.5.
