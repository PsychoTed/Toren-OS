### Linux: randomized test of the confined-process boundary

- Added host-side tests that drive the shared service from several confined clients at once, with
  holds dropped and taken again between and during calls, and assert that none reaches the browser's
  private memory or files and that a released hold cannot be used or retaken (ADR-0063). The random
  test records a failing case under `proptest-regressions/` so it can be replayed, and `PROPTEST_CASES`
  scales it from the short default run in CI to a long sweep kept out of it.
- Added a collusion test: a confined process holding one file read-only tries to pass capabilities
  down a pipe to a confined peer, over the whole object × flags surface. The `may_send` gate must
  never let through a capability stronger than the sender's own (a writable cap on a read-only file,
  any reach into untouched memory, or a folder), and the peer never gains write on the file or any
  reach into the browser's memory. This generalizes the single hand-picked case already in
  `files_sent_to_a_confined_process`.
