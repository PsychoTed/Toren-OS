### A Linux program can give up kernel calls it no longer needs

`give_up_syscalls` (syscall 59, ABI 0.82, ADR-0063 step 6) lets a Linux program drop the Toren kernel calls it will not use
again, for good and for every copy it makes. A dropped call returns `NOT_SUPPORTED` without doing anything, and the confined
code, its own runtime included, cannot take it back. A program that locks itself in as Chromium does (`chroot` to an empty
folder, no network) now calls this to give up the two dozen calls it no longer needs: Toren's equivalent of a seccomp filter,
enforced in the kernel. The hostile test (step 5) checks that each dropped call is refused after the lock, in the locked
process and in a copy it starts. The call is refused unless the process has a single thread (as `syscall_redirect` already
requires), so that no thread of it on another CPU can keep a stale per-CPU copy of the mask and still make a given-up call
after the call returned; later threads and copies inherit the mask. A test on 4 CPUs (`linux-locked-in racing`) checks
that: giving up a call while alone takes and the call is then refused here and on a thread started afterwards, and giving
up while a second thread runs is refused.
