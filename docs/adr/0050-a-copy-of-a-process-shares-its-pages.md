# ADR-0050: A Linux program can start a copy of its process, and the copy shares its pages until one of them writes

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Kernel interface, architecture
- **Supplements:** [ADR-0017](0017-personalities-and-abi-preparations.md) (requirement 5), [ADR-0030](0030-user-space-process-creation.md), [ADR-0039](0039-shared-memory-model-and-swap.md), [ADR-0042](0042-linux-personality-library-and-process.md)
- **Date:** 2026-12-23

## Context

`fork` makes a second process that goes on from the same place with the same memory. Bash uses it for every command that it
starts, and Wine for its background programs. The library already does all of it but one thing: it asks its host for a copy
of the memory. On Toren only the kernel can give one, and copying all of it for each command would be slow. Most
of the memory is never written again, and often the copy is replaced by another program at once.

## Decision

1. **One system call, `process_clone`** (57, ABI 0.58), only for a process with the Linux personality. It makes a process with
   the memory that the caller has at that moment, at the same addresses, and one thread that starts where the caller says.
   Native programs start others with `process_spawn` and share memory with memory objects.
2. **The copy gets no capabilities but those that the caller lists**, each a subset of one that it has, exactly as with
   `process_spawn`. Memory objects that the caller has mapped are not in the copy: a mapping has its rights from a
   capability, and the copy has none.
3. **The right to do it is a `spawner` capability with the right `EXECUTE`.** That right makes copies of the caller and nothing
   else; `process_spawn` still needs `SEND`. The shell can pass such a capability on, a spawner with `SEND` still
   not. Its budget of living processes is shared by everything that one shell starts, so a program that
   forks for ever stops at the budget.
4. **A page is shared until somebody writes to it.** Both processes get it without write access. At the first write the writer
   gets a page of its own. The last one that has the page keeps it, without a copy.
5. **Both pay for the whole page**, in the limit of each process, as if it had been copied. So neither process's
   limit depends on what the other one does.
6. **The memory for the copies is promised at the start** (as for memory on demand, ABI 0.53). For a page with *n* owners the
   frame allocator promises *n* − 1 more. `process_clone` fails with `NO_MEMORY` if that is not there. A write
   later never fails, and no program is ended because another one used up the memory.

   *Proposed change, ABI 0.72:* nothing is promised for a page that none of its owners may write to: code, constants, and pages
   without access. `process_clone` first promised copies of these too, although nobody could ever need one. The largest part
   of a browser is code, so its later processes could not always start on a machine with 4 GiB. If an owner later asks for the right
   to write (`mem_protect`), the copies for all owners are promised then, or the call fails with `NO_MEMORY` and changes nothing.
   So the rule stays: a write never fails, only the request to be allowed to write.
7. **The number of owners is in the byte that the frame allocator already has for each frame.** So nothing is added at
   rest. Giving a shared page back only lowers the number, in the same place where a page of one owner becomes free, so everything that
   frees memory today is also right for shared pages.
8. **The copy of a page is made with the allocator's lock held**, a few hundred nanoseconds. Then nobody can write to
   the page, or free it, between the count and the copy.

## Several CPUs

- Other threads of the caller may run while the copy is made. Pages go in batches: write access is taken away, every CPU that runs the caller
  forgets the old entries, and only then the space's lock is released. A write after that waits for the
  lock and gets a page of its own. So the copy never sees a write that came after its page was shared.
- When a writer gets a new page, the entry is first emptied, then all CPUs that run the process forget it, and then the
  new page is put there, all with the space's lock held. Otherwise one thread could still read the old page after another one had written to the new.
- The process is an owner of the old page until every CPU has forgotten it. Only then is the page copied and let go. The other
  owner may write to it, or end and free it, as soon as it is alone, and a thread here must not read what comes there next.
  (The first version did this in the wrong order, and `user_copy` found it with four CPUs.)
- With separate page tables for programs (the protection against Meltdown) nothing more is needed: both roots point to the same
  tables below the top level, and a CPU that has been told to forget flushes the program's entries before it goes back to it.

- Only CPUs that run in the space at that moment are interrupted. The others loaded another root when they left it, and
  a CPU that comes back empties its TLB. The scheduler already keeps the list, for ending a process safely.

## Questions that a design like this has to answer

- **Writes by the kernel itself.** The CPU's write protection does not stop them, because the kernel writes through its own mapping of
  all memory. There is one function for all of them, `AddressSpace::copy_to_user`, and it takes the page's own copy first
  in the same way as a program's write. Results of system calls, IPC replies and the registers of `thread_upcall` all go through it.
- **A page that nobody may write to, and two owners that ask for the right at the same time.** Which of the two kinds a page
  is, its number of owners and the promise change together under the frame allocator's lock. The first one
  promises for all owners, and the second finds it done. A process that is copied meanwhile is counted either before or
  after, and pays for itself if after. A page table never says that a program may write before the promise is there.
- **The right is taken away again.** The promise stays until the owners let go of the page: the others may still have the right.
- **The highest number of owners is 70** (100 before there were two kinds). The number never wraps. The next copy
  of the program gets a page of its own at once, and `process_clone` fails with `NO_MEMORY` only if there is no memory for that (before, it
  always failed there). Linux programs that share a service are at most 64 today, which comes first. The byte has either a
  free block, an allocated block, or a shared page with its number of owners, as separate ranges of values.
- **Two owners that write at the same time, or one that ends while the other writes.** The number of owners, the copy and the giving back of
  a page all happen under the frame allocator's lock. The one that finds itself alone there keeps the page, and nobody else can get it.
- **Locks (`futex`).** The kernel has none. The library's are named by address in one process, not by physical page.
- **Code pages** are shared too. They have no right to be written, before or after, so they are never copied, and no memory is
  promised for them. **Guard pages**
  are not mapped, and are not in the copy either. **Memory that a device uses** always belongs to a memory
  object or a device, and those mappings are not copied. There is no shared time page yet; it would be a memory object.
- **Random addresses.** The copy has the same as its original, as on Linux: someone who learns an address from one of them knows
  it in the other. `execve` gives the program new ones, but the runtime around it stays where it was. Only a
  program that the shell starts has a new place for everything.

## Known gaps

- `MAP_SHARED` memory without a file was not shared after `fork`. Now it is: the service that the programs share has it, and
  the copy maps it again at the same place ([ADR-0054](0054-files-in-memory-belong-to-the-programs-service.md)).

## Alternatives considered

- **Copy everything at once.** Simplest, and the system call would be the same. It costs time and memory for
  each page that the program has touched, for every command that Bash starts. In QEMU it took
  5 to 6 times as long for programs with 8 and 64 MiB in use.
- **Do it in user mode**, page by page through memory objects: no kernel change, but slower than the above, and the runtime cannot
  copy the memory that it runs in while it runs.
- **A promise per process instead of per page.** Simpler to explain, but it would hold twice as much memory back.
- **Copies without a promise**, as Linux does by default. Then a write can fail long after `fork` said yes, and somebody has to be
  ended for it. ADR-0039 decided against that for Toren.
- **A new kind of capability** for the budget. It would be the same as `spawner`, with the same life and the same tests.

## Consequences

- A copy has the same random addresses as its original, as on Linux. A program that starts from a file gets new ones.
- The runtime's own memory is copied too, with its secrets. They belong to the same user and the same program.
- Fork costs time for each page that the program has. The numbers are in docs/COMPATIBILITY.md.
- What the programs share after that (open files, pipes, signals) is not the kernel's. It needs a service.
