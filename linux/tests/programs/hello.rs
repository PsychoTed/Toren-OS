// SPDX-License-Identifier: MIT OR Apache-2.0

//! A C program in all but the syntax: musl's startup code calls `main`, which uses `printf`.

#![no_main]

use std::ffi::{c_char, c_int};

unsafe extern "C" {
    fn printf(format: *const c_char, ...) -> c_int;
    fn getenv(name: *const c_char) -> *const c_char;
}

#[unsafe(no_mangle)]
extern "C" fn main(argc: c_int, argv: *const *const c_char) -> c_int {
    // SAFETY: the formats match the arguments, and `argv` has `argc` strings.
    unsafe {
        printf(c"hello, %d arguments, a third is %.6f\n".as_ptr(), argc, f64::from(argc) / 9.0);
        for i in 0..argc as usize {
            printf(c"%zu: %s\n".as_ptr(), i, *argv.add(i));
        }
        let greeting = getenv(c"GREETING".as_ptr());
        let greeting = if greeting.is_null() { c"no greeting".as_ptr() } else { greeting };
        printf(c"%s\n".as_ptr(), greeting);
    }
    7
}
