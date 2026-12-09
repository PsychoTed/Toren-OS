### Arbetsflöde: ändringsloggen som fragment (changelog.d/)
- "Ej släppt" i `CHANGELOG.md` krockade vid nästan varje sammanslagning när kärnan och DFS hade PR:er
  öppna samtidigt. Nu lägger varje PR sin post som en egen fil i `changelog.d/` (regler i
  `changelog.d/README.md`), och `tools/changelog.sh release VER` samlar in dem vid en release.
- `CONTRIBUTING.md` regel 0: ändringsloggen ändras via ett fragment i samma commit som koden.
- CI (`.github/workflows/changelog.yml`): kontrollerar fragmentens format och kräver ett nytt
  fragment i PR:er som ändrar `kernel/` eller `dfs/` (undantag med etiketten `ingen-changelog`).
  `make changelog-check`, `make changelog-preview` och `make changelog-release VERSION=...` lokalt.
- Befintliga poster under "Ej släppt" ligger kvar där och följer med vid nästa release.
