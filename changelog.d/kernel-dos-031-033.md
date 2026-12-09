### Granskningsfynd DOS-031–033
- **DOS-031:** `mem_map` läste kvoten (64 MiB) före mappningen och tog rymdens lås en gång per sida.
  Två samtidiga anrop kunde båda klara kvoten och tillsammans gå över den, och en återställning
  efter fel avmappade med `unmap` på adresserna, vilket kunde ta bort en sida som en annan tråd
  hunnit mappa där. Nu `AddressSpace::map_new`: sidorna allokeras och nollställs före låset, och
  kvoten, alla mappningar och återställningen görs under ett grepp om låset; återställningen tar
  exakt de sidor anropet mappade. Felkoderna är oförändrade.
- **DOS-032:** en misslyckad tillväxt av heapen lämnade de sidor som hann mappas kvar, så nästa
  försök krockade (`AlreadyMapped`) och heapen kunde aldrig växa igen. Nu är tillväxten allt eller
  inget: de mappade sidorna tas bort (med shootdown) och lämnas tillbaka.
- **DOS-033:** `debug_write` allokerade bufferten med `vec!`, som stoppar kärnan vid minnesbrist.
  Nu fallibelt, med `NO_MEMORY`. Genomgången av övriga systemanrop hittade samma sak i
  `thread_create`: trådens closure lades i `Box::new` (två gånger). Nu `mm::try_box` och
  `SpawnError::NoMemory`, och closuren allokeras före stacken så att ett fel inte tar en stackplats.
  `mem_map` (DOS-031) allokerar redan fallibelt; övriga anrop allokerar inte.
- **Test (47 självtester med `pinned_fairness`):** `map_new` (intervall, kvot, krock mitt i: egna sidor bort, den andras
  kvar), `map_new_smp` (20 omgångar där minst 4 trådar på olika kärnor mappar samtidigt mot en kvot
  som räcker till exakt tre, och samma intervall från alla där exakt en vinner; sedan en tråd vars
  `map_new` alltid misslyckas på sista sidan mot en tråd som gör `unmap` + `map` på samma adress),
  `heap_grow_fault` (felinjektion efter 2 sidor: slutet oförändrat, sidorna omappade och tillbaka,
  nästa försök växer), `spawn_oom` och `debug_write_oom` (injicerat allokeringsfel ger fel, inte
  stopp, och nästa försök lyckas). Kontrollerat mot den gamla koden: `map_new_smp` underkänns med
  4 kärnor (kvoten: 4 vinnare, 64 sidor mot gränsen 56; återställningen: den andra trådens sida
  försvann), `heap_grow_fault` underkänns, och `debug_write_oom` stoppar kärnan (panik i `alloc`).
- **Felinjektion i heapen** för självtester: `fail_next_grow_after` och `fail_next_alloc(storlek,
  kärna)`. Av som standard; kostar en atomisk läsning per allokering.
