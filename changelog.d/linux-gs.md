### A GS base for Linux programs

- A Linux program can set the GS base (`arch_prctl`), as Wine does for every thread of a Windows program. The runtime uses GS too, so the kernel gives it its own base when it takes over (`thread_set_base` with 2, ABI 0.60). Programs that do not use GS are as fast as before.
