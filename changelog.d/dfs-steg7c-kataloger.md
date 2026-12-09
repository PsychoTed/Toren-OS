### DFS: kataloger (steg 7c)
- **Format v0.4:** kataloger ovanpå trädet. Posterna ligger i hinkar `(dir, 3, hash)` där hash är
  de första 8 byte av SHA-384 över namnet, föräldern i `(dir, 4, 0)`, och huvudposten får fältet
  `name_policy` (0 = namn jämförs byte för byte). Rotkatalogen skapas med filsystemet. Beskrivet
  i DFS_FORMAT.md "Kataloger".
- `dfs::fs::Fs`: `mkdir`, `create_at`, `link`, `unlink`, `rmdir`, `rename` (ersätter som
  `rename(2)`), `lookup`, `read_dir`, `parent` och `resolve`. Varje operation kontrollerar allt
  innan något ändras. `remove_object` tar bara bort objekt utan namn.
- Tester i `tests/dirs.rs` (modell, strömavbrott vid varje anrop, förfalskade poster, byte-layout)
  och fuzzmålet `dir_ops` med godtyckliga namn och sökvägar.
