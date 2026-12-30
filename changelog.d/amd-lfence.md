### A barrier in the kernel holds on AMD processors too (DOS-317)

- The kernel uses the instruction `LFENCE` to stop the processor from guessing ahead. AMD's processors do so only when a setting is on. The kernel now turns it on itself, and no longer counts on the computer's firmware (BIOS).
- Three self-tests no longer fail on a computer that is right (DOS-318): without a PS/2 keyboard, with a processor so fast that the other one had not begun, or whose cores do not count time in step. The hardware test's log says how far apart they are.
