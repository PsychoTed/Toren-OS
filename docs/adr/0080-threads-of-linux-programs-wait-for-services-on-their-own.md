# ADR-0080: Threads of Linux programs wait for services on their own

- **Status:** Proposal
- **Type:** Linux programs, performance
- **Date:** 2026-12-31
- **Builds on:** [ADR-0053](0053-tcp-and-udp-for-programs.md) (sockets), [ADR-0063](0063-confining-chromiums-processes.md) (doors),
  [ADR-0069](0069-two-programs-share-memory-for-a-pipe.md) (pipes in shared memory), [ADR-0079](0079-linux-programs-keep-what-they-were-told-about-files.md) (kept answers)

## Why

The Linux library has one state for all threads of a process, behind one lock. A thread that asks `tfs-server` or `net-service` waited for the answer with that lock, and
every other thread of the program waited too.

Firefox showed what that costs. On a ThinkPad with an i5-3230M, in QEMU with KVM, a film of 1080p drops most of its pictures for as long as it is downloaded. In those 40 seconds
the lock of Firefox's main process was taken 87 % of the time, four fifths of that in questions to services. The desktop and the thread that decodes the film had time left.

## Decision

1. Reading and writing a file on the disk, and receiving and sending over the network, go in three parts: **prepare** with the lock, **ask** without it, and **use the
   answer** with it again.
2. The library runs with the lock only, as before. The host answers a step with "soon", and the call ends as one that waits. The same thread asks the service, and then
   **makes its call again from the start**, which comes to the same step and finds the answer. This is how a call that waits for a pipe has always gone on, so the library needed
   no second way.
3. An answer is used once, by the thread that asked, whatever signals come meanwhile. Bytes that were received or written are never lost to an `EINTR`.
4. Without the lock a thread touches nothing but its own job: no state of the library, no heap, no memory of the program.
5. A process with one thread does everything at once, as before.

Everything else (names, `stat`, pipes, memory files, `sendfile`, `recvmmsg`, `O_APPEND`) still asks with the lock.

### What another thread can do meanwhile

| It does | What keeps it right |
|---|---|
| closes the descriptor, or opens another file with its number | The call holds the open file from when it was made, as every call that waits. |
| reads or writes at the same position | It waits until the first call is over. So a `read` or `write` is one piece for the others, also when it takes several steps. |
| moves the position (`lseek`) | It counts as later: the end of the first call does not undo it. |
| receives from the same socket, or sends there | They take turns at each step. |
| `execve`, or locks the program in | Whoever takes capabilities away from the process first waits until no question is under way. The thread's answer is dropped or, if the program goes on, used: the question was allowed when it was asked. |
| `fork` | The copy has no such thread. It wipes the jobs, and does not close their capabilities, which are numbers in the other process. |

## Tests

- `linux/src`: the host of the unit tests does every such step later, and checks that the repeated call comes to the same one.
- `linux/tests/programs/turns.rs`, on Linux and in Toren: four threads that read and write whole records through one descriptor, others that open and close meanwhile, and a program that
  starts itself again and again while its threads are busy.
- `usb-net`: TCP between two threads and between two processes.

## What not

- No finer locks inside the library. Its state is one, and it is checked as one.
- No question without the lock whose order with others matters to the service for the programs (holding, releasing, copies of processes).
