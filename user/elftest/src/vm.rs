// SPDX-License-Identifier: MIT OR Apache-2.0
//! `elftest vm ...`: a small virtual machine, through the `Vm` calls (ADR-0044).
//!
//! The guest's page 0 holds its code, pages 1 to 3 its page tables, which map the first 4 MiB of its
//! physical addresses. A second memory object lies at 2 MiB. Between them there is nothing, so an access
//! there comes here. The guest reports with port writes.

use super::*;

const SYS_VM_CREATE: u64 = 51;
const SYS_VM_RUN: u64 = 52;
const SYS_VM_INTERRUPT: u64 = 53;
const SYS_VM_LEND: u64 = 60;
const SYS_VM_MAP: u64 = 63;
const SYS_VM_UNMAP: u64 = 64;
const CAP_REVOKED: u64 = 3;
const RIGHT_EXECUTE: u64 = 1 << 2;

const PAGE: u64 = 4096;
const PAGES: u64 = 4;
const SECOND: u64 = 0x20_0000;
const DEVICE: u64 = 0x30_0000;
/// Memory that comes while the guest runs, and where the guest's page tables show it.
const AREA: u64 = 64 << 30;
const AREA_SEEN: u64 = 0x40_0000;
/// More than 2 MiB, and not a whole number of them.
const AREA_PAGES: u64 = 515;
const ENTRY: u64 = 0x100;
const BROKEN: u64 = 0x700;
const TRAP: u64 = 0x710;
/// Code that the guest runs where the area shows its first object again.
const AGAIN: u64 = 0x740;

const PORT_READ: u32 = 1;
const PORT_WRITE: u32 = 2;
const MEMORY_READ: u32 = 3;
const MEMORY_WRITE: u32 = 4;
const CALLED: u32 = 5;
const SHUTDOWN: u32 = 6;
const FAILED: u32 = 7;

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
struct Exit {
    kind: u32,
    width: u32,
    address: u64,
    value: u64,
}

/// Count, entry, page tables, argument, then a handle and an address for each region.
type Description = [u64; 12];

core::arch::global_asm!(
    // 64-bit code, copied to address 0 of the guest.
    ".pushsection .rodata.guest, \"a\"",
    "guest_start:",
    ".org guest_start + {entry}",
    "lgdt [rip + 5f]",
    "lidt [rip + 6f]",
    "mov esp, 0x1000",
    // The argument in RSI chooses the end.
    "cmp esi, 1",
    "je 8f",
    "cmp esi, 2",
    "je 9f",
    "cmp esi, 3",
    "je 15f",
    "cmp esi, 4",
    "je 19f",
    "cmp esi, 5",
    "je 21f",
    // A device in ports, whose answer goes to the second object.
    "mov eax, 0x11223344",
    "out 0x10, eax",
    "in al, 0x11",
    "mov [{second}], eax",
    // One in memory: a word, which clears the half above it, and a high byte register.
    "mov rbx, -1",
    "mov ebx, [{device}]",
    "mov [{device} + 8], rbx",
    "mov ebx, 0x77777777",
    "mov bh, [{device}]",
    "mov [{device} + 4], ebx",
    // The APIC on.
    "xor edx, edx",
    "mov ecx, 0x80f", "mov eax, 0x1ff", "wrmsr",
    // The program sends vector 0x41 at this port write, while interrupts are off. The CPU has it when an
    // MSR is refused, and still has it at HLT: neither may be forgotten for the other.
    "xor ebx, ebx",
    "mov al, 1", "out 0x13, al",
    "mov ecx, 0x2ff", "rdmsr",
    "16: cli", "cmp ebx, 0x41", "je 17f", "sti", "hlt", "jmp 16b",
    "17: mov al, bl", "out 0x12, al",
    // Idle until the program sends it again.
    "xor ebx, ebx",
    // Interrupts are off for the look, and STI lets none in before HLT: none can come between them.
    "2: cli", "cmp ebx, 0x41", "je 13f", "sti", "hlt", "jmp 2b",
    "13:",
    "mov al, bl", "out 0x12, al",
    // The timer, vector 0x40, in TSC deadline mode.
    "xor edx, edx",
    "mov ecx, 0x832", "mov eax, 0x40040", "wrmsr",
    "rdtsc", "add eax, 0x1000000", "adc edx, 0",
    "mov ecx, 0x6e0", "wrmsr",
    "3: cli", "cmp ebx, 0x40", "je 14f", "sti", "hlt", "jmp 3b",
    "14: sti",
    "mov al, bl", "out 0x12, al",
    "8: jmp 8b",
    // Asleep, and nothing will wake it.
    "15: cli", "hlt", "jmp 15b",
    // Counts in the area until its first word is not 0, and tells the program that word.
    "19: xor ecx, ecx",
    "20: inc ecx", "mov [{area} + 8], ecx",
    "mov eax, [{area}]", "test eax, eax", "jz 20b",
    "out 0x14, eax", "jmp 20b",
    // On with tables and code in the area.
    "21: mov rax, {area_table}", "mov cr3, rax",
    "mov eax, {area} + {again}", "jmp rax",
    // No memory and nothing to decode: the program is told where.
    "9: mov eax, {device}", "jmp rax",
    "10: mov ebx, 0x40", "jmp 12f",
    "11: mov ebx, 0x41",
    "12: xor eax, eax", "xor edx, edx",
    "mov ecx, 0x80b", "wrmsr",
    "iretq",
    // #GP: past the RDMSR.
    "18: add rsp, 8", "add qword ptr [rsp], 2", "iretq",
    // Null, unused, the 64-bit code segment that the guest starts with (0x10), data.
    ".balign 8",
    "4: .quad 0, 0, 0x00af9b000000ffff, 0x00cf93000000ffff",
    "5: .word 31", ".quad 4b - guest_start",
    // Three gates, 13, 0x40 and 0x41: the table begins 0x40 entries before the last two.
    "6: .word 0x41f", ".quad 7f - guest_start - 0x400",
    ".org guest_start + 0x2d0",
    ".word 18b - guest_start, 0x10, 0x8e00, 0", ".quad 0",
    ".org guest_start + 0x600",
    "7: .word 10b - guest_start, 0x10, 0x8e00, 0", ".quad 0",
    ".word 11b - guest_start, 0x10, 0x8e00, 0", ".quad 0",
    // An exception before there is a table of interrupts: the CPU gives up.
    ".org guest_start + {broken}",
    "ud2",
    // A debug exception after each instruction.
    ".org guest_start + {trap}",
    "mov esp, 0x1000", "push 0x102", "popfq", "nop", "nop",
    ".org guest_start + {again}",
    "mov eax, [{device}]", "out 0x15, eax", "22: jmp 22b",
    "guest_end:",
    ".popsection",
    entry = const ENTRY,
    broken = const BROKEN,
    trap = const TRAP,
    second = const SECOND,
    device = const DEVICE,
    area = const AREA_SEEN,
    area_table = const AREA + PAGE,
    again = const AGAIN,
);

fn check(ok: bool, code: u64, what: &[u8]) {
    if !ok {
        fail(code, what);
    }
}

fn object(pages: u64, at: u64) -> u64 {
    let (status, handle) = syscall(SYS_MEM_CREATE, pages, 0, 0);
    check(status == 0 && syscall(SYS_MEM_MAP_OBJECT, handle, at, MAP_WRITE) == (0, pages), 110, b"vm memory");
    handle
}

fn run(vm: u64, exit: &mut Exit) -> u64 {
    syscall(SYS_VM_RUN, vm, &raw mut *exit as u64, 0).0
}

fn expect(vm: u64, exit: &mut Exit, kind: u32, width: u32, address: u64, value: u64, code: u64) {
    let status = run(vm, exit);
    if status != 0 || *exit != (Exit { kind, width, address, value }) {
        let mut text = *b"elftest: vm status 0 exit 0 at 0000000000000000 value 0000000000000000\n";
        let hex = |digit: u64| b"0123456789abcdef"[(digit & 15) as usize];
        text[19] = hex(status);
        text[26] = hex(exit.kind.into());
        for i in 0..16 {
            text[31 + i] = hex(exit.address >> (60 - 4 * i));
            text[54 + i] = hex(exit.value >> (60 - 4 * i));
        }
        write(&text);
        fail(code, b"vm exit");
    }
}

/// Sends the interrupt that the idle guest waits for, and later takes the spinning one back.
extern "C" fn helper(vm: u64) -> ! {
    let step = |step| {
        while ROUND.load(Ordering::Acquire) < step {
            syscall(SYS_YIELD, 0, 0, 0);
        }
        // Give the other thread time to be in the guest.
        for _ in 0..20 {
            syscall(SYS_YIELD, 0, 0, 0);
        }
    };
    step(1);
    let mut exit = Exit::default();
    // The guest has one CPU.
    let busy = run(vm, &mut exit);
    let sent = syscall(SYS_VM_INTERRUPT, vm, 0x41, 0).0;
    DONE.store(if busy == WOULD_BLOCK && sent == 0 { 1 } else { u64::MAX }, Ordering::Release);
    step(2);
    syscall(SYS_VM_INTERRUPT, vm, 0, 0);
    step(3);
    // The first memory object, below which the guest's memory hangs.
    let revoked = syscall(SYS_CAP_REVOKE, REVOKE.load(Ordering::Acquire), 0, 0).0;
    DONE.store(if revoked == 0 { 3 } else { u64::MAX }, Ordering::Release);
    syscall(SYS_THREAD_EXIT, 0, 0, 0);
    fail(111, b"thread_exit returned")
}

/// Takes the area from the guest, which writes there all the time: by the call first, then by revoking its memory.
extern "C" fn taker(vm: u64) -> ! {
    let counter = (AREA_AT + 8) as *const u32;
    // SAFETY: `areas` has mapped the object there before it started this thread.
    let count = || unsafe { counter.read_volatile() };
    for step in [1, 2] {
        while ROUND.load(Ordering::Acquire) != step {
            syscall(SYS_YIELD, 0, 0, 0);
        }
        // The guest is at it.
        let before = count();
        while count() == before {
            syscall(SYS_YIELD, 0, 0, 0);
        }
        let status = match step {
            1 => syscall(SYS_VM_UNMAP, vm, AREA, 0).0,
            _ => syscall(SYS_CAP_REVOKE, REVOKE.load(Ordering::Acquire), 0, 0).0,
        };
        let last = count();
        for _ in 0..50 {
            syscall(SYS_YIELD, 0, 0, 0);
        }
        DONE.store(if status == 0 && count() == last { step } else { u64::MAX }, Ordering::Release);
    }
    syscall(SYS_THREAD_EXIT, 0, 0, 0);
    fail(111, b"thread_exit returned")
}

/// Memory that comes and goes while the guest runs. `forever`: the guest counts in it until the process is killed.
fn areas(vm: u64, second: u64, forever: bool) {
    let stack_at = AREA_AT + AREA_PAGES * PAGE;
    let object = object(AREA_PAGES, AREA_AT);
    let (status, lent) = syscall(SYS_CAP_DERIVE, object, RIGHT_READ | RIGHT_WRITE | RIGHT_MAP, 0);
    check(status == 0, 180, b"area derive");
    // SAFETY: mapped just above. The guest writes there too.
    let set = |value: u32| unsafe { (AREA_AT as *mut u32).write_volatile(value) };
    let sized = |handle, start, pages| syscall5(SYS_VM_MAP, vm, handle, start, pages, 0).0;
    let map = |handle, start| sized(handle, start, if handle == second { 1 } else { AREA_PAGES });
    let unmap = |start| syscall(SYS_VM_UNMAP, vm, start, 0).0;
    let mut exit = Exit::default();
    if forever {
        check(map(lent, AREA) == 0, 181, b"vm_map");
        write(b"elftest: vm runs until it is killed\n");
        run(vm, &mut exit);
        fail(114, b"vm_run returned");
    }
    // Before there is anything, the program answers.
    let missing = |exit: &mut Exit, code| {
        check(run(vm, exit) == 0 && exit.kind == MEMORY_WRITE && exit.address == AREA + 8, code, b"write without the area");
        expect(vm, exit, MEMORY_READ, 4, AREA, 0, code);
        exit.value = 0x77;
        expect(vm, exit, PORT_WRITE, 4, 0x14, 0x77, code);
    };
    missing(&mut exit, 182);
    let read_only = syscall(SYS_CAP_DERIVE, second, RIGHT_READ | RIGHT_MAP, 0).1;
    for (handle, start, expected) in [
        (lent, 0, INVALID_ARGUMENT), (lent, (4 << 30) - PAGE, INVALID_ARGUMENT), (lent, AREA + 1, INVALID_ARGUMENT),
        (lent, 256 << 30, INVALID_ARGUMENT), (lent, (256 << 30) - PAGE, INVALID_ARGUMENT), (lent, 0u64.wrapping_sub(PAGE), INVALID_ARGUMENT),
        (0, AREA, INVALID_HANDLE), (vm, AREA, CAP_DENIED), (read_only, AREA, CAP_DENIED),
    ] {
        check(map(handle, start) == expected, 183, b"wrong area accepted");
    }
    check(syscall5(SYS_VM_MAP, second, lent, AREA, AREA_PAGES, 0).0 == CAP_DENIED
        && syscall5(SYS_VM_MAP, vm, lent, AREA, AREA_PAGES, 2).0 == INVALID_ARGUMENT
        && [0, 1, AREA_PAGES - 1, AREA_PAGES + 1, u64::MAX].iter().all(|&pages| sized(lent, AREA, pages) == INVALID_ARGUMENT), 184, b"vm_map");
    check(unmap(AREA) == INVALID_ARGUMENT && syscall(SYS_VM_UNMAP, second, AREA, 0).0 == CAP_DENIED, 185, b"nothing to take back");
    // Two beside each other, in one table of the lowest level, and none over another.
    let end = AREA + AREA_PAGES * PAGE;
    check(map(lent, AREA) == 0 && map(second, end) == 0, 186, b"vm_map");
    check([AREA, AREA + PAGE, end - PAGE, end].iter().all(|&start| map(second, start) == INVALID_ARGUMENT), 187, b"one area over another");
    check(unmap(AREA + PAGE) == INVALID_ARGUMENT && unmap(end) == 0 && unmap(end) == INVALID_ARGUMENT, 188, b"vm_unmap");
    set(0x1234_5678);
    // From here on the guest does not leave for the area.
    expect(vm, &mut exit, PORT_WRITE, 4, 0x14, 0x1234_5678, 189);
    set(0);
    check(syscall(SYS_MEM_MAP, stack_at, PAGE, MAP_WRITE).0 == 0
        && syscall(SYS_THREAD_CREATE, taker as *const () as u64, stack_at + PAGE, vm).0 == 0, 190, b"thread");
    let wait = |step| while DONE.load(Ordering::Acquire) != step {
        check(DONE.load(Ordering::Acquire) != u64::MAX, 191, b"the guest reached what was taken from it");
        syscall(SYS_YIELD, 0, 0, 0);
    };
    for step in [1, 2] {
        REVOKE.store(object, Ordering::Release);
        ROUND.store(step, Ordering::Release);
        // Both ways the guest goes on, and the program answers for what is gone.
        check(run(vm, &mut exit) == 0 && matches!(exit.kind, MEMORY_READ | MEMORY_WRITE), 192, b"left for the area");
        wait(step);
        while exit.kind != PORT_WRITE {
            exit.value = 0x77;
            check(run(vm, &mut exit) == 0, 193, b"vm_run after the area");
        }
        missing(&mut exit, 194);
        check(unmap(AREA) == INVALID_ARGUMENT, 195, b"taken back twice");
        if step == 1 {
            check(map(lent, AREA) == 0, 196, b"vm_map again");
        }
    }
    ROUND.store(0, Ordering::Release);
    DONE.store(0, Ordering::Release);
    // Its handle went with the revocation. The VM is closed with an area still there.
    check(map(lent, AREA) == CAP_REVOKED && map(object, AREA) == 0 && syscall(SYS_CAP_CLOSE, vm, 0, 0).0 == 0, 197, b"last area");
}

const AREA_AT: u64 = SHARED + 0x100_0000;
static REVOKE: AtomicU64 = AtomicU64::new(0);

pub fn probe(creator: u64, mode: &[u8]) -> ! {
    unsafe extern "C" {
        static guest_start: u8;
        static guest_end: u8;
    }
    let second_at = SHARED + PAGES * PAGE;
    let stack_at = second_at + PAGE;
    let first = object(PAGES, SHARED);
    let second = object(1, second_at);
    let (start, end) = (&raw const guest_start, &raw const guest_end);
    // SAFETY: the labels bound one constant section, shorter than the page it is copied to. The tables
    // are the three pages after it, all mapped just above.
    unsafe {
        core::ptr::copy_nonoverlapping(start, SHARED as *mut u8, end.addr() - start.addr());
        let table = |page: u64| (SHARED + page * PAGE) as *mut u64;
        table(1).write(2 * PAGE | 3);
        table(2).write(3 * PAGE | 3);
        table(3).write(0x83);
        table(3).add(1).write(SECOND | 0x83);
        table(3).add(2).write(AREA | 0x83);
    }
    // The guest's memory goes through a derived handle, so that revoking the first one takes it back.
    let (status, lent) = syscall(SYS_CAP_DERIVE, first, RIGHT_READ | RIGHT_WRITE | RIGHT_MAP, 0);
    check(status == 0, 112, b"vm derive");
    let good: Description = [2, ENTRY, PAGE, 0, lent, 0, second, SECOND, 0, 0, 0, 0];
    let create = |creator, mut description: Description| {
        let (status, vm) = syscall(SYS_VM_CREATE, creator, description.as_mut_ptr() as u64, 0);
        (status, vm, description[0])
    };
    let with = |at: usize, value| {
        let mut description = good;
        description[at] = value;
        description
    };
    let argument = match mode {
        b"spin" => 1,
        b"idle" => 3,
        b"area" => 4,
        _ => 0,
    };
    let (status, vm, khz) = create(creator, with(3, argument));
    if status == NOT_SUPPORTED {
        write(b"elftest: vm not supported\n");
        exit(2);
    }
    check(status == 0 && khz > 1000, 113, b"vm_create");
    let mut answer = Exit::default();
    if argument == 4 {
        areas(vm, second, true);
    }
    if argument != 0 {
        write(b"elftest: vm runs until it is killed\n");
        run(vm, &mut answer);
        fail(114, b"vm_run returned");
    }
    // Wrong counts, addresses, handles, rights and leftovers.
    for (at, value, expected) in [
        (0, 0, INVALID_ARGUMENT), (0, 5, INVALID_ARGUMENT), (0, 1, INVALID_ARGUMENT), (0, u64::MAX, INVALID_ARGUMENT),
        (1, 1 << 32, INVALID_ARGUMENT), (2, 1 << 32, INVALID_ARGUMENT), (2, 1, INVALID_ARGUMENT),
        (4, u64::MAX, INVALID_ARGUMENT), (4, 0, INVALID_HANDLE), (4, creator, CAP_DENIED),
        (7, 1, INVALID_ARGUMENT), (7, 3 * PAGE, INVALID_ARGUMENT), (7, 1 << 32, INVALID_ARGUMENT), (7, 0u64.wrapping_sub(PAGE), INVALID_ARGUMENT),
        (8, 1, INVALID_ARGUMENT),
    ] {
        check(create(creator, with(at, value)).0 == expected, 115, b"wrong vm accepted");
    }
    let read_only = syscall(SYS_CAP_DERIVE, second, RIGHT_READ | RIGHT_MAP, 0).1;
    check(create(creator, with(6, read_only)).0 == CAP_DENIED, 116, b"read-only memory");
    check(create(second, good).0 == CAP_DENIED && create(0, good).0 == INVALID_HANDLE, 117, b"creator");
    check(syscall(SYS_VM_CREATE, creator, USER_END, 0).0 == INVALID_ARGUMENT, 118, b"description address");
    let interrupt = |handle, vector| syscall(SYS_VM_INTERRUPT, handle, vector, 0).0;
    check([1, 15, 256, u64::MAX].iter().all(|vector| interrupt(vm, *vector) == INVALID_ARGUMENT), 119, b"vector");
    check(interrupt(creator, 32) == CAP_DENIED && run(creator, &mut answer) == CAP_DENIED, 120, b"not a vm");
    check(syscall(SYS_VM_RUN, vm, USER_END, 0).0 == INVALID_ARGUMENT, 121, b"exit address");
    let only_run = syscall(SYS_CAP_DERIVE, vm, RIGHT_EXECUTE, 0).1;
    check(interrupt(only_run, 32) == CAP_DENIED, 122, b"right to interrupt");

    // No card here, so it can only refuse, and before the guest runs it says what was wrong.
    let mut bars = [0u64; 12];
    let mut lend = |handle, device, base| syscall5(SYS_VM_LEND, handle, device, base, bars.as_mut_ptr() as u64, 0).0;
    check(lend(vm, second, DEVICE) == CAP_DENIED && lend(vm, 0, DEVICE) == INVALID_HANDLE, 172, b"lent what is no card");
    check(lend(vm, 0, DEVICE + 1) == INVALID_ARGUMENT && lend(second, 0, DEVICE) == CAP_DENIED, 173, b"lent wrongly");
    check(syscall5(SYS_VM_LEND, vm, 0, DEVICE, USER_END, 0).0 == INVALID_ARGUMENT, 174, b"address for the registers");

    let (status, other, _) = create(creator, with(3, 4));
    check(status == 0, 198, b"vm for areas");
    areas(other, second, false);

    // The guest's own memory: tables and code are there, and the kernel finds the instruction that reaches for a device. Without that, no code.
    for code in [1, 0] {
        let (status, own, _) = create(creator, with(3, 5));
        check(status == 0 && syscall5(SYS_VM_MAP, own, lent, AREA, PAGES, code).0 == 0, 199, b"the guest's own memory");
        if code == 0 {
            expect(own, &mut answer, FAILED, 0, AREA + AGAIN, 0, 200);
        } else {
            expect(own, &mut answer, MEMORY_READ, 4, DEVICE, 0, 201);
            answer.value = 0x99;
            expect(own, &mut answer, PORT_WRITE, 4, 0x15, 0x99, 202);
        }
        check(syscall(SYS_CAP_CLOSE, own, 0, 0).0 == 0, 203, b"close");
    }

    let exit_at = &mut answer;
    expect(vm, exit_at, PORT_WRITE, 4, 0x10, 0x1122_3344, 123);
    expect(vm, exit_at, PORT_READ, 1, 0x11, 0, 124);
    check(lend(vm, 0, DEVICE) == CAP_DENIED, 175, b"lent to a guest that has run");
    exit_at.value = 0xffff_ff5a;
    expect(vm, exit_at, MEMORY_READ, 4, DEVICE, 0, 125);
    // SAFETY: mapped above, and the guest does not run now.
    check(unsafe { (second_at as *const u32).read_volatile() } == 0x1122_335a, 126, b"port answer");
    exit_at.value = 0xffff_ffff_8000_0081;
    expect(vm, exit_at, MEMORY_WRITE, 8, DEVICE + 8, 0x8000_0081, 127);
    // Called back before the answer has reached the guest: neither is lost.
    expect(vm, exit_at, MEMORY_READ, 1, DEVICE, 0, 128);
    check(interrupt(vm, 0) == 0, 129, b"call back");
    exit_at.value = 0x42;
    expect(vm, exit_at, CALLED, 0, 0, 0, 130);
    expect(vm, exit_at, MEMORY_WRITE, 4, DEVICE + 4, 0x7777_4277, 131);

    check(syscall(SYS_MEM_MAP, stack_at, PAGE, MAP_WRITE).0 == 0
        && syscall(SYS_THREAD_CREATE, helper as *const () as u64, stack_at + PAGE, vm).0 == 0, 132, b"thread");
    expect(vm, exit_at, PORT_WRITE, 1, 0x13, 1, 146);
    check(interrupt(vm, 0x41) == 0, 147, b"early interrupt");
    expect(vm, exit_at, PORT_WRITE, 1, 0x12, 0x41, 148);
    ROUND.store(1, Ordering::Release);
    expect(vm, exit_at, PORT_WRITE, 1, 0x12, 0x41, 133);
    check(DONE.load(Ordering::Acquire) != u64::MAX, 134, b"helper");
    expect(vm, exit_at, PORT_WRITE, 1, 0x12, 0x40, 135);
    // Now it spins, until it is called back, and then until its memory is taken back.
    ROUND.store(2, Ordering::Release);
    expect(vm, exit_at, CALLED, 0, 0, 0, 136);

    // One that is asleep when the memory goes: `vm_run` still returns.
    let (status, idle, _) = create(creator, with(3, 3));
    check(status == 0, 144, b"idle vm");
    // Another guest beside it, with the same memory, that leaves it.
    let (status, lost, _) = create(creator, with(3, 2));
    check(status == 0, 137, b"second vm");
    for _ in 0..2 {
        expect(lost, exit_at, FAILED, 0, DEVICE, 0, 138);
    }
    // And one that shuts down.
    let (status, broken, _) = create(creator, with(1, BROKEN));
    check(status == 0, 139, b"third vm");
    let status = run(broken, exit_at);
    check(status == 0 && exit_at.kind == SHUTDOWN, 140, b"shutdown");
    // And one with an exception that could keep the CPU busy for ever: it never gets it (DOS-256).
    let (status, trapped, _) = create(creator, with(1, TRAP));
    check(status == 0, 170, b"fourth vm");
    expect(trapped, exit_at, FAILED, 0, 0, 0, 171);

    REVOKE.store(first, Ordering::Release);
    ROUND.store(3, Ordering::Release);
    check(run(idle, exit_at) == CAP_REVOKED, 145, b"revoked memory of the idle one");
    check(run(vm, exit_at) == CAP_REVOKED, 141, b"revoked memory");
    check(run(lost, exit_at) == CAP_REVOKED, 142, b"revoked memory of the second");
    while DONE.load(Ordering::Acquire) != 3 {
        check(DONE.load(Ordering::Acquire) != u64::MAX, 143, b"revoke");
        syscall(SYS_YIELD, 0, 0, 0);
    }
    write(b"elftest: vm OK\n");
    exit(0)
}
