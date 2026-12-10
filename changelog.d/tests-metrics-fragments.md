### Tests: metric history as one file per PR (tests/metrics.d/)
- `make metrics-add` appended to the last line of `tests/metrics.tsv`, so two open PRs that changed
  the kernel always conflicted there (#46 and #49). Now each PR's row goes to a file of its own,
  `tests/metrics.d/<label>.tsv`, and running it again replaces the row.
- `make metrics` and the CI check read `tests/metrics.tsv` followed by the files, sorted by date and
  PR number. `tests/metrics.py collect` moves them into `tests/metrics.tsv` at a release.
