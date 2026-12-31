### Kernel: on Intel, a panic also stops a CPU that runs a virtual machine (DOS-257)

- The signal that stops the other CPUs went to the guest there, so that CPU went on. It now goes to the kernel, as on AMD.
