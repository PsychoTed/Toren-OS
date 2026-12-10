### DFS: filer (steg 7b)
- **Format v0.3:** filer ovanpå trädet. Huvudpost `(0, 0, 0)` med nästa objektnummer, inod
  `(obj, 1, 0)` (typ, styckstorlek, länkar, storlek, tider) och innehåll i stycken
  `(obj, 2, pos)`. Beskrivet i DFS_FORMAT.md "Filer".
- `dfs::fs::Fs`: skapa fil, läsa, skriva, korta av, ta bort objekt, `stat`. Styckstorlek per fil
  4–128 KiB (standard 128 KiB), som `recordsize` i ZFS. Hål och stycken med bara nollor lagras
  inte, små stycken ligger i lövet. Tiden sätts av anroparen (`set_time`), ingen klocka i
  biblioteket.
- `Tree::range_keys`: nycklar i ett intervall utan att läsa datablock (borttagning och avkortning
  läser inte filens data).
- Tester i `tests/fs.rs` (modell, strömavbrott vid varje anrop, manipulerade inoder, byte-layout)
  och fuzzmålet `fs_ops`. Skrivförstärkning för en fil på 16 MiB: sekventiellt 1,03x, slumpade
  4 KiB-skrivningar 31x med 128 KiB-stycken och 4,8x med 4 KiB-stycken.
