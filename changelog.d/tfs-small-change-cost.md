### TFS: What small changes cost is measured

- A test counts the blocks that small overwrites, appends and new files write, with a budget. The numbers for
  TFS-013 (#272) are in docs/TFS.md: sharing a transaction saves far more than a change of the format would.
