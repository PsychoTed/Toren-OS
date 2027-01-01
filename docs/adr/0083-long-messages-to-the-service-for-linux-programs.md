# ADR-0083: Long messages between a Linux program and its service go through memory

- **Status:** Proposal
- **Type:** Security boundary, performance
- **Date:** 2027-01-01
- **Builds on:** [ADR-0063](0063-confining-chromiums-processes.md) (doors), [ADR-0069](0069-two-programs-share-memory-for-a-pipe.md) (pipes in shared memory)

## Context

A message in Toren holds 4 KiB. What a Linux program says to the service that it shares with the other programs of its app goes in as many messages as it takes, one after the other, and each waits for its answer. An answer that is longer comes in parts as well.

ADR-0069 gives most pipes memory that the two processes share. It leaves out pipes with a confined process at one end, and a message that is longer than the 16 KiB of such a ring. Both are what a browser does when it shows a film: its main process hands each piece of it to the process that plays it.

Measured in Firefox's main process while a 1080p film loads (ThinkPad in QEMU with KVM, two processors): 1,387 messages of 25 kB on average in 40 seconds, in seven parts each. They took 2.5 ms each with the lock of all its threads held, 13 % of all the time that the lock was held, and the receiving process asked for as many parts.

## Decision

A process gets memory together with the service, 72 KiB, the first time that something does not fit in a message. It is enough for the 64 KiB that are written at once at the most, and what is said about them.

- **The service makes it, for that process alone,** and hands it out once. It maps nothing that a program made. Two programs never have the same memory, so a confined process still speaks with nobody but the service, as ADR-0063 wants.
- **A long request** is copied there, and one message says how long it is. The service copies it out before it looks at any of it: whatever the program writes there meanwhile, each byte is read once.
- **A long answer** is put there by the service, if it fits, and the message says how long it is. The program knows that it has the memory, so it knows where to look.
- **The lock** of the process makes sure that there is one request at a time, as for the messages.
- **Without the memory** (256 processes have it at the most, or there is none left) the parts go as before.
- A copy of a process (`fork`) does not get its parent's, and asks for its own.

## What it costs

72 KiB for each process that has said or heard something long, until it ends: 18 MiB at the most.

## Considered

- **Memory for each message, made by the program,** as large writes to files do it. It has to be made, mapped and unmapped twice each time, and the service would map something that a program made.
- **The rings of ADR-0069 for confined processes too.** They would save the service altogether. But a confined process would then share memory with another program, which is a decision of its own.
