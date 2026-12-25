### Linux programs: a program can lock itself in (ADR-0063, step 3 of 6, last part)

- `chroot` to an empty folder, as Chromium's sandbox calls it, really takes Toren's capabilities for files, keyboard and terminal from the process and from all that it starts. It keeps the files that it has open, and nothing else. Every other `chroot` is still refused.
- `clone` takes `CLONE_FS` and `CLONE_SETTLS` together with `CLONE_VM | CLONE_VFORK`.
- `/proc/self/ns` shows which namespaces there are. Chromium ended without it. Chrome for Testing 159 now runs without `--no-sandbox` in QEMU.
- What the runtime had in its memory of files and messages is wiped before a program is locked in (DOS-284).
- Fixed: a program that opened the end of a pipe that it did not have, by the number of the other (`/dev/fd/1`), was ended.
