### Web pages and virtual machines have a core for themselves (DOS-267)

- Most processors run two threads on each core, and one can learn something about the other. A program that has locked itself in, as Chromium does with the processes that run web pages, and a virtual machine now never share a core with anything else at the same time. All other programs share as before and lose no speed.
- `threads = "one"`, `"apart"`, `"guard"` or `"shared"` in `toren/boot.conf`, or `threads=` on the boot line, chooses more or less: one thread per core, all programs apart, the default, or nothing apart.
- `security` shows what is used, and whether the processor leaks between the threads of a core. On such a processor only `one` protects the kernel ([ADR-0075](docs/adr/0075-the-threads-of-a-core.md)).
- An idle core is used before the second thread of a busy one.
- The hardware test image has an entry that measures what each way costs in speed.
