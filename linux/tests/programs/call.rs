// SPDX-License-Identifier: MIT OR Apache-2.0

//! System calls without the C library, for the programs that print every answer.

use std::arch::asm;

pub fn call(number: usize, args: [usize; 6]) -> isize {
    let result;
    // SAFETY: the program only passes addresses it can lose.
    unsafe {
        asm!("syscall", inlateout("rax") number => result, in("rdi") args[0], in("rsi") args[1],
            in("rdx") args[2], in("r10") args[3], in("r8") args[4], in("r9") args[5],
            out("rcx") _, out("r11") _);
    }
    result
}

#[allow(unused_macros)]
macro_rules! show {
    ($what:literal, $number:expr $(, $arg:expr)*) => {{
        #[allow(unused_mut)]
        let mut args = [0usize; 6];
        let given: &[usize] = &[$($arg),*];
        args[..given.len()].copy_from_slice(given);
        println!("{}: {}", $what, $crate::call::call($number, args));
    }};
}
