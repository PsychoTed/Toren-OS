### Kernel: apps no longer share a limit of 32 processes (DOS-323)

- All Linux and Windows programs that the desktop started could have 32 processes together. A Windows program in Proton has about 15, so with two of them the last one ended without a window: "Not enough memory", with memory to spare. Each app has its own limit of 64 as before, and the kernel's limit for all of them is now high enough that one app never takes from another.
