# toren-linux

Answers the system calls of a Linux program, inside the program's own process. Design:
[ADR-0017](../docs/adr/0017-personalities-and-abi-preparations.md) and
[ADR-0042](../docs/adr/0042-linux-personality-library-and-process.md). Milestones and what the kernel
still needs: [COMPATIBILITY.md](../docs/COMPATIBILITY.md).

On Toren, `user/linux-runtime` runs programs with it. The tests here run real Linux programs through it on an ordinary x86-64
Linux machine:

```sh
rustup target add x86_64-unknown-linux-musl
sudo apt install busybox-static
cargo test
```

`tests/programs.rs` compiles the programs in `tests/programs/`, runs each one natively and through
the library, and compares output, exit status and the files it leaves. It does the same with a row of
BusyBox commands and shell scripts, and with Bash, Perl and Python from the distribution. The test host (`tests/host/`) uses `ptrace`, so it
does not work where that is forbidden (some containers).

## Adding a system call

1. Write a line in `tests/programs/edges.rs` (`files.rs` for file calls) for each kind of answer, or a program that needs the call.
   The test fails, and prints the numbers of the calls that are missing.
2. Add the call to `Process::syscall`. The specification is the Linux manual page and what the native
   run answers. **Never read or copy Linux kernel source** (GPL); BSD, MIT and Apache projects are
   fine, with a notice when code is taken (ADR-0017, "License policy").
3. Constants and structure layouts come from `linux-raw-sys`.

Pointers and sizes come from an untrusted program: memory is only reached through `AddressSpace`, and
the crate refuses unchecked arithmetic outside the tests.
