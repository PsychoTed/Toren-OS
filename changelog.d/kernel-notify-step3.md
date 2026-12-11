### Notifications, step 3 (0.5)
- ABI 0.5: syscalls 18–20 `notify_create`, `notify_signal` and `notify_wait`. A notification is one 64-bit word: signal ORs bits in (needs `SEND`), wait takes and clears them (needs `RECEIVE`) and blocks while it is 0, with the same deadlines as IPC. No data, no queue: signals before a wait merge and are never lost. `PEER_DEAD` when nothing can signal any more. Capability kind 2.
- Wrong object kind for an operation (IPC on a notification or the other way round) gives `CAP_DENIED`.
- Notifications are built in place on the heap like endpoints.
- Self-test `notify` (57 in total): rights, zero bits, merging, `WOULD_BLOCK`, timeouts, `PEER_DEAD`, and 200 rounds of signals from up to 8 cores where every signal must wake the waiter (not just be found at its deadline). The ring-3 program in `user_caps` checks the syscalls too. Mutation-checked, except the re-check under the waiter lock, whose race window is too narrow to hit deterministically.
- Size: the kernel grows from 364 to 372 KiB (soft 300, hard 384); about half is the new self-test. Only 12 KiB is left below the hard limit: see the size question in PR #70.
