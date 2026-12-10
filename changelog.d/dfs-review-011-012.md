### DFS: granskningsfynd DFS-011 och DFS-012
- **DFS-011 (uppföljning av DFS-009):** när samma ogiltiga pekare fanns i flera överblock
  avvisades den första gången, men vid cacheträffen lades dess block ändå in bland de nåbara
  blocken. Låg blocket utanför dataområdet stoppade allokatorn monteringen, trots att ett äldre
  helt träd hittats. Nu sparas om noden lästs och godkänts, och bara då räknas blocken.
- **DFS-012 (uppföljning av DFS-010):** skrubbningen räknade en kopia som lagad när skrivningen
  lyckats, utan flush. Ett avbrott direkt efter rapporten kunde lämna reservkopian trasig (Johns
  test med `CrashDevice`). Nu räknas en lagning först efter en lyckad flush: skrubbningen flushar
  innan den rapporterar och ger fel om flushen misslyckas, monteringen flushar sina lagningar,
  och lagningar vid vanliga läsningar räknas efter nästa bekräftelse. `TreeStats::repaired`
  betyder därmed beständigt lagade kopior.
