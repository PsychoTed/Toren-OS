### AMD processors no longer leave traces in their buffers (DOS-304)

- On AMD Zen 3, Zen 4 and Zen 5, a program could learn data that the kernel or another program had just handled (TSA, CVE-2024-36350 and CVE-2024-36357). The kernel now clears the buffers before a program or a virtual machine goes on, and before the processor sleeps. Processors that are not open to it do not pay.
- It needs new microcode, which comes with the computer's firmware (BIOS). `security` says when that is too old. It also no longer calls Zen 5 safe.
- The buffers are cleared before each time a virtual machine runs, also on Intel.
- The hardware test image measures what this and the protection against Spectre v2 cost.
