### DFS: fuzzning (steg 6)
- `dfs/fuzz/`: fem cargo-fuzz-mål (format, trädnod, operationer mot modell, skadade avbilder,
  manipulerade träd med giltiga checksummor). Eget paket med egen låsfil; biblioteket kräver
  fortfarande bara stabil Rust. Beskrivet i TESTING.md.
- CI-jobbet `fuzz`: sparade regressionsindata och 60 sekunder per mål (nightly fastlåst till ett
  datum, cargo-fuzz 0.13.2).
- **DFS-007 (hittat av fuzzningen):** en barnpekare med nivå 255 i en inre nod gav
  `attempt to add with overflow` i nodavkodaren (panik i debug-bygge, omslag i release). Nu
  `checked_add`, och noden räknas som trasig. Regressionstest i `tests/tree.rs` (skriver en sådan
  nod med giltiga checksummor och kräver återgång utan panik) och indata i
  `dfs/fuzz/regressions/node_decode/`.
