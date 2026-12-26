// The self-tests' user programs for aarch64: the same steps, exit codes and symbols as the x86-64
// ones in usertest.rs, which describe them. Copied to CODE in a process of their own.
//
// A system call takes its number in x8 and arguments in x0-x5. Status and value come back in x0
// and x1, and every other register is as it was. x28 counts the steps: a program that finds
// something wrong exits with it (label 7).

.section .rodata.toren_usertest,"a"

.macro program name
.balign 8
.global toren_ut_\name\()_start
toren_ut_\name\()_start:
.endm
.macro done name
.global toren_ut_\name\()_end
toren_ut_\name\()_end:
.endm
// Any constant. Not `ldr =`: the assembler shares those between the programs.
.macro load reg, value
movz \reg, #((\value) & 0xffff)
movk \reg, #((\value) >> 16 & 0xffff), lsl #16
movk \reg, #((\value) >> 32 & 0xffff), lsl #32
movk \reg, #((\value) >> 48 & 0xffff), lsl #48
.endm
.macro sys nr, a, b, c, d, e
.ifnb \a
mov x0, \a
.endif
.ifnb \b
mov x1, \b
.endif
.ifnb \c
mov x2, \c
.endif
.ifnb \d
mov x3, \d
.endif
.ifnb \e
mov x4, \e
.endif
mov x8, #\nr
svc #0
.endm
.macro want status, value
cmp x0, #\status
b.ne 7f
.ifnb \value
cmp x1, #\value
b.ne 7f
.endif
.endm
.macro step
add x28, x28, #1
.endm
.macro passed_or_failed
mov x28, #42
7: sys 1, x28
udf #0
.endm

program exit42
    load x19, 0x1111222233334444
    load x9, 0x5555666677778888
    load x18, 0x9999aaaabbbbcccc
    mov x30, #0x77
    mov x20, sp
    mov x21, #5
    mov x28, #1
2:  sys 2
    want 0
    subs x21, x21, #1
    b.ne 2b
    sys 0
    want 0
    load x2, {expected_abi}
    cmp x1, x2
    b.ne 7f
    load x2, 0x1111222233334444
    cmp x19, x2
    b.ne 7f
    load x2, 0x5555666677778888
    cmp x9, x2
    b.ne 7f
    load x2, 0x9999aaaabbbbcccc
    cmp x18, x2
    b.ne 7f
    cmp x30, #0x77
    b.ne 7f
    mov x2, sp
    cmp x20, x2
    b.ne 7f
    // An unknown call.
    sys 0xffff
    want 9
    passed_or_failed
done exit42

program spin
    load x9, 40000000
2:  subs x9, x9, #1
    b.ne 2b
    sys 1, #7
    udf #0
done spin

// Errors that end the program, not the kernel.
.global toren_ut_daif, toren_ut_sysreg, toren_ut_counter, toren_ut_cache, toren_ut_hvc, toren_ut_brk
.global toren_ut_ud, toren_ut_kread, toren_ut_wcode, toren_ut_xstack, toren_ut_faults_end
toren_ut_daif: msr daifset, #2
toren_ut_sysreg: mrs x0, sctlr_el1
toren_ut_counter: mrs x0, cntpct_el0
toren_ut_cache: ic ivau, x0
toren_ut_hvc: hvc #0
toren_ut_brk: brk #0
toren_ut_ud: udf #0
toren_ut_kread: mov x0, #0xffffffff80000000
    ldr x0, [x0]
toren_ut_wcode: adr x0, .
    str wzr, [x0]
toren_ut_xstack: str wzr, [sp, #-16]!
    mov x0, sp
    br x0
toren_ut_faults_end:

program threxit
    mov x28, #1
    sys 4, #0x20000000, #65536, #1
    want 0
    sys 4, #0x30000000, #4096, #1
    want 0
    mov x19, #0x4000
    movk x19, #0x2000, lsl #16
    mov x20, #3
    adr x21, 4f
2:  sys 6, x21, x19, #0
    want 0
    add x19, x19, #0x4000
    subs x20, x20, #1
    b.ne 2b
    mov x20, #3
5:  sys 2
    subs x20, x20, #1
    b.ne 5b
    mov x19, #0x30000000
    mov w0, #1
    stlr w0, [x19]
    sys 8
    udf #0
4:  mov x19, #0x30000000
6:  yield
    ldar w0, [x19]
    cbz w0, 6b
    sys 8
7:  sys 1, #1
    udf #0
done threxit

program io
    mov x28, #11
    adr x19, 8f
    sys 3, x19, #6
    want 0, 6
    step
    sys 3, #0xffffffff80000000, #4
    want 5
    step
    sys 3, #0x10000000, #4
    want 5
    step
    sys 3, #0, #1
    want 5
    step
    sys 3, #-16, #32
    want 5
    step
    sys 3, x19, #0x100000
    want 5
    step
    // From the text and 4000 bytes on: the next page is not mapped.
    sys 3, x19, #4000
    want 5
    step
    adr x20, 9f
    sys 3, x20, #2
    want 5
    step
    sys 7
    want 0
    cbz x1, 7f
    mov x21, x1
    sys 7
    cmp x1, x21
    b.lo 7f
    passed_or_failed
8:  .ascii "hello\n"
9:  .byte 0xC3, 0x28
.balign 4
done io

program mem
    mov x28, #21
    mov x19, #0x10000000
    mov x20, #0x11000000
    sys 4, x19, #8192, #1
    want 0, 2
    step
    load x9, 0x12345678
    str x9, [x19, #0x1ff8]
    ldr x10, [x19, #0x1ff8]
    cmp x9, x10
    b.ne 7f
    step
    // W+X, only X, an unknown flag, an unaligned address, too large.
    sys 4, x20, #4096, #3
    want 10
    step
    sys 4, x20, #4096, #2
    want 9
    step
    sys 4, x20, #4096, #8
    want 5
    step
    add x9, x20, #16
    sys 4, x9, #4096, #1
    want 5
    step
    mov x9, #0x10000000000
    sys 4, x20, x9, #1
    want 4
    step
    // Ranges and counts that cannot be represented (DOS-070, DOS-229).
    sys 4, #-4096, #4096, #1
    want 5
    sys 5, x19, #-4096
    want 5
    sys 21, #-1
    want 4
    sys 24, #0, x19, #-1
    want 5
    sys 23, #0, x19, #-1
    want 5
    sys 32, #0, x19, #-1
    want 5
    sys 39, #0, x19, #-1
    want 5
    mov x5, #0
    sys 36, x19, #-1, #0, #0, #0
    want 5
    sys 42, #0, #1, x19, #-1, #0
    want 5
    step
    // Overlaps on its second page: all or nothing.
    sub x21, x19, #4096
    sys 4, x21, #8192, #1
    want 5
    sys 3, x21, #1
    want 5
    step
    sys 5, x19, #8192
    want 0, 2
    add x9, x19, #4096
    sys 3, x9, #1
    want 5
    step
    // A thread, first with an unaligned stack.
    mov x22, #0x20000000
    sys 4, x22, #16384, #1
    want 0
    adr x23, 5f
    load x9, 0x20003ff1
    sys 6, x23, x9, x22
    want 5
    step
    load x9, 0x20004000
    sys 6, x23, x9, x22
    want 0
    // Wait for it at most 10 s.
    sys 7
    load x9, 10000000000
    add x24, x1, x9
2:  ldar x9, [x22]
    cmp x9, #0x55
    b.eq 3f
    sys 2
    sys 7
    cmp x1, x24
    b.lo 2b
    b 7f
3:  step
    // A thread that spins forever: `exit` must end it too.
    adr x23, 6f
    load x9, 0x20002000
    sys 6, x23, x9, #0
    want 0
    passed_or_failed
5:  mov x9, #0x55
    stlr x9, [x0]
    sys 8
    udf #0
6:  b 6b
done mem

program dwoom
    mov x28, #1
    mov x19, #0x10000000
    sys 4, x19, #4096, #1
    want 0
    step
    sys 3, x19, #3001
    want 4, 0
    step
    sys 3, x19, #3001
    want 0, 3001
    passed_or_failed
done dwoom

program tblom
    mov x28, #1
    mov x19, #0x10000000
    mov x20, #0x4000000000
    sys 4, x19, #4096, #1
    want 0
    mov x9, #1
    stlr x9, [x19]
    step
    load x21, 200000
2:  ldar x9, [x19]
    cmp x9, #2
    b.eq 3f
    sys 2
    subs x21, x21, #1
    b.ne 2b
    b 7f
3:  step
    sys 4, x20, #4096, #1
    want 4, 0
    step
    sys 3, x20, #1
    want 5
    step
    sys 4, x20, #4096, #1
    want 0, 1
    str x9, [x20]
    passed_or_failed
done tblom

// TPIDR_EL0 per thread: through `thread_set_base`, and written by the program itself, which
// aarch64 allows. There is no second register: `which` = 1 is refused.
program tls
    mov x28, #1
    mov x19, #0x10000000
    sys 4, x19, #12288, #1
    want 0
    mov x20, #0x20000000
    sys 4, x20, #16384, #1
    want 0
    step
    mrs x9, tpidr_el0
    cbnz x9, 7f
    sys 9, #0, x19
    want 0
    mrs x9, tpidr_el0
    cmp x9, x19
    b.ne 7f
    step
    sys 9, #1, x19
    want 5
    sys 9, #2, #0
    want 5
    sys 9, #0, #0x800000000000
    want 5
    sys 9, #0, #0xffffffff80000000
    want 5
    sys 9, #0, #-1
    want 5
    mrs x9, tpidr_el0
    cmp x9, x19
    b.ne 7f
    step
    // From here on a value only this program wrote.
    add x23, x19, #0x123
    msr tpidr_el0, x23
    adr x21, 5f
    add x22, x20, #0x4000
    sys 6, x21, x22, #0
    want 0
    step
    sys 7
    load x9, 10000000000
    add x24, x1, x9
2:  mrs x9, tpidr_el0
    cmp x9, x23
    b.ne 7f
    ldr x9, [x19, #0x2000]
    cmp x9, #0x55
    b.eq 3f
    cbnz x9, 7f
    mov x9, #2000
4:  subs x9, x9, #1
    b.ne 4b
    sys 2
    sys 7
    cmp x1, x24
    b.lo 2b
    b 7f
3:  passed_or_failed
    // The thread: starts at 0.
5:  mov x19, #0x10000000
    mov x25, #0xbad
    mrs x9, tpidr_el0
    cbnz x9, 6f
    add x20, x19, #0x1000
    sys 9, #0, x20
    cbnz x0, 6f
    mov x21, #200
8:  mrs x9, tpidr_el0
    cmp x9, x20
    b.ne 6f
    mov x9, #2000
4:  subs x9, x9, #1
    b.ne 4b
    sys 2
    subs x21, x21, #1
    b.ne 8b
    mov x25, #0x55
6:  str x25, [x19, #0x2000]
    sys 8
    udf #0
done tls

program caps
    mov x28, #21
    sys 14
    want 0
    mov x19, x1
    step
    sys 13, x19
    want 0
    load x9, 0x101000000F0
    cmp x1, x9
    b.ne 7f
    step
    sys 10, x19, #0x40, #0
    want 0
    mov x20, x1
    step
    sys 10, x20, #0x80, #0
    want 2
    step
    sys 10, x20, #0x40, #1
    want 2
    step
    sys 10, x19, #0x100, #0
    want 5
    step
    load x9, 0x100000040
    sys 10, x19, x9, #0
    want 5
    step
    sys 10, x19, #0x40, #4
    want 5
    step
    sys 13, #0
    want 1
    step
    orr x9, x19, #0x100000000
    sys 13, x9
    want 1
    step
    eor x9, x19, #0x10000
    sys 13, x9
    want 1
    step
    sys 11, x20
    want 2
    step
    sys 11, x19
    want 0, 1
    step
    sys 13, x20
    want 3
    sys 10, x20, #0x40, #0
    want 3
    step
    sys 12, x20
    want 0
    sys 13, x20
    want 1
    step
    // 36: notifications, and an endpoint where something else is asked for.
    sys 18
    want 0
    mov x20, x1
    sys 19, x20, #2
    want 0
    sys 19, x20, #4
    want 0
    sys 20, x20, #0
    want 0, 6
    sys 20, x20, #0
    want 6
    // Without bits nothing arrives.
    sys 19, x20, #0
    want 0
    sys 20, x20, #0
    want 6
    sys 20, x19, #0
    want 2
    sys 12, x20
    want 0
    sys 22, x19, #0x10000000, #0, #0, #0
    want 2
    sys 23, x19, #0x10000000, #24
    want 2
    sys 24, x19, #0x10000000, #1
    want 2
    mov x8, #0xffffffff
    svc #0
    want 9
    step
    // 37: endpoints until NO_MEMORY: all of the budget but the one it has.
    mov x21, #0
2:  sys 14
    cbnz x0, 3f
    add x21, x21, #1
    cmp x21, #{budget}
    b.lo 2b
    b 7f
3:  want 4
    cmp x21, #{budget} - 1
    b.ne 7f
    step
    sys 12, x19
    want 0
    sys 14
    want 0
    sys 14
    want 4
    passed_or_failed
done caps

// The descriptor is at 0x1000_0000 (x19): data, length (8), capacity (12), capabilities (16),
// their number (32), reserved or the reply capacity (36). The data is at 0x1000_0100.
.macro message handle, pages
    mov \handle, x0
    mov x28, #21
    mov x19, #0x10000000
    sys 4, x19, #\pages, #1
    want 0
    step
    add x9, x19, #0x100
    str x9, [x19]
    mov w9, #64
    str w9, [x19, #12]
.endm

program ipcsrv
    message x20, 4096
2:  str wzr, [x19, #8]
    mov w9, #64
    str w9, [x19, #12]
    str xzr, [x19, #32]
    sys 16, x20, x19, #-1
    want 0
    mov x21, x1
    ldr w9, [x19, #8]
    cmp w9, #1
    b.ne 3f
    ldrb w9, [x19, #0x100]
    cmp w9, #0x71
    b.eq 8f
3:  ldr w9, [x19, #36]
    cmp w9, #64
    b.ne 7f
    str wzr, [x19, #36]
    ldr x9, [x19, #0x100]
    add x9, x9, #1
    str x9, [x19, #0x100]
    sys 17, x21, x19
    want 0
    b 2b
8:  passed_or_failed
done ipcsrv

program ipccli
    message x20, 4096
    mov x21, #0
2:  mov w9, #8
    str w9, [x19, #8]
    str x21, [x19, #0x100]
    sys 15, x20, x19, #-1
    want 0
    ldr w9, [x19, #8]
    cmp w9, #8
    b.ne 7f
    add x21, x21, #1
    ldr x9, [x19, #0x100]
    cmp x9, x21
    b.ne 7f
    cmp x21, #100
    b.lo 2b
    step
    // 23: a nonzero reserved field.
    mov w9, #1
    str w9, [x19, #36]
    sys 15, x20, x19, #-1
    want 5
    str wzr, [x19, #36]
    step
    // 24: a descriptor in kernel memory.
    sys 15, x20, #0xffff800000000000, #-1
    want 5
    step
    // 25: receiving with a send-only handle.
    str wzr, [x19, #8]
    sys 16, x20, x19, #0
    want 2
    step
    // 26: a reply with an unknown token.
    sys 17, #12345, x19
    want 5
    step
    // 27: a capability without GRANT on the endpoint.
    str w20, [x19, #16]
    mov w9, #1
    str w9, [x19, #32]
    sys 15, x20, x19, #-1
    want 2
    str wzr, [x19, #32]
    step
    // 28: "q": the server ends with the call open.
    mov w9, #1
    str w9, [x19, #8]
    mov w9, #0x71
    strb w9, [x19, #0x100]
    sys 15, x20, x19, #-1
    want 8
    step
    // 29: no receiver left.
    sys 15, x20, x19, #-1
    want 8
    passed_or_failed
done ipccli

program ipcblk
    message x20, 8192
    adr x21, 5f
    add x22, x19, #0x2000
    sys 6, x21, x22, #0
    want 0
    sys 16, x20, x19, #-1
    mov x28, #30
    b 7f
5:  mov x21, #2000
6:  sys 2
    subs x21, x21, #1
    b.ne 6b
    passed_or_failed
done ipcblk

program ipcbench
    message x20, 4096
    // x21 = calls made, x22 = fastest batch (ns), x23 = all batches (ns), x24 = batches left.
    mov x21, #0
    mov x22, #-1
    mov x23, #0
    mov x24, #5
3:  add x25, x21, #200
    sys 7
    want 0
    mov x26, x1
2:  mov w9, #8
    str w9, [x19, #8]
    str x21, [x19, #0x100]
    sys 15, x20, x19, #-1
    want 0
    add x21, x21, #1
    ldr x9, [x19, #0x100]
    cmp x9, x21
    b.ne 7f
    cmp x21, x25
    b.lo 2b
    sys 7
    want 0
    subs x9, x1, x26
    b.lo 7f
    add x23, x23, x9
    cmp x9, x22
    csel x22, x9, x22, lo
    subs x24, x24, #1
    b.ne 3b
    mov w9, #1
    str w9, [x19, #8]
    mov w9, #0x71
    strb w9, [x19, #0x100]
    sys 15, x20, x19, #-1
    want 8
    // Mean us per call << 16 | the fastest batch's, each at most 0xFFFE.
    mov x11, #0xfffe
    load x10, 1000000
    udiv x9, x23, x10
    cmp x9, x11
    csel x9, x9, x11, lo
    load x10, 200000
    udiv x0, x22, x10
    cmp x0, x11
    csel x0, x0, x11, lo
    orr x0, x0, x9, lsl #16
    sys 1
    udf #0
7:  sys 1, #0xffffffff
    udf #0
done ipcbench

// fpu: V0-V31, FPCR and FPSR are the thread's own. The startup argument selects, as in fpu.rs:
// bit 32: fill every register from the seed and exit 42 at once; bit 33: fill them, start a thread
// at `fresh` and yield until that ends the process; 0: `fresh`, exit 42 if every register has its
// initial value; otherwise fill them and compare 300 times, with system calls and long stretches
// without any in between. Exits 42, or 1 for a wrong value and 2 for no thread.
.arch_extension fp
.arch_extension simd
.macro each op, at
    \op q0, q1, [\at]
    \op q2, q3, [\at, #32]
    \op q4, q5, [\at, #64]
    \op q6, q7, [\at, #96]
    \op q8, q9, [\at, #128]
    \op q10, q11, [\at, #160]
    \op q12, q13, [\at, #192]
    \op q14, q15, [\at, #224]
    \op q16, q17, [\at, #256]
    \op q18, q19, [\at, #288]
    \op q20, q21, [\at, #320]
    \op q22, q23, [\at, #352]
    \op q24, q25, [\at, #384]
    \op q26, q27, [\at, #416]
    \op q28, q29, [\at, #448]
    \op q30, q31, [\at, #480]
.endm
program fpu
    mov x28, #1
    cbz x0, 5f
    mov x20, x0
    // x21 = the wanted values, x22 = those read back.
    sub sp, sp, #1024
    mov x21, sp
    add x22, sp, #512
    mov x9, #0
    mov w10, w20
    load x11, 0x41C64E6D
    mov x12, #0x3039
2:  madd x10, x10, x11, x12
    orr x10, x10, #1
    str x10, [x21, x9]
    add x9, x9, #8
    cmp x9, #512
    b.lo 2b
    each ldp, x21
    // Rounding mode from the seed, and an exception flag.
    and x23, x20, #3
    lsl x23, x23, #22
    msr fpcr, x23
    mov x24, #0x10
    msr fpsr, x24
    tbnz x20, #32, 8f
    tbnz x20, #33, 6f
    mov x25, #300
3:  load x9, 100000
4:  subs x9, x9, #1
    b.ne 4b
    tst x25, #7
    b.ne 1f
    sys 2
1:  each stp, x22
    mov x9, #0
2:  ldr x10, [x21, x9]
    ldr x11, [x22, x9]
    cmp x10, x11
    b.ne 7f
    add x9, x9, #8
    cmp x9, #512
    b.lo 2b
    mrs x9, fpcr
    cmp x9, x23
    b.ne 7f
    mrs x9, fpsr
    cmp x9, x24
    b.ne 7f
    subs x25, x25, #1
    b.ne 3b
    b 8f
6:  mov x28, #2
    adr x9, 5f
    sub x10, sp, #4096
    sys 6, x9, x10, #0
    want 0
2:  sys 2
    b 2b
5:  mov x28, #1
    sub sp, sp, #512
    mov x22, sp
    each stp, x22
    mrs x10, fpcr
    mrs x11, fpsr
    orr x10, x10, x11
    mov x9, #0
2:  ldr x11, [x22, x9]
    orr x10, x10, x11
    add x9, x9, #8
    cmp x9, #512
    b.lo 2b
    cbnz x10, 7f
8:  passed_or_failed
done fpu
.arch_extension nosimd
.arch_extension nofp

.purgem program
.purgem done
.purgem sys
.purgem load
.purgem want
.purgem step
.purgem passed_or_failed
.purgem message
.purgem each
.text
