### Less code that is written once per architecture or per program
- `libtoren::thread_entry!` and `entry_on_stack!` replace assembly that 15 programs each had a copy of.
  `libtoren` has the same start and system calls for aarch64.
- The keyboard layouts moved from `arch/x86_64` to `arch`, unchanged.
