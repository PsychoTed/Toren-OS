# abi.d: one file per change of the ABI

The kernel's ABI version is counted, not written down: `ABI_MINOR` is 86 plus the number of files here
(this README aside). `kernel/build.rs` counts them. Two PRs that change the ABI at the same time each
add a file of their own, so they do not conflict, and main gives each of them its own number in the
order they are merged. No number is reserved in advance.

## Rules

- **A PR that changes what a program can see of the kernel adds one file:** a new system call, flag,
  operation, record or grant, or a changed answer. The name is lower case letters, digits and hyphens,
  for example `notify-ask-receiver.md`. One or two lines say what changed, which system calls it
  concerns, and the ADR if there is one. The details belong in [docs/ABI.md](../../docs/ABI.md).
- **Write the change's name instead of a number** in docs/ABI.md and the changelog: "(ABI
  `notify-ask-receiver`)". The number is not known before the merge.
- **A file is never removed or renamed once it is in main**, also when the change itself is undone (that
  is a new change, with a file of its own). Otherwise a number would come to mean something else. CI
  refuses it. The text may be corrected.
- System call numbers are still written in `kernel/src/syscall.rs`.

`tools/abi.sh list` shows which number each change got. It reads the history of the branch it is run on,
so its answer holds for main, with the whole history fetched. Up to 0.86 the numbers were written by hand
and are in docs/ABI.md; 0.84 and 0.85 were reserved and never used by a kernel in main.
