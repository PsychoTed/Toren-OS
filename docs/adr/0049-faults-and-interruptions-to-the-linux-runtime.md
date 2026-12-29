# ADR-0049: A Linux program's faults and interruptions go to its runtime, and the kernel takes nothing back

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Kernel interface, security policy
- **Supplements:** [ADR-0017](0017-personalities-and-abi-preparations.md) (requirement 2 and its security contract), [ADR-0042](0042-linux-personality-library-and-process.md), [ADR-0047](0047-code-made-while-a-program-runs.md)
- **Date:** 2026-12-22

## Context

A Linux program can have a handler for its own faults (`SIGSEGV`), and a signal can reach it while it computes. On Toren the
runtime, a library in the same process, answers the program's system calls, and until now it got to run only then. A fault
ended the process, and a thread that made no system calls could not be stopped. Ordinary programs need both:
interpreters and Wine use faults, `alarm` and `timer_create` interrupt, and memory that is writable and executable has to be
switched page by page (ADR-0047, point 5).

ADR-0017 decided that the kernel shall deliver such events to the runtime, called it an *upcall*, and wrote a security
contract for it before anything was built. The most dangerous part of that contract is the way back: the kernel reads registers that the program
could have changed, and loads them.

## Decision

1. **One system call, `thread_upcall`** (56, ABI 0.57), only in a process with the Linux personality. A thread names a handler
   and an area for its registers; one thread asks for another to be interrupted, now or at a time; and a thread ends the process with
   the fault that it was last told about.
2. **There is no way back through the kernel.** The handler loads the program's registers itself and jumps, in user mode, as
   the runtime already does after a system call. The kernel therefore never reads a register, a selector or flags that
   a program could have written, and there is nothing to validate that could be validated wrongly.
3. **On the way in the kernel changes three registers of the interrupted thread:** `rip` becomes the handler, which must lie in the
   runtime's own code (the range from `syscall_redirect`); `rdi` the area; and the flags lose what a program
   may not have and what a function does not expect (trap, direction, alignment check). Then the thread leaves the
   kernel by the same instructions as after any interrupt, also with the page tables that protect against Meltdown.
4. **Nothing is delivered while the runtime's own code runs.** A fault there ends the process, as in any program. An
   interruption waits until the program runs again. Handlers therefore never nest, and the kernel never writes
   to the area while a handler reads it.
5. **The area is written with the program's own rights.** If it is not there, or cannot be written, the process ends with the
   fault that it had. The kernel uses no stack in user memory at all; the handler finds its own from `rdi`.
6. **Without a handler everything is as before.** A fault ends the process, with the same event, the same lines in the logs and the
   same exit status. When the runtime finds that the Linux program has no handler of its own, it asks the kernel for
   exactly that (`thread_upcall`, operation 2). The kernel uses its own copy of the fault, so a program cannot put a false one in
   the log.
7. **The kernel's half of the address space gives nothing away.** For an address there, the error code always says that the page
   exists. The processor's own answer would show a program where the kernel has memory.
8. **An interruption comes with the next interrupt.** The kernel sends one to the CPU that runs the thread. If that is not
   possible, or for a time in the future, it comes with the timer, at most 10 ms late.
9. **The runtime has a GS base of its own** (`thread_set_base` with 2, ABI 0.60), since it finds a thread's data with GS, and Windows programs
   want GS for theirs. The kernel sets it on the two ways in, a system call and an event. It is an address in the user half, checked when it is
   registered; the kernel's own base is never involved, and FSGSBASE stays off (DOS-029). On the way back the runtime sets the
   program's with an ordinary system call. Each thread then has two instructions of its own that load the last register and jump. A
   program that leaves GS at 0 costs one comparison each way.

## The contract of ADR-0017

| Point | How it is met | Test |
|---|---|---|
| 1. No privilege on return | there is no return through the kernel; the entry is checked when it is registered | `user_upcall`: handlers outside the runtime, areas in the kernel's half |
| 2. Own stack, all of it writable | an area of 168 bytes instead of a stack; a failed write ends the process | cases `no-area`, `half-area`, `read-only`, `no-area-interrupt` |
| 3. Nesting has a ceiling | the ceiling is one | case `handler` |
| 4. A fault in the handler ends the process | as a fault in any program, and it is logged | case `handler` |
| 5. Interrupted system calls | the kernel's own calls are never interrupted: they are made by the runtime. It wakes its threads with notifications, and the library decides between `EINTR` and a restart | the library's own tests |
| 6. Bounded queue | one time per thread, and one fault, which belongs to the instruction that the thread is at. The runtime keeps the signals | `user_upcall`: a thread is not disturbed in the runtime, and the interruption is not lost |

## Alternatives considered

- **A call that returns from the handler** (`sigreturn`), as ADR-0017 assumed. It is needed when the kernel saves something
  that user mode cannot load itself. Here there is nothing like that: the runtime can load all registers and jump without using any (point 9).
- **The frame on the program's stack**, as Linux does. The runtime does that anyway, when the program has a handler, because it
  has to follow Linux's rules for `sigaltstack` and the red zone. The kernel would only do it twice.
- **An exception port**: another process gets the fault as a message. Two thread switches for each fault, and the
  other process would need rights to this one's memory.
- **The runtime asks regularly** instead of being told. It cannot, while the program computes.

## Consequences

- Faults and interrupts that come while a program runs now share one way in and one way out (`toren_from_user`, `toren_irq_return`).
  There were three copies of it.
- An interrupt that comes while any program runs looks at one more field of the thread, under the scheduler's lock.
- A runtime with an error in its own code can hang, but only itself: the kernel's timer goes on, and the process can be ended.
- Native programs have no handlers for faults. Whether they should is a question of its own.
- `int3` raises a general protection fault, as before, because its gate is not open to programs. The runtime recognizes it from the error code.
- Requirement 2 is met for x86-64. ARM needs the same in its own exception code when it gets a runtime.
