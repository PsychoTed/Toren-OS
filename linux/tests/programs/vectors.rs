// SPDX-License-Identifier: MIT OR Apache-2.0

//! The registers of AVX: each thread has its own, whatever the others, a handler and a copy of the process do.

use std::arch::asm;
use std::ffi::{c_int, c_void};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// musl's and glibc's `struct sigaction`.
#[repr(C)]
struct Action {
    handler: usize,
    mask: [u64; 16],
    flags: c_int,
    restorer: usize,
}

unsafe extern "C" {
    fn sigaction(signal: c_int, new: *const Action, old: *mut c_void) -> c_int;
    fn waitpid(pid: c_int, status: *mut c_int, options: c_int) -> c_int;
    fn _exit(status: c_int) -> !;
}

const YIELD: usize = 24;
const GETPID: usize = 39;
const TKILL: usize = 200;
const SIGUSR1: c_int = 10;
const SA_SIGINFO: c_int = 4;
/// Where a context points to the saved registers, and where those have the upper halves.
const EXTENDED: usize = 224;
const UPPER: usize = 576;

type Registers = [[u64; 4]; 16];

fn values(seed: u64) -> Registers {
    std::array::from_fn(|i| {
        std::array::from_fn(|k| {
            (seed << 32 | (i * 4 + k + 1) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        })
    })
}

/// Fill all registers, make a system call, and see what is in them.
///
/// # Safety
/// The call must leave this program's memory alone.
#[target_feature(enable = "avx")]
unsafe fn across(values: &Registers, call: usize, args: [usize; 2]) -> (Registers, isize) {
    let mut out = [[0; 4]; 16];
    let result;
    macro_rules! each {
        ($($i:literal $r:tt)*) => {
            // SAFETY: both places have room for all of them, and the caller answers for the system call.
            unsafe {
                asm!(
                    $(concat!("vmovdqu ymm", $i, ", [r12 + 32 * ", $i, "]"),)*
                    "syscall",
                    $(concat!("vmovdqu [r13 + 32 * ", $i, "], ymm", $i),)*
                    "vzeroupper",
                    in("r12") values, in("r13") &mut out, inlateout("rax") call as isize => result,
                    in("rdi") args[0], in("rsi") args[1], out("rcx") _, out("r11") _,
                    $(out($r) _,)*
                )
            }
        };
    }
    each!("0" "ymm0" "1" "ymm1" "2" "ymm2" "3" "ymm3" "4" "ymm4" "5" "ymm5" "6" "ymm6" "7" "ymm7" "8" "ymm8" "9" "ymm9" "10" "ymm10" "11" "ymm11" "12" "ymm12" "13" "ymm13" "14" "ymm14" "15" "ymm15");
    (out, result)
}

/// Destroys every register, and changes the saved ymm3.
extern "C" fn handler(_: c_int, _: *const c_void, context: *const u8) {
    // SAFETY: Linux passes the structure, with a state that has the upper halves here, where the processor has them.
    unsafe {
        let extended = context.add(EXTENDED).cast::<*mut u8>().read();
        let parts = extended.add(512).cast::<u64>().read();
        println!("  saved with the upper halves: {}", parts & 4 != 0);
        let all = across(&values(99), GETPID, [0; 2]).0;
        assert!(all == values(99));
        extended
            .add(UPPER + 16 * 3)
            .cast::<[u64; 2]>()
            .write([7, 8]);
    }
}

fn main() {
    if !is_x86_feature_detected!("avx") {
        println!("no AVX");
        return;
    }
    let info = std::fs::read_to_string("/proc/cpuinfo").unwrap();
    println!(
        "listed: {}",
        info.split_whitespace().any(|flag| flag == "avx")
    );

    static DONE: AtomicBool = AtomicBool::new(false);
    let threads: Vec<_> = (1..=4)
        .map(|seed| {
            std::thread::spawn(move || {
                let want = values(seed);
                let mut good = true;
                while !DONE.load(Relaxed) {
                    // SAFETY: it only gives up the processor.
                    good &= unsafe { across(&want, YIELD, [0; 2]) }.0 == want;
                }
                good
            })
        })
        .collect();
    std::thread::sleep(std::time::Duration::from_millis(500));
    DONE.store(true, Relaxed);
    println!(
        "threads: {:?}",
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    );

    let action = Action {
        handler: handler as *const () as usize,
        mask: [0; 16],
        flags: SA_SIGINFO,
        restorer: 0,
    };
    // SAFETY: a valid action.
    assert_eq!(unsafe { sigaction(SIGUSR1, &action, null_mut()) }, 0);
    let mut want = values(5);
    // SAFETY: the signal comes to this thread, whose handler is the one above.
    let got = unsafe {
        across(
            &want,
            TKILL,
            [std::process::id() as usize, SIGUSR1 as usize],
        )
    }
    .0;
    want[3][2..].copy_from_slice(&[7, 8]);
    println!("after a handler: {}", got == want);

    let want = values(6);
    // The child only compares and ends.
    const FORK: usize = 57;
    // SAFETY: a copy of the process, as the C library makes it. The child ends without using it again.
    let (got, child) = unsafe { across(&want, FORK, [0; 2]) };
    if child == 0 {
        // SAFETY: nothing of this process is needed any more.
        unsafe { _exit(if got == want { 42 } else { 1 }) };
    }
    let mut status = 0;
    // SAFETY: the place for the status is valid.
    unsafe { waitpid(child as c_int, &mut status, 0) };
    println!("parent: {}, child: {}", got == want, status >> 8);
}
