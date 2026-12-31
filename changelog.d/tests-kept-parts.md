### Tests: room for kept parts

- `the_same_as_in_memory` could fail when the oldest part that the file service kept was one for a read, which the test does
  not count (DOS-339). The service was right.
