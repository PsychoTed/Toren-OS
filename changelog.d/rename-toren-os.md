### Renamed to Toren OS, English by default
- The project is now called **Toren OS** (formerly Disruption OS). Changed everywhere outside released
  history: `OS_NAME`, the prompt (`toren:/>`), the ASCII banner, `readme.txt`, crate descriptions,
  `limine.conf`, the ISO name (`build/toren-x86_64.iso`, CI artifact `toren-os-iso-<sha>`; release ISOs
  are named `toren-os-<ver>-x86_64.iso`), `SECURITY.md`, `THIRD_PARTY_NOTICES.md` and the assembly
  symbols (`disruption_*` → `toren_*`). Released `CHANGELOG.md` entries keep the old name.
- **English is the default language.** The default boot entry is now "Toren OS" with
  `lang=en keymap=us`; Swedish is an optional locale through the entry "Toren OS (svenska)"
  (`lang=sv keymap=se`) or `lang sv`. The kernel's message table already had English for every message.
- New motto: "Impossible is just another problem to be solved." (Swedish: "Omöjligt är bara ännu ett
  problem att lösa.")
- Panic, `expect` and `must_use` texts in the kernel, the test scripts' output (`tests/`), `make` help,
  `tools/changelog.sh`, CI step names and all changelog fragments are now in English. Test verdicts are
  `OK` / `FAIL` / `TIMEOUT`; `tests/metrics.tsv` columns `date`/`label` (rows unchanged). No test was
  removed or loosened; the heap self-test compares "Toren OS" instead of "Disruption OS".
- The CI label that skips the fragment requirement is now **`no-changelog`** (was `ingen-changelog`).
- New screenshot `docs/screenshot.png`. Kernel size unchanged (292 KiB).
