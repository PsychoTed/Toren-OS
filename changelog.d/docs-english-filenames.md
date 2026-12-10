### Docs: English filenames
- All ADR files in `docs/adr/` and the changelog fragments in `changelog.d/` renamed from Swedish to
  English (`git mv`, history kept); every link in docs, the ADR index and code comments updated.
- `tools/changelog.sh`, the `changelog` CI workflow and the Makefile now look for `## [Unreleased]`,
  matching the translated `CHANGELOG.md` (with "Ej släppt" gone, `release` failed).
- `THIRD_PARTY_NOTICES.md`: removed a stray sentence left from the translation.
