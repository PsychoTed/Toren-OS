// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the compiler expects from a C library: `memcpy` and its relatives. A program that is built with SSE
//! (ADR-0060) has a target with an operating system, where Rust does not bring them. In assembly, because the
//! compiler would turn a loop into a call of the same function.

/// `$name!("memcpy")` is the name of the symbol.
macro_rules! define {
    ($name:ident) => {
        core::arch::global_asm!(
            concat!(".type ", $name!("memcpy"), ",@function"),
            concat!(".type ", $name!("memmove"), ",@function"),
            concat!(".type ", $name!("memset"), ",@function"),
            concat!(".type ", $name!("memcmp"), ",@function"),
            concat!(".type ", $name!("bcmp"), ",@function"),
            concat!(".global ", $name!("memcpy")),
            concat!(".global ", $name!("memmove")),
            concat!(".global ", $name!("memset")),
            concat!(".global ", $name!("memcmp")),
            concat!(".global ", $name!("bcmp")),
            // Up to 32 bytes: all is read before anything is written, so the two may overlap.
            concat!($name!("memmove"), ":"),
            "mov rax, rdi",
            "sub rax, rsi",
            "cmp rdx, 32",
            "jbe 20f",
            // Forwards, unless the target begins inside the source.
            "cmp rax, rdx",
            "jae 20f",
            "mov rax, rdi",
            "std",
            "lea rdi, [rdi + rdx - 8]",
            "lea rsi, [rsi + rdx - 8]",
            "mov rcx, rdx",
            "shr rcx, 3",
            "rep movsq",
            "add rdi, 7",
            "add rsi, 7",
            "mov ecx, edx",
            "and ecx, 7",
            "rep movsb",
            "cld",
            "ret",
            concat!($name!("memcpy"), ":"),
            "20:",
            "mov rax, rdi",
            "cmp rdx, 16",
            "jae 21f",
            "cmp edx, 8",
            "jae 22f",
            "cmp edx, 4",
            "jae 23f",
            "test edx, edx",
            "je 24f",
            // One to three: the first, the middle and the last.
            "movzx ecx, byte ptr [rsi]",
            "movzx r8d, byte ptr [rsi + rdx - 1]",
            "mov r9, rdx",
            "shr r9, 1",
            "movzx r10d, byte ptr [rsi + r9]",
            "mov [rdi], cl",
            "mov [rdi + r9], r10b",
            "mov [rdi + rdx - 1], r8b",
            "24:",
            "ret",
            "23:",
            "mov ecx, [rsi]",
            "mov r8d, [rsi + rdx - 4]",
            "mov [rdi], ecx",
            "mov [rdi + rdx - 4], r8d",
            "ret",
            "22:",
            "mov rcx, [rsi]",
            "mov r8, [rsi + rdx - 8]",
            "mov [rdi], rcx",
            "mov [rdi + rdx - 8], r8",
            "ret",
            "21:",
            "cmp rdx, 32",
            "ja 25f",
            "movups xmm0, [rsi]",
            "movups xmm1, [rsi + rdx - 16]",
            "movups [rdi], xmm0",
            "movups [rdi + rdx - 16], xmm1",
            "ret",
            "25:",
            "mov rcx, rdx",
            "rep movsb",
            "ret",
            concat!($name!("memset"), ":"),
            "mov r8, rdi",
            "mov eax, esi",
            "mov rcx, rdx",
            "rep stosb",
            "mov rax, r8",
            "ret",
            concat!($name!("bcmp"), ":"),
            concat!($name!("memcmp"), ":"),
            "xor ecx, ecx",
            // Eight at a time as long as they are equal.
            "26:",
            "lea r8, [rcx + 8]",
            "cmp r8, rdx",
            "ja 27f",
            "mov rax, [rdi + rcx]",
            "cmp rax, [rsi + rcx]",
            "jne 27f",
            "mov rcx, r8",
            "jmp 26b",
            "27:",
            "cmp rcx, rdx",
            "jae 28f",
            "movzx eax, byte ptr [rdi + rcx]",
            "movzx r8d, byte ptr [rsi + rcx]",
            "inc rcx",
            "sub eax, r8d",
            "je 27b",
            "ret",
            "28:",
            "xor eax, eax",
            "ret",
        );
    };
}

#[cfg(toren)]
macro_rules! real {
    ($name:literal) => {
        $name
    };
}
#[cfg(toren)]
define!(real);
// Rust's `alloc` for this target could unwind and names these. A panic ends our programs instead.
#[cfg(toren)]
core::arch::global_asm!(
    ".global rust_eh_personality",
    ".global _Unwind_Resume",
    "rust_eh_personality:",
    "_Unwind_Resume:",
    "ud2",
);

#[cfg(test)]
mod tests {
    extern crate std;
    use proptest::prelude::*;
    use std::vec::Vec;

    macro_rules! for_test {
        ($name:literal) => {
            concat!("toren_test_", $name)
        };
    }
    define!(for_test);

    unsafe extern "C" {
        fn toren_test_memcpy(to: *mut u8, from: *const u8, len: usize) -> *mut u8;
        fn toren_test_memmove(to: *mut u8, from: *const u8, len: usize) -> *mut u8;
        fn toren_test_memset(to: *mut u8, value: i32, len: usize) -> *mut u8;
        fn toren_test_memcmp(a: *const u8, b: *const u8, len: usize) -> i32;
    }

    /// Lengths around every branch, and some long ones.
    fn len() -> impl Strategy<Value = usize> {
        prop_oneof![0..70usize, 0..5000usize]
    }

    proptest! {
        #[test]
        fn like_those_of_the_system(
            seed in any::<u64>(), len in len(), from in 0..70usize, to in 0..70usize, value in any::<i32>(),
        ) {
            let before: Vec<u8> = (0..len + 140)
                .map(|i| (seed.rotate_left(i as u32) as u8).wrapping_mul(i as u8 | 1))
                .collect();
            let mut wanted = before.clone();
            wanted.copy_within(from..from + len, to);
            let mut buf = before.clone();
            let at = buf.as_mut_ptr();
            // SAFETY: both ranges are inside `buf`.
            let result = unsafe { toren_test_memmove(at.add(to), at.add(from), len) };
            prop_assert_eq!(result, at.wrapping_add(to));
            prop_assert_eq!(&buf, &wanted);

            // SAFETY: the source is `before`, a memory of its own.
            unsafe { toren_test_memcpy(at.add(to), before.as_ptr().add(from), len) };
            wanted.copy_from_slice(&buf);
            prop_assert_eq!(&buf[to..to + len], &before[from..from + len]);

            wanted[to..to + len].fill(value as u8);
            // SAFETY: inside `buf`.
            let result = unsafe { toren_test_memset(at.add(to), value, len) };
            prop_assert_eq!(result, at.wrapping_add(to));
            prop_assert_eq!(&buf, &wanted);
        }

        #[test]
        fn comparing(seed in any::<u64>(), len in len(), at in 0..5000usize, change in any::<u8>()) {
            let a: Vec<u8> = (0..len).map(|i| seed.rotate_left(i as u32) as u8).collect();
            let mut b = a.clone();
            if let Some(byte) = b.get_mut(at) {
                *byte ^= change;
            }
            // SAFETY: both have `len` bytes.
            let order = unsafe { toren_test_memcmp(a.as_ptr(), b.as_ptr(), len) };
            prop_assert_eq!(order.cmp(&0), a.cmp(&b));
        }
    }
}
