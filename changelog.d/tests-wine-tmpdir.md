### Wine's test works where `TMPDIR` is set

- `tests/wine_files.py` starts Ubuntu's Wine without `TMPDIR`: Wine 9.0 crashes when it is set, and the test's disk was never made.
