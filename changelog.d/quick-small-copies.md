### Programs copy and compare small pieces of memory faster

- `memcpy`, `memmove`, `memset` and `memcmp` of all Toren programs on x86-64 are now those in `libtoren` that programs with SSE already had, rewritten to use no SSE registers. Rust's own for this target start with up to three `rep` instructions: 15 to 30 ns for a piece of up to 64 bytes, now 1 to 5. Long pieces take the same time as before, or less when the two do not start at the same place in a word.
- Measured with real code on a Linux machine that used the old and the new functions: the tests of the Linux library take 18 % less time, those of drawing 6 %.
