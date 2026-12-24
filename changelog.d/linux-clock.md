### Programs can read the clock without a system call

- Programs can ask for the rate of the processor's counter and its value at the start (`wall_clock_get`, kinds 2 and 3,
  ABI 0.70, x86-64), and then compute the time themselves. The kernel only answers where every core gives the same time as
  its own clock. It checks each core when it starts.
- Linux programs get the functions that Linux calls the vDSO, and their C library then reads the clock without a system call.
  Browsers do that thousands of times a second.
- The part of Toren that runs Linux programs reads the clock the same way. It does that for each thread that waits.
