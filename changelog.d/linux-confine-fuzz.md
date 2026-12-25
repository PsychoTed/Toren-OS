### Linux: randomized test of the confined-process boundary

- Added host-side tests that drive the shared service from several confined clients at once, with
  holds dropped and taken again between and during calls, and assert that none reaches the browser's
  private memory or files and that a released hold cannot be used or retaken (ADR-0063). The random
  test records a failing case under `proptest-regressions/` so it can be replayed, and `PROPTEST_CASES`
  scales it from the short default run in CI to a long sweep kept out of it.
