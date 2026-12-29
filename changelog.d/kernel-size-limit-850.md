### The kernel's hard size limit is 850 KiB

- Raised from 768 KiB for now (decided by John). The kernel is at 756, and protection between two threads of a core (DOS-267) and lending a
  graphics card need room. The soft limit stays at 512 KiB, so every test run still names the size.
- The roadmap says that the protection between threads comes next, and that browsers run without it until then.
