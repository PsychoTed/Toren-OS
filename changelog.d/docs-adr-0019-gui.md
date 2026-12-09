### Dokumentation: ADR-0019 och ADR-0020, grafiskt gränssnitt i användarläge
- Nytt beslut ([ADR-0019](docs/adr/0019-gui-i-anvandarlage.md)): inget GUI i kärnan. En kompositör
  (egen process) äger skärmen och all inmatning, program ritar med en verktygslåda i egna buffertar som
  delas utan kopiering, och skrivbordet är vanliga program.
- Kontraktet mellan program och kompositör låst på begreppsnivå: ytor som capabilities, buffertar ur
  programmets egen minnesbudget med bara läsrätt för kompositören, atomisk commit, explicit
  synkronisering, mottryck, fokus bara via användarhandling, ingen injicerad inmatning, skärminspelning
  bara via capability. Krav på kärnan (G1–G8) hänvisar till befintliga krav i ADR-0017 och ADR-0018.
- Regler för externa bidragsgivare och AI. Granskningsfynd för GUI numreras GUI-NNN (CONTRIBUTING.md).
  Färdplanen och GPU-strategin är oförändrade.
- Preciseringar efter extern granskning ([ADR-0020](docs/adr/0020-ytkontraktets-livscykel-och-aterhamtning.md),
  kompletterar ADR-0019): klienten äger pixelvärdena, kompositören geometri, stapling och betrodda
  överlägg (även vid direkt scanout); ingen vanlig Rust-referens till delat minne; `presented`,
  `discarded` och `release` åtskilda, med `release` i alla fall och en bildloop som aldrig väntar på en
  klient; budget per klient för kompositörens resurser; `WOULD_BLOCK` anger väckande händelse;
  övervakaren och visningsdrivrutinen tar tillbaka skärm och inmatning (QEMU-acceptanstest med
  pekarlås); "nollkopiering" preciserat; första verktygslåde-PR:en är en vertikal skiva med en
  testbackend som fördröjer release, kasserar bilder och simulerar att motparten försvinner.
- `docs/adr/README.md`: regel för ADR:er som kompletterar utan att ersätta.
