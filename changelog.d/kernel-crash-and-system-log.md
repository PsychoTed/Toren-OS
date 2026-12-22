### Crash log and system log

- `log` now names the program that crashed. A page fault shows its reason again (DOS-248), a panic in a program is an event of its own with file and line (`PROGRAM_PANICKED`), and so is a bad return address.
- Warnings and errors have their own room in the event log, so many ordinary events no longer push a crash out.
- New: `log system [N|all]` shows the lines of the kernel, the drivers and the system services, with time and program. It works in the desktop's terminal, where they could not be read before (GUI-080).
- What programs show, what is typed, panic messages and disk serial numbers are never in the logs ([ADR-0046](docs/adr/0046-logs-for-crashes-the-system-and-the-hardware.md)).
- ABI 0.54: `sys_info` kind 14, and `exit` with code 101 can carry the place of a panic.
- The kernel grew by 20 KiB to 576 (soft limit 512, hard limit 640): the code that keeps and cleans the lines, and a larger event log. The 64 KiB of lines are on the heap.
