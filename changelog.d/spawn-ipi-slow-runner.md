### The self-test `spawn_ipi` allows a processor of QEMU that stands still (DOS-336)

- One slow start in 42 failed it on a busy runner. Now the median decides, and a thread that never runs although its core gets timer ticks still fails it.
