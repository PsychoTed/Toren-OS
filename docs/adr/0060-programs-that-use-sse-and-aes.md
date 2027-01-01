# ADR-0060: Programs that use SSE and the processor's AES

- **Status:** Decided (John, 2026-12-24)
- **Type:** Build, performance, dependencies
- **Supplements:** [ADR-0001](0001-stable-rust.md) (stable Rust), [ADR-0059](0059-tls-for-programs.md) (cryptography for TLS)
- **Date:** 2026-12-24

## Context

Toren's programs are built for `x86_64-unknown-none`. That target is made for kernels: the compiler may not use SSE.
Programs may since ABI 0.45, but none of ours did. The cryptography crates see the same target and choose their software
versions, because `cpufeatures` answers "no" to everything where there is no operating system. So the disk was
encrypted without the processor's AES (DOS-269, [#873](https://github.com/PsychoTed/Toren-OS/issues/873)).

Rust also warns (`x86_softfloat_sse`, [rust#117938](https://github.com/rust-lang/rust/issues/117938)) that a later version refuses crates that turn on SSE for single functions on
this target. `aes`, `argon2`, `blake3`, `polyval` and `sha2` do.

Measured on one core of an x86 cloud machine with the real `tfs` code, a pool in memory, 512 KiB in pieces of 16 KiB, best of 30, without AVX:

| | `x86_64-unknown-none` | this decision |
|---|---|---|
| Encrypted, read | 110 MB/s | 834 MB/s |
| Encrypted, write | 108 MB/s | 1,004 MB/s |
| Not encrypted, read | 526 MB/s | 1,030 MB/s |
| Not encrypted, write | 672 MB/s | 1,318 MB/s |

Not measured on Toren on real hardware yet.

The desktop gains little: the same comparison gave 0 to 10 % for a window full of text, the blur behind the menu, a half
transparent circle and the wallpaper's PNG.

## Decision

1. **A program that gains from it is built for `x86_64-unknown-linux-musl`,** which Rust ships ready made with SSE2. Nothing of Linux
   comes along: no C library is linked, so a program that would need one does not link at all. The start code, the system calls and
   the loader are the same as before. `--cfg toren` tells our code that it is built for Toren.
2. **First `tfs-server` only.** The Makefile has the list (`SSE_PROGRAMS`).
   *2026-12-28:* the app Music too (`SSE_APPS`): 125 seconds of MP3 take 0.25 s of one core with SSE and 10.2 s without.
   *2027-01-01:* the installer too: it encrypts 2 GB when Wine comes with Toren.
3. **`linux-runtime` never.** It works between a Linux program and the kernel, and Linux keeps the SSE registers in a system call. CI
   checks that it uses none.
4. **The kernel stays as it is,** without SSE.
5. **`libtoren` brings `memcpy`, `memmove`, `memset`, `memcmp` and `bcmp`,** which Rust expects from a C library on such a target
   (`user/libtoren/src/mem.rs`). They are compared with Rust's own on the host.
6. **We carry a patch of `polyval` 0.7.3.** It asks for AVX, which Toren does not give programs, though it only needs `pclmulqdq`. Without the patch an
   encrypted read reaches 250 MB/s. Its own tests, with the vectors of RFC 8452, run in CI on our copy. It goes away when
   Toren has AVX or upstream drops the condition.

## Alternatives considered

- **A target of our own** (a JSON file with `-Zbuild-std`): tried, and just as fast. Honest about what the program is, but it needs switches that stable
  Rust does not allow, which ADR-0001 rules out. It comes back with a standard library for Toren.
- **Only the cryptography as a library of its own** for another target, behind C functions: more unsafe code and a build of
  its own, for less.
- **AVX for programs** (XSAVE in the kernel): makes the patch of `polyval` unnecessary, and is worth more for other programs. It does not
  help without this decision.

## Consequences and accepted drawbacks

- `target_os` is `linux` in these programs. A crate that then makes Linux system calls without the C library would get wrong answers from Toren.
  So what a program on the list depends on has to be looked at. For `tfs-server` it is only cryptography and a memory allocator.
  For Music it is the toolkit with its text libraries and the MP3 decoder, all without a standard library.
- Two builds of the crates that programs on both sides use.
- The software AES that is used today takes the same time for all data, so this is about speed, not about a hole that is closed.
- `ring` needs a target with SSE2 and might build for this one, which matters for [#857](https://github.com/PsychoTed/Toren-OS/issues/857). Not tried.

## Later

- The cryptography for TLS.
- ARM: `cpufeatures` finds nothing there either, so AES is software on a Raspberry Pi 5 too, whose processor has instructions for it. The same way is
  open with `aarch64-unknown-linux-musl`.
