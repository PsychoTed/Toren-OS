# changelog.d: changelog fragments

Each PR puts its changelog entry in **a file of its own here**, instead of editing "Unreleased" in
`CHANGELOG.md`. Two PRs running in parallel (e.g. the kernel and TFS) then never touch the same lines
and don't conflict when merged.

## Rules

- **One file per PR** (more is fine if the PR does several independent things). File names in lower
  case letters, digits, dots and hyphens, preferably with the track first: `kernel-dos-031.md`,
  `tfs-step6-fuzz.md`, `docs-adr-0019.md`, `ci-changelog-fragment.md`. The name never shows in the log,
  it only has to be unique.
- **Content:** exactly what would otherwise have been under "Unreleased": a heading `### ...` on the
  first line (with a prefix such as `TFS:` or `Review findings DOS-NNN` as before), then the bullets.
  No headings at level `#` or `##`.
- **If the entry changes in the same PR**, change the file. If it changes in a later PR (before a
  release), change the same file.
- **`CHANGELOG.md` is not edited** under "Unreleased" by ordinary PRs. It only changes at a release.
- `tools/changelog.sh check` (or `make changelog-check`) checks the format; CI runs the same check and
  requires a new fragment when a PR changes `kernel/` or `tfs/`. A PR that really needs no entry
  (e.g. only a comment) gets the label `no-changelog`.

## Release

```sh
tools/changelog.sh preview             # show what "Unreleased" looks like right now
tools/changelog.sh release 0.4         # or: make changelog-release VERSION=0.4
```

`release` puts the fragments (newest first, by when they were committed) under a new heading
`## [0.4] – <today's date>`, followed by what was already under "Unreleased", empties "Unreleased" and
removes the fragments with `git rm`. For a real release use `make release-prepare VERSION=0.5`, which also sets the system's
version ([docs/RELEASE.md](../docs/RELEASE.md)). Then write the summary under the version heading, review and
commit.
