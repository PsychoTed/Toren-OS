/* SPDX-License-Identifier: MIT OR Apache-2.0 */
/* What Linux calls the vDSO: a library that every program finds in its memory (`AT_SYSINFO_EHDR`), with functions that
 * read the clock without a system call. The C libraries look for them by name and version. The page before it has the
 * numbers that they need (`vdso.rs`). Where those do not serve, the functions make the system call.
 *
 * Assembled into the host's own program, which gives it to the library as bytes (`Config::clock`). */

    .pushsection .rodata.linux_vdso, "a"
    .balign 8
    .global linux_vdso_start
    .hidden linux_vdso_start
    .global linux_vdso_end
    .hidden linux_vdso_end

    /* The numbers, from the start of the file. */
    .set tsc_at_zero, -4096
    .set multiplier, -4088
    .set shift, -4080
    .set real_offset, -4072
    .set real_until, -4064

linux_vdso_start:
    .byte 0x7f, 'E', 'L', 'F', 2, 1, 1, 0
    .quad 0
    .short 3, 62            /* ET_DYN for x86-64 */
    .long 1
    .quad 0                 /* no entry */
    .quad 64                /* the program headers */
    .quad 0                 /* no sections */
    .long 0
    .short 64, 56, 2, 64, 0, 0
    .long 1, 5              /* PT_LOAD, to read and execute */
    .quad 0, 0, 0
    .quad linux_vdso_end - linux_vdso_start
    .quad linux_vdso_end - linux_vdso_start
    .quad 4096
    .long 2, 4              /* PT_DYNAMIC, to read */
    .quad 7f - linux_vdso_start, 7f - linux_vdso_start, 7f - linux_vdso_start
    .quad 8f - 7f, 8f - 7f
    .quad 8

7:  .quad 14, 1             /* DT_SONAME */
    .quad 4, 1f - linux_vdso_start          /* DT_HASH */
    .quad 5, 3f - linux_vdso_start          /* DT_STRTAB */
    .quad 6, 2f - linux_vdso_start          /* DT_SYMTAB */
    .quad 10, 4f - 3f                       /* DT_STRSZ */
    .quad 11, 24                            /* DT_SYMENT */
    .quad 0x6ffffff0, 4f - linux_vdso_start /* DT_VERSYM */
    .quad 0x6ffffffc, 5f - linux_vdso_start /* DT_VERDEF */
    .quad 0x6ffffffd, 2                     /* DT_VERDEFNUM */
    .quad 0, 0
8:

    /* One bucket, and each symbol leads to the next. */
1:  .long 1, 4, 1, 0, 2, 3, 0

    .balign 8
2:  .quad 0, 0, 0
    .long 17                /* where its name is below */
    .byte 0x12, 0           /* a function that others see */
    .short 1
    .quad 21f - linux_vdso_start, 22f - 21f
    .long 38
    .byte 0x12, 0
    .short 1
    .quad 22f - linux_vdso_start, 23f - 22f
    .long 58
    .byte 0x12, 0
    .short 1
    .quad 23f - linux_vdso_start, 24f - 23f

3:  .byte 0
    .ascii "linux-vdso.so.1\0"
    .ascii "__vdso_clock_gettime"
    .byte 0
    .ascii "__vdso_gettimeofday"
    .byte 0
    .ascii "__vdso_time\0"
    .ascii "LINUX_2.6\0"

    .balign 2
4:  .short 0, 2, 2, 2

    .balign 4
5:  .short 1, 1, 1, 1       /* the file itself */
    .long 0xdeebfa1
    .long 20, 28
    .long 1, 0
    .short 1, 0, 2, 1       /* LINUX_2.6 */
    .long 0x3ae75f6
    .long 20, 0
    .long 70, 0

    .balign 16
/* rax: the monotonic time in nanoseconds. Changes rcx and rdx. */
10: lfence
    rdtsc
    shl rdx, 32
    or rax, rdx
    xor edx, edx
    sub rax, [rip + linux_vdso_start + tsc_at_zero]
    cmovc rax, rdx
    mul qword ptr [rip + linux_vdso_start + multiplier]
    mov ecx, [rip + linux_vdso_start + shift]
    shrd rax, rdx, cl
    ret

/* rax: the time since 1970, or the carry flag is set. The offset serves for a while after a system call has written it,
 * and only if it did not change meanwhile. Changes rcx, rdx, r8 and r9. */
11: mov r8, [rip + linux_vdso_start + real_until]
    mov r9, [rip + linux_vdso_start + real_offset]
    cmp r8, [rip + linux_vdso_start + real_until]
    jne 12f
    call 10b
    cmp r8, rax
    jb 12f
    add rax, r9
    clc
    ret
12: stc
    ret

    .balign 16
/* int __vdso_clock_gettime(clockid_t edi, struct timespec *rsi) */
21: cmp edi, 7
    ja 14f
    mov ecx, 0xd2           /* 1, 4, 6 and 7 are the monotonic clock */
    bt ecx, edi
    jc 13f
    mov ecx, 0x21           /* 0 and 5 are the time since 1970 */
    bt ecx, edi
    jnc 14f
    call 11b
    jc 14f
    jmp 15f
13: call 10b
15: xor edx, edx
    mov ecx, 1000000000
    div rcx
    mov [rsi], rax
    mov [rsi + 8], rdx
    xor eax, eax
    ret
14: mov eax, 228
    syscall
    ret

    .balign 16
/* int __vdso_gettimeofday(struct timeval *rdi, struct timezone *rsi) */
22: test rsi, rsi
    jnz 16f
    test rdi, rdi
    jz 16f
    call 11b
    jc 16f
    xor edx, edx
    mov ecx, 1000000000
    div rcx
    mov [rdi], rax
    mov eax, edx
    xor edx, edx
    mov ecx, 1000
    div ecx
    mov [rdi + 8], rax
    xor eax, eax
    ret
16: mov eax, 96
    syscall
    ret

    .balign 16
/* time_t __vdso_time(time_t *rdi) */
23: call 11b
    jc 17f
    xor edx, edx
    mov ecx, 1000000000
    div rcx
    test rdi, rdi
    jz 18f
    mov [rdi], rax
18: ret
17: mov eax, 201
    syscall
    ret
24:
linux_vdso_end:
    .popsection
