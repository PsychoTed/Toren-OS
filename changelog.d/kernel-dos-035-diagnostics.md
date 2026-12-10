### DOS-035: `parked-bios-smp20` i tidsgräns i CI
- **Fynd:** `parked-bios-smp20` går ibland i tidsgräns i CI (180 s), sedan ungefär sammanslagningen
  av #42.
- **Orsak:** ingen hängning. Registerdumpen vid tidsgränsen (nedan) visade en kärna i `tlb_shootdown`
  och fyra som väntade på stacklåset, resten lediga; en verklig låsning hade stoppats av
  shootdownens tidsgräns på 2 s (DOS-024). Gröna körningar i CI tog redan 125–179 s av 180: fallet
  var helt enkelt för långsamt på CI:s maskin. Lokalt, med fallet på två värdkärnor, tog
  `spawn_smp`, `map_new_smp` och `thread_exit_race` 21–25 s var. Kostnaden var TLB-shootdowns:
  varje kärnstack (4 sidor) frigjordes med en shootdown per sida, och varje shootdown väntar på alla
  16 kärnor, med stacklåset taget.
- **Rättning:** `paging::unmap_range` tar bort ett område med en shootdown (högst 64 sidor åt
  gången) och lämnar sidorna först när alla kärnor bekräftat; `mm::stack` använder den. Fallet tar
  lokalt 51 s i stället för 111–114 s (två värdkärnor, samma test, samma kontroller). Inga tester
  är ändrade eller lättade, och tidsgränsen är densamma.
- **Tid per självtest** skrivs i testläget (`ms=`), så att ett fall som närmar sig gränsen syns.
- **Vid tidsgräns** hämtar `tests/run.sh` (via QEMU:s monitor, `tests/qemu_hang.py`) varje kärnas
  RIP 30 s innan QEMU stoppas och skriver funktionen (med inlinade anropare) per kärna. Testläget
  skriver `TEST: kaslr exception=...` först, så att KASLR-förskjutningen går att räkna ut.
  Kontrollerat lokalt med en hängning som framkallats genom att köra 16 kärnor på en värdkärna.
- **`paging_smp`** skriver trådlistan (namn, läge, kärna, tick) om ingen tråd blivit klar på 20 s,
  och väntar sedan vidare (ramarna får inte frigöras medan en tråd kan använda dem).
- **`ap-alloc-fail`** har också gett sporadiska trippelfel i CI innan kärnan skrivit något
  (seriekonsolen tom). Fallet loggar nu varje avbrott och undantag i QEMU (`-d ...,int`, bara det
  fallet: loggen blir ca 20 MB), och vid fel skrivs undantagskedjan (`check_exception`, `Triple fault`)
  i CI-loggen.
