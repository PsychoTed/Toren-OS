### DFS: nycklar och datavärden i trädet (steg 7a)
- **Format v0.2:** trädets nyckel är 17 byte (objekt, sort, position) i stället för `u64`, så att
  filer och kataloger kan lägga allt som hör till ett objekt intill varandra. Ett löv får en byte
  som säger om värdet ligger i lövet (högst 1 024 byte) eller i egna datablock (högst 128 KiB,
  en kopia), via en blockpekare. Underversionen ökas till 2; v0.1-pooler går inte att läsa
  (huvudversion 0 lovar ingen kompatibilitet).
- `Tree::insert_data`: datavärden hålls i minnet och skrivs vid bekräftelsen, före lövet, en
  gång per transaktion. Ersatta och borttagna värdens block frigörs med fördröjningen. Vid
  montering räknas datablocken som använda utan att läsas; de verifieras vid läsning och
  skrubbning (`ScrubReport::data`). Pekare till datablock kontrolleras när lövet läses.
- `Tree::range` (intervallsökning som bara läser berörda delträd), `Key`, `Prev` (tidigare
  värde), `TreeStats::data_written` och `TreeError::InvalidDataPointer`.
- Tester i `tests/data.rs` (modell, strömavbrott vid varje anrop, skadade och manipulerade
  datablock, byte-layout) och fuzzmålen utökade med datavärden och intervall. Skrivförstärkning
  för data om 128 KiB: 1,18x med ett värde per transaktion, 1,005x med 64.
- Skrivförstärkningsbudgeten i `tests/tree.rs` höjs för 100 och 1 000 ändringar per transaktion
  (107 000 → 108 000 och 23 000 → 25 000 tusendelar) efter beslut: den större nyckeln ger 84 i
  stället för 74 byte per testpost i lövet. Uppmätt 107,6x och 24,6x (tidigare 102x och 22x).
