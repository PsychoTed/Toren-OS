### Programs use the whole computer

- Linux and Windows programs are told how many processors the computer has. They were told of one, and many start only as many threads
  as that. Apps that show web pages are told of four on every computer, so that a page cannot tell computers apart by it (ADR-0068).
- Games and other programs that do not show web pages see all of the computer's memory. Everything above 8 GiB was hidden from them.
- Any number of installed apps can run at the same time, as long as there is memory. The fifth was refused.
- One Linux or Windows app can have 1,024 processes (64 before), 1,024 threads in each (512), 65,536 open files (8,192) and
  1,048,576 mappings (65,530). What the Linux library keeps for each process grows with it, from 4 MiB up to 512 MiB.
- What programs read from files is kept in memory as long as there is plenty: up to half of the computer's memory instead of
  256 MiB. When programs need the memory, the oldest goes first, 64 MiB at a time, instead of everything at once, and a program that asks for more than is free waits for it instead of being refused.
