### A barrier in the kernel holds on AMD processors too (DOS-317)

- The kernel uses the instruction `LFENCE` to stop the processor from guessing ahead. AMD's processors do so only when a setting is on. The kernel now turns it on itself, and no longer counts on the computer's firmware (BIOS).
- On a Ryzen 7 3700X programs can now read the time from the processor itself. The missing setting made its cores look as if they did not count in step.
- Three self-tests no longer fail on a computer that is right (DOS-318): without a PS/2 keyboard, or with a processor so fast that the other one had not begun. The hardware test's log says how the processor's clock and `LFENCE` are.
