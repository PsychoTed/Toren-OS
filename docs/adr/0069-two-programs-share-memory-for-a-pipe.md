# ADR-0069: Two Linux programs that talk through a pipe share memory for it

- **Status:** Decided (John, 2026-12-26). [The part about confined processes that talk to themselves](#a-confined-process-that-talks-to-itself-2027-01-01) is a proposal
- **Type:** Architecture, performance, security policy
- **Supplements:** [ADR-0051](0051-a-service-for-what-linux-programs-share.md), [ADR-0054](0054-files-in-memory-belong-to-the-programs-service.md),
  [ADR-0063](0063-confining-chromiums-processes.md)
- **Date:** 2026-12-26

## Context

The pipes and sockets between the Linux programs of one command are in a service (ADR-0051). A program that writes sends the bytes there, and the
service wakes the one that reads, which fetches them. That is one owner for everything that programs share, and most programs do little of it.

Wine does nothing else. Each Windows program asks Wine's own server for almost everything: a request in a pipe, and the answer in another one. On
Toren that is a write to the service, a wake-up, a question what is new, a read, and all of it once more for the answer. One key in Notepad needs
about 450 such requests, and takes 1.7 s in QEMU until the letter shows. Fewer questions to the service helped with starting programs, but not here:
what is left is the way itself.

## Decision

1. **A pipe that is used much moves to memory that both programs have.** Each writes and reads there, and wakes the other one when that sleeps. The service has
   nothing to do with it as long as they only write and read.
2. **The service decides, and can end it at any time.** It offers the memory after 32 writes, and only if all of this is true:
   - exactly one process has the end that reads, and exactly one other process the end that writes (changed on 2027-01-01, see
     "A reader that kept the other end")
   - it is a stream of bytes: no messages, no open files on their way, nobody who wants to know who wrote
   - neither process is confined (ADR-0063), unless one process has both ends (changed on 2027-01-01, see "A confined process that talks to itself")
3. **Anything else ends it first.** A copy of a process, an end that is sent on, closed or shut, a write that does not fit, a process that locks itself in or dies: the
   service closes the memory, takes back what nobody has read, and the pipe is an ordinary one again. So the rules for all of that are still in one place, and
   nothing has to be written twice. A pipe that had to be closed is offered again later, after four times as many writes each time. That starts over
   once 4 KiB went through the memory (16 KiB until 2027-01-01).
4. **Closing cannot lose or double anything.** The two positions in the memory are only moved with compare-and-exchange, and closing sets a bit in both. After that no such
   exchange succeeds, so what was moved before counts, and what was not is done again through the service.
5. **Nobody trusts what the other one wrote.** See the next section.

The memory is 16 KiB for each pipe, and there are at most 384 in one command (256 until 2027-01-01). The kernel is not changed.

## What this protects against, and what not

**Between the programs that get it there is no wall today.** They belong to one user and one command or app, and none of them is confined. On Linux they could read each other's
memory with a debugger. Even so, one must not be able to break the other's library, or the service:

| One program writes nonsense in the memory | What happens |
|---|---|
| A position that is too high, too low, or behind the other | Each side reads both positions once, and refuses if more would be there than fits. Then it asks the service |
| Other bytes while the other one reads | The reader copies each byte once and looks only at the copy |
| The mark that the service has closed it | The other one asks the service, which finds the pipe in use and closes it properly |
| Counts that wrap around | The service keeps its own, and adds without a check for overflow. A test found that this would have stopped the service |

The worst that it can do is to spoil that one pipe, wake the other one without a reason, or let it wait for ever. All of that it can do to a program that listens to it
in any case, by what it writes or does not write.

**New is that a reader can change what waits,** and pass the pipe on with it. The third program then believes that the first one wrote it. With a socket on Linux that is
not possible. It matters only if the third one trusts the first one more than the second, and that is the case where one of them should be confined.

**Confined processes are left out, and that is the important line.** A renderer in Chromium that a web page has taken over is the attacker in ADR-0063. With this it would get
two things that it does not have: memory that the browser process reads while the renderer changes it, and the right to raise bits in the browser's notification. The code that reads the memory is
short and tested with nonsense in every word of it, but that is another promise than "a confined process speaks only to the service". So:

- the service never offers it to a confined process for a pipe that another process has an end of, and checks both ends
- a process that locks itself in gives back all of it before the call succeeds: the memory is unmapped, and the capabilities are closed
- a copy of a process has none of it, since the kernel does not copy such mappings or capabilities

To let confined processes in needs a decision of its own, with a measurement of what Chromium would gain, and a notification that can only raise one bit.

## Measured

Notepad (Wine 9.0) on Toren in QEMU without hardware support, 4 processors, from a key until its letter shows, 9 keys:

| | Through the service | In shared memory |
|---|---|---|
| Middle | 1.7 s | 0.7 s |
| Fastest and slowest | 1.60 and 1.77 s | 0.61 and 0.72 s |

What is left is the kernel for two thirds: each request still wakes the server, and each answer the program. **Not measured on real hardware,** where waking another processor costs much
less than in QEMU.

## Pipes inside one program (2026-12-29)

The service offers the memory also to one process that has both ends, and to nobody else then. Programs with many threads wake each other through such pipes, and
Firefox speaks to the desktop through a thread of its own. Each of those bytes went to the service and back while the library's only lock was held, so all other threads waited too.

`linux-speed` on Toren in QEMU without hardware support, 2 processors, the shortest of ten rounds (of five in the last line), run twice:

| | Through the service | In its own memory |
|---|---|---|
| A byte through a pipe | 366 and 391 us | 6 and 7 us |
| There and back between two threads, through a pair of sockets | 1413 and 1421 us | 264 and 286 us |
| 200 times that, while a third thread looks up 200 files | 355 and 380 ms | 129 and 145 ms |

In Firefox the questions to the service became about half as many while a page loaded. No gain in how often it draws could be shown there: its main thread still waits for the lock about half of the
time, for what other threads ask. **Not measured on real hardware.**

Nothing in the table of what can go wrong changes: the only one who can write nonsense in that memory is the program that reads it. A confined process got none until 2027-01-01. A process does not wake itself,
because the library looks at all its threads that sleep after every call.

## A reader that kept the other end (2027-01-01)

Each thread of a Windows program in Wine has a pipe on which Wine's server tells it that something is ready. The program keeps the end that writes too, after it has sent it to
the server. So two processes could write, and none of these pipes got the memory. While Steam starts they were 47 % of what Wine's server wrote through the service.

Now the process that reads may have the end that writes as well. Only the other one writes in the memory, because two at once would write over each other. If the reader writes, it does so
through the service, and like every other call about the pipe that ends the memory first. A third process with either end still rules it out.

Nothing in the table above changes: the same two processes have the memory.

A pipe also starts over sooner. Wine's messages are often 64 bytes, and 16 KiB of them are 256 messages.

## A confined process that talks to itself (2027-01-01)

The process in Firefox that shows a web page wakes its own threads through a pipe, a byte at a time. In a 1080p film that was 119 writes and 119 reads each second, a quarter of all that it asked the service, at
about 0.6 ms each with the library's lock held (ThinkPad, KVM, 4 processors).

Now a confined process gets the memory for a pipe of which it has every end.

- **The line stays where it was: a confined process shares memory with no other program.** What it can write there is read by itself and by the service. It has had such memory with the service since
  [ADR-0085](0085-long-messages-to-the-service-for-linux-programs.md).
- **It gets no notification of anybody,** since there is no other end to wake.
- **The service reads the memory once,** when it ends the use of it, and copies each byte once. It keeps its own counts. That code is the same as for all others, and is tested with nonsense in every word.
- **As soon as another process is to have an end,** by a copy or by sending it, the service ends the memory first, as with every pipe.

## More at once for who reads in small pieces (2027-01-01)

The pipe from Firefox's main process to the page carries the film. Firefox reads 4 KiB at a time, and each of those reads was a question: 558 each second at 1440p. Now the answer
to one brings up to 32 KiB of what waits after it, and the process gives the next reads from there. That is no memory that two programs share: the bytes come in the answer, as before.

- It gets only bytes that no open file came with, and only what comes before the first one that does. Those who want to know who wrote get nothing ahead.
- If it reads more than came ahead, it asks. So a read that gives less than it was asked for still means that there is no more, which programs with `EPOLLET` rely on.
- Whoever waits for room in the pipe hears of it when the bytes go ahead, not when they are read.

### Measured (2027-01-02)

Both changes together, Firefox on the ThinkPad (KVM, 4 processors), against the same version without them:

| |without|with|
|-|-|-|
|Questions each second to the service while a page loads|3,031 and 3,398|2,394 and 2,542|
|The service in a 1080p film, of the whole computer|9.3 and 8.9 %|7.8 and 7.7 %|
|The page's process|9.9 and 10.7 %|8.5 and 7.8 %|
|Idle|32.9 and 34.1 %|36.6 and 36.5 %|

No gain is shown for Firefox's start (median 16.7 against 16.8 s until the page, five each) or for how many pictures a film loses (42 to 75 without, 44 and 53 with). **Not measured on real hardware.**

## Alternatives considered

- **A kernel call that answers one request and waits for the next.** Saves a call for each message, for everything on Toren. But the four messages for each request and its answer would still be sent.
  It can be added to this.
- **The service writes what is new in memory that the program reads.** Saves the question what is new, one of four messages. The bytes still go through the service, and the memory would be needed for every program.
- **All pipes in shared memory, from the start.** Every rule about ends, copies, messages and passed files would have to hold in memory that no one owns. And most pipes carry a few
  bytes in their life.
- **Pipes in the kernel, as on Linux.** Fast, and it would put `epoll`, sockets and passed files in ring 0 one after the other. ADR-0051 rejected that.
- **Help only Wine,** for example with its request pipes by name. Any program with a server gains from this one: databases, D-Bus, the X server.

## Consequences

- The service does not see what such programs say to each other. It never looked at it, but a debugging aid that prints it would have to close the memory first.
- Both sides can use up processor time by waking each other. They could before, through the service. Now only they pay for it.
- A pipe takes 16 KiB more while it is used so, and a mapping in the service and in both programs.
- Two paths for the same thing need tests that compare them. One test takes random steps on both paths and between them, and checks after each that nothing is lost and that nobody sleeps who could go on.
