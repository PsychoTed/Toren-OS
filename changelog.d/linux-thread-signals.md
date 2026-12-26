### Linux: signals for single threads of other programs

- `tkill` and `tgkill` now reach any thread of another program, and it is that thread that handles the signal. Before, all but the first thread did not exist for other programs. Wine's server needs this to talk to the threads of Windows programs. Without it, it took them for dead, and crashed when the last program ended, before it had saved the registry.
- A program that starts others with `vfork` keeps the numbers that it has got for new threads.
- `sched_setaffinity` accepts any set that has the one processor that programs are told of. Before, it was not supported.
