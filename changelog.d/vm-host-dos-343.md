### The driver VM no longer ends when the computer is out of memory for a moment (DOS-343)

- The kernel needs a free page each time it enters a virtual machine. When there was none, `vm-host` ended, and the network with
  it. It now waits and tries again.
