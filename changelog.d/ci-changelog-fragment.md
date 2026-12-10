### Workflow: the changelog as fragments (changelog.d/)
- "Unreleased" in `CHANGELOG.md` conflicted on almost every merge when the kernel and TFS had PRs
  open at the same time. Now each PR puts its entry in a file of its own in `changelog.d/` (rules in
  `changelog.d/README.md`), and `tools/changelog.sh release VER` collects them at a release.
- `CONTRIBUTING.md` rule 0: the changelog changes through a fragment in the same commit as the code.
- CI (`.github/workflows/changelog.yml`): checks the fragments' format and requires a new fragment in
  PRs that change `kernel/` or `tfs/` (exception with the label `no-changelog`).
  `make changelog-check`, `make changelog-preview` and `make changelog-release VERSION=...` locally.
- Existing entries under "Unreleased" stay there and go along at the next release.
