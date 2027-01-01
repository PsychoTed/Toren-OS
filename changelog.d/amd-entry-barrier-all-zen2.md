### Retbleed is closed on all AMD Zen 1 and Zen 2 processors (DOS-324)

- Those with IBRS used it, but it does not cover the kernel's returns on these processors. They now get the barrier at each way into the kernel, as those without IBRS already do. It costs more: on a Ryzen 7 3700X an empty system call from a Linux or Windows program takes about 1,900 cycles with it.
