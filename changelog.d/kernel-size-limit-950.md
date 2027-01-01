### The kernel's hard size limit is 950 KiB

- Raised from 850 KiB (decided by John). Compressed memory and encrypted swap take the kernel to 864 KiB. The soft limit stays at 512 KiB, so every test run still names the size.
