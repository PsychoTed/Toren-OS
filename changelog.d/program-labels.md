### Programs from the terminal have names

- `ps` and Performance show what a program that another one started is called, Linux programs too, instead of `spawned` or a number. Copies of the same program are now counted together (DOS-273).
- `process_ctl` op 6 sets this label, and `sys_info` gives it beside the name (ABI 0.74). It is only for people to read: at most 32 printable ASCII characters, never compared with anything in the kernel, and always shown so that it cannot pass for one of Toren's own programs (`spawned:<label>` in `ps`, another type in Performance).
