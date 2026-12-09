### DOS-035: diagnostik för hängningen i `parked-bios-smp20`
- **Fynd:** `parked-bios-smp20` går ibland i tidsgräns i CI (180 s), alltid efter `pinned_fairness`,
  alltså i `paging_smp` (16 kärnor), sedan ungefär sammanslagningen av #42. Inte återskapad lokalt:
  fem försök, också med hela sviten på två värdkärnor som i CI. Orsaken är inte hittad än, och den
  här ändringen rättar ingenting; den gör att nästa hängning visar var den sitter.
- **Vid tidsgräns** hämtar `tests/run.sh` (via QEMU:s monitor, `tests/qemu_hang.py`) varje kärnas
  RIP strax innan QEMU stoppas och skriver funktionen (med inlinade anropare) per kärna. Testläget
  skriver `TEST: kaslr exception=...` först, så att KASLR-förskjutningen går att räkna ut.
  Kontrollerat lokalt med en hängning som framkallats genom att köra 16 kärnor på en värdkärna.
- **`paging_smp`** skriver trådlistan (namn, läge, kärna, tick) om ingen tråd blivit klar på 20 s,
  och väntar sedan vidare (ramarna får inte frigöras medan en tråd kan använda dem).
- **`ap-alloc-fail`** har också gett sporadiska trippelfel i CI innan kärnan skrivit något
  (seriekonsolen tom). Fallet loggar nu varje avbrott och undantag i QEMU (`-d ...,int`, bara det
  fallet: loggen blir ca 20 MB), och vid fel skrivs undantagskedjan (`check_exception`, `Triple fault`)
  i CI-loggen.
