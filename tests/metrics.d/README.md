# Metric rows per PR

`make metrics-add LABEL="PR #N"` writes the PR's row here as `pr-n.tsv` (same columns as
`tests/metrics.tsv`, no header). One file per PR, so open PRs never conflict over the last line of
the history. `make metrics` and the CI check read `tests/metrics.tsv` plus these files, sorted by
date and PR number. At a release, `python3 -I tests/metrics.py collect` moves them into
`tests/metrics.tsv`. See docs/TESTING.md, "Metric history".
