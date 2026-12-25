// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the compiler expects from a C library: `memcpy` and its relatives. Rust's own for a target without an
//! operating system start with up to three `rep` instructions, 15 to 30 ns even for one byte. A program that is
//! built with SSE (ADR-0060) has a target where Rust brings none. In assembly, because the compiler would turn a
//! loop into a call of the same function, and without SSE, which most of our programs may not use.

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
            concat!($name!("memmove"), ":"),
            // Forwards, unless the target begins inside the source.
            "mov rax, rdi",
            "sub rax, rsi",
            "cmp rax, rdx",
            "jae 20f",
            "cmp rdx, 16",
            "jbe 20f",
            "mov rax, rdi",
            // Backwards, 16 bytes at a time. The first 16 are read before anything is written.
            "mov r8, [rsi]",
            "mov r9, [rsi + 8]",
            "19:",
            "mov rcx, [rsi + rdx - 8]",
            "mov r10, [rsi + rdx - 16]",
            "mov [rdi + rdx - 8], rcx",
            "mov [rdi + rdx - 16], r10",
            "sub rdx, 16",
            "cmp rdx, 16",
            "ja 19b",
            "mov [rdi], r8",
            "mov [rdi + 8], r9",
            "ret",
            concat!($name!("memcpy"), ":"),
            "20:",
            "mov rax, rdi",
            "cmp rdx, 16",
            "ja 21f",
            // Up to 16 bytes: all is read before anything is written, so the two may overlap.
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
            "cmp rdx, 512",
            "ja 25f",
            // 16 bytes at a time. The last 16 are read before anything is written.
            "mov r8, [rsi + rdx - 16]",
            "mov r9, [rsi + rdx - 8]",
            "lea rcx, [rdx - 1]",
            "and ecx, -16",
            "add rsi, rcx",
            "lea r11, [rdi + rcx]",
            "neg rcx",
            "26:",
            "mov rdi, [rsi + rcx]",
            "mov r10, [rsi + rcx + 8]",
            "mov [r11 + rcx], rdi",
            "mov [r11 + rcx + 8], r10",
            "add rcx, 16",
            "jne 26b",
            "mov [rax + rdx - 16], r8",
            "mov [rax + rdx - 8], r9",
            "ret",
            // Long: whole words if both start at one, which is quick on every processor. If they do not, only
            // `movsb` is quick, and only on those that say so (ERMS).
            "25:",
            "mov ecx, edi",
            "or ecx, esi",
            "test cl, 7",
            "jne 27f",
            "mov rcx, rdx",
            "shr rcx, 3",
            "rep movsq",
            "and edx, 7",
            "27:",
            "mov rcx, rdx",
            "rep movsb",
            "ret",
            concat!($name!("memset"), ":"),
            "mov rax, rdi",
            "movzx ecx, sil",
            "movabs r8, 0x0101010101010101",
            "imul r8, rcx",
            "cmp rdx, 16",
            "ja 31f",
            "cmp edx, 8",
            "jae 32f",
            "cmp edx, 4",
            "jae 33f",
            "test edx, edx",
            "je 34f",
            "mov [rdi], cl",
            "mov [rdi + rdx - 1], cl",
            "shr rdx, 1",
            "mov [rdi + rdx], cl",
            "34:",
            "ret",
            "33:",
            "mov [rdi], r8d",
            "mov [rdi + rdx - 4], r8d",
            "ret",
            "32:",
            "mov [rdi], r8",
            "mov [rdi + rdx - 8], r8",
            "ret",
            "31:",
            "mov [rdi + rdx - 16], r8",
            "mov [rdi + rdx - 8], r8",
            "cmp rdx, 512",
            "ja 35f",
            "lea rcx, [rdx - 1]",
            "and ecx, -16",
            "36:",
            "mov [rdi + rcx - 16], r8",
            "mov [rdi + rcx - 8], r8",
            "sub ecx, 16",
            "jne 36b",
            "ret",
            // Whole words from the first one inside.
            "35:",
            "mov [rdi], r8",
            "lea rcx, [rdi + rdx]",
            "add rdi, 7",
            "and rdi, -8",
            "sub rcx, rdi",
            "shr rcx, 3",
            "mov rdx, rax",
            "mov rax, r8",
            "rep stosq",
            "mov rax, rdx",
            "ret",
            concat!($name!("bcmp"), ":"),
            concat!($name!("memcmp"), ":"),
            "xor ecx, ecx",
            // 32, then 8 at a time as long as they are equal.
            "sub rdx, 32",
            "jb 45f",
            "44:",
            "mov rax, [rdi + rcx]",
            "mov r8, [rdi + rcx + 8]",
            "mov r9, [rdi + rcx + 16]",
            "mov r10, [rdi + rcx + 24]",
            "xor rax, [rsi + rcx]",
            "xor r8, [rsi + rcx + 8]",
            "xor r9, [rsi + rcx + 16]",
            "xor r10, [rsi + rcx + 24]",
            "or rax, r8",
            "or r9, r10",
            "or rax, r9",
            "jne 45f",
            "add rcx, 32",
            "cmp rcx, rdx",
            "jbe 44b",
            "45:",
            "add rdx, 32",
            "41:",
            "lea r8, [rcx + 8]",
            "cmp r8, rdx",
            "ja 42f",
            "mov rax, [rdi + rcx]",
            "cmp rax, [rsi + rcx]",
            "jne 42f",
            "mov rcx, r8",
            "jmp 41b",
            "42:",
            "cmp rcx, rdx",
            "jae 43f",
            "movzx eax, byte ptr [rdi + rcx]",
            "movzx r8d, byte ptr [rsi + rcx]",
            "inc rcx",
            "sub eax, r8d",
            "je 42b",
            "ret",
            "43:",
            "xor eax, eax",
            "ret",
        );
    };
}

#[cfg(not(test))]
macro_rules! real {
    ($name:literal) => {
        $name
    };
}
#[cfg(not(test))]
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
        prop_oneof![0..70usize, 480..540usize, 0..5000usize]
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
