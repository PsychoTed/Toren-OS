### The self-test `spawn_ipi` no longer fails on a busy computer (DOS-336)

- It measured how long a new thread took to start, and that is long when QEMU's processors wait for their turn. Now the thread looks at what woke its
  core: the interrupt that tells of it, or only the next timer tick. A thread that never runs still fails it.
