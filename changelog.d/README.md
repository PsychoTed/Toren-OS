# changelog.d: ändringsloggens fragment

Varje PR lägger sin post i ändringsloggen som **en egen fil här**, i stället för att redigera
"Unreleased" i `CHANGELOG.md`. Två PR:er som körs parallellt (t.ex. kärnan och DFS) rör då aldrig
samma rader och krockar inte vid sammanslagning.

## Regler

- **En fil per PR** (fler går bra om PR:en gör flera oberoende saker). Filnamn med gemener, siffror,
  punkt och bindestreck, gärna med spåret först: `kernel-dos-031.md`, `dfs-step6-fuzz.md`,
  `docs-adr-0019.md`, `ci-changelog-fragment.md`. Namnet syns aldrig i loggen, det ska bara vara unikt.
- **Innehåll:** exakt det som annars hade stått under "Unreleased": en rubrik `### ...` på första raden
  (med prefix som `DFS:` eller `Granskningsfynd DOS-NNN` som tidigare), sedan punkterna. Inga rubriker
  på nivå `#` eller `##`.
- **Ändras posten i samma PR**, ändra filen. Ändras den i en senare PR (före release), ändra samma fil.
- **`CHANGELOG.md` redigeras inte** under "Unreleased" av vanliga PR:er. Den ändras bara vid en release.
- `tools/changelog.sh check` (eller `make changelog-check`) kontrollerar formatet; CI kör samma
  kontroll och kräver ett nytt fragment när en PR ändrar `kernel/` eller `dfs/`. En PR som verkligen
  inte behöver någon post (t.ex. bara en kommentar) får etiketten `ingen-changelog`.

## Release

```sh
tools/changelog.sh preview             # visa hur "Unreleased" ser ut just nu
tools/changelog.sh release 0.4         # eller: make changelog-release VERSION=0.4
```

`release` lägger fragmenten (nyast först, efter när de checkades in) under en ny rubrik
`## [0.4] – <dagens datum>`, följda av det som redan stod under "Unreleased", tömmer "Unreleased" och
tar bort fragmenten med `git rm`. Skriv sedan sammanfattningen under versionsrubriken, granska och
checka in.
