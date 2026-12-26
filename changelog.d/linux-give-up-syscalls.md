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
up while a second thread runs is refused. It runs in the `linux-confine` QEMU case, beside the step-5 hostile test.

Kernel size: this feature adds only the per-CPU mask array (16 × `u64` = 128 bytes), one `u64` per process, the short
guard at the top of `dispatch`, and `give_up_syscalls` itself: on the order of a few hundred bytes, below the budget's
resolution. The whole Chromium-sandbox stack (ADR-0063 steps 4–6) changes the kernel only here, in step 6; steps 4 and 5
are entirely in user space and do not link into the kernel. The release kernel now measures about 712 KiB, over the
512 KiB soft budget but within the 768 KiB hard limit. That growth is not from this stack: it is the kernel's accumulated
size since the 0.4 release (316 KiB in `tests/budget.txt`, a baseline that predates AHCI, the GUI, USB, the hypervisor,
TFS-on-disk and the Linux layer, and that `tests/metrics.tsv` has not tracked since). A kernel-size review is already on
the roadmap; this stack does not materially move the number.
