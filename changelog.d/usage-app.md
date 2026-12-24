### Performance: see what the computer is doing

- **Performance**, a new system app in the Apps menu: live graphs of the processor, each core, the memory and the threads during the last minute, and a table of the running programs with processor time, memory, threads and number of copies. A click on a heading sorts, and a click on a program draws its own line in the graphs.
- Only this app may see which programs run. The new grant `usage` (ABI 0.73, session-launcher bit 7) gives it a `system-info` capability that answers four kinds of `sys_info` and nothing else: not the logs, the capabilities or the hardware.
- Programs started from the terminal are shown with their number, since the kernel gives them no name yet (DOS-273).
