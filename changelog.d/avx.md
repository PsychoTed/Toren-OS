### Programs and games can use AVX

- Programs, Linux and Windows ones too, can use the processor's AVX, AVX2, FMA and F16C instructions. Some games do not start without them, and video, sound and image programs are faster with them. Each thread has its own registers, also across a signal handler and `fork`.
- On some processors these registers leak from one program to another unless the computer's firmware is from August 2023 or later: Intel's 6th to 11th generation (Downfall). There AVX stays off until the firmware is updated, and the log says so at start. On AMD's Zen 2 (Zenbleed) Toren stops the leak itself.
- `/proc/cpuinfo` for Linux programs lists these features where they can be used.
