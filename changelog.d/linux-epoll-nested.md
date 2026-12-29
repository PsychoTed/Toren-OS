### Linux: an `epoll` can watch another one

- `epoll_ctl` answered `EINVAL` when a program put one `epoll` in another. Programs built on Electron started and then waited for ever, without a window. Now it works as on Linux, with the same limits: five in a row and no rings. Tried with Bitwarden in QEMU.
- A thread that waits in `poll` or `select` for an `epoll` notices when another thread changes what that watches.
