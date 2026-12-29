### The number of threads follows the computer's memory

- The system had room for 512 threads, which a web browser with some tabs could use up alone ("fork() failed: Resource temporarily unavailable"). Now
  it is one for each MiB of memory, up to 8,192: a computer with 8 GB has 8,192. A Linux process can have 512 threads instead of 128.
- One program and its copies, such as a whole browser, get at most three quarters of them, and 64 places stay for Toren's own services, so that one that
  never stops starting threads does not keep the user from starting something else.
