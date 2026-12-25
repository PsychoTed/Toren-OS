### Linux: programs know how much memory the machine has (DOS-287)

- Linux programs are told how much memory the machine has and how much is left, renewed once a second. They got a fixed
  64 MiB before. Chromium gave a page too little room for its picture because of that, and light rectangles flickered over
  the page in a large window.
- When a Linux program asks for more than 32 MiB at once, it gets the memory when it uses it, as on Linux. Browsers ask for
  512 MiB in each process and use little of it. If there is no memory left then, the program that uses it ends.
- A test no longer reads a program's command line before the program has started (DOS-286).
