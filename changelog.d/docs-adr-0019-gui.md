### Dokumentation: ADR-0019, grafiskt gränssnitt i användarläge
- Nytt beslut ([ADR-0019](docs/adr/0019-gui-i-anvandarlage.md)): inget GUI i kärnan. En kompositör
  (egen process) äger skärmen och all inmatning, program ritar med en verktygslåda i egna buffertar som
  delas utan kopiering, och skrivbordet är vanliga program.
- Kontraktet mellan program och kompositör låst på begreppsnivå: ytor som capabilities, buffertar ur
  programmets egen minnesbudget med bara läsrätt för kompositören, atomisk commit, explicit
  synkronisering, mottryck, fokus bara via användarhandling, ingen injicerad inmatning, skärminspelning
  bara via capability. Krav på kärnan (G1–G8) hänvisar till befintliga krav i ADR-0017 och ADR-0018.
- Regler för externa bidragsgivare och AI. Granskningsfynd för GUI numreras GUI-NNN (CONTRIBUTING.md).
  Färdplanen och GPU-strategin är oförändrade.
