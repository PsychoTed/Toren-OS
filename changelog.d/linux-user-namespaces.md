### Linux programs: namespaces for users (ADR-0063, step 3 of 6, first part)

- `clone` and `unshare` give a program a new namespace for users, with its maps in `/proc/self` and with `capget` and `capset`, as Linux answers. Chromium's sandbox begins with this. It protects nothing by itself.
- The namespaces that would lock a program in, `chroot` and `seccomp` are refused until Toren really does what they promise. Chromium therefore still runs with `--no-sandbox`.
- `prctl` knows `PR_SET_NO_NEW_PRIVS` and `PR_SET_DUMPABLE`.
