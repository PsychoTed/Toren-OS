//! Systemanrop: arkitekturoberoende fördelning (docs/ABI.md).
//!
//! Anropas av arkitekturens ingång (`arch::user`) med avbrott påslagna.
//! Returnerar (status, värde): status 0 = ok, annars en stabil felkod.
//!
//! Pekare från program läses och skrivs bara genom processens adressrymd
//! (`AddressSpace::copy_from_user`/`copy_to_user`): intervallet kontrolleras
//! och sidorna slås upp under rymdens lås. En felaktig pekare ger
//! `INVALID_ARGUMENT`, aldrig ett fel i kärnan.

#![deny(clippy::arithmetic_side_effects)] // DOS-229

/// ABI-versionen (major, minor). Major 0: inget stabilitetslöfte före 1.0.
pub const ABI_MAJOR: u64 = 0;
/// Counted from the files in kernel/abi.d, never written here (kernel/abi.d/README.md).
pub const ABI_MINOR: u64 = include!(concat!(env!("OUT_DIR"), "/abi_minor.rs"));

/// Felkoder (docs/ABI.md). Nummer ändras aldrig.
pub const OK: u64 = 0;
pub const INVALID_HANDLE: u64 = 1;
pub const CAP_DENIED: u64 = 2;
pub const CAP_REVOKED: u64 = 3;
pub const NO_MEMORY: u64 = 4;
pub const INVALID_ARGUMENT: u64 = 5;
pub const WOULD_BLOCK: u64 = 6;
pub const TIMED_OUT: u64 = 7;
pub const PEER_DEAD: u64 = 8;
pub const NOT_SUPPORTED: u64 = 9;
pub const WX_VIOLATION: u64 = 10;

/// Anropsnummer (docs/ABI.md). Ett nummer byter aldrig betydelse.
pub const SYS_ABI_VERSION: u64 = 0;
pub const SYS_EXIT: u64 = 1;
pub const SYS_YIELD: u64 = 2;
pub const SYS_DEBUG_WRITE: u64 = 3;
pub const SYS_MEM_MAP: u64 = 4;
pub const SYS_MEM_UNMAP: u64 = 5;
pub const SYS_THREAD_CREATE: u64 = 6;
pub const SYS_CLOCK_GET: u64 = 7;
pub const SYS_THREAD_EXIT: u64 = 8;
pub const SYS_THREAD_SET_BASE: u64 = 9;
pub const SYS_CAP_DERIVE: u64 = 10;
pub const SYS_CAP_REVOKE: u64 = 11;
pub const SYS_CAP_CLOSE: u64 = 12;
pub const SYS_CAP_INFO: u64 = 13;
pub const SYS_ENDPOINT_CREATE: u64 = 14;
pub const SYS_IPC_CALL: u64 = 15;
pub const SYS_IPC_RECV: u64 = 16;
pub const SYS_IPC_REPLY: u64 = 17;
pub const SYS_NOTIFY_CREATE: u64 = 18;
pub const SYS_NOTIFY_SIGNAL: u64 = 19;
pub const SYS_NOTIFY_WAIT: u64 = 20;
pub const SYS_MEM_CREATE: u64 = 21;
pub const SYS_MEM_MAP_OBJECT: u64 = 22;
pub const SYS_DISPLAY_INFO: u64 = 23;
pub const SYS_INPUT_READ: u64 = 24;
pub const SYS_INPUT_BIND: u64 = 25;
pub const SYS_ENDPOINT_BIND: u64 = 26;
pub const SYS_PCI_CONFIG_READ: u64 = 27;
pub const SYS_PCI_MAP_MMIO: u64 = 28;
pub const SYS_PCI_DMA_ALLOC_MAP: u64 = 29;
pub const SYS_PCI_ENABLE_BUS_MASTER: u64 = 30;
pub const SYS_PCI_IRQ_BIND: u64 = 31;
pub const SYS_INPUT_PUSH: u64 = 32;
pub const SYS_POINTER_PUSH: u64 = 33;
pub const SYS_WALL_CLOCK_GET: u64 = 34;
pub const SYS_POWER: u64 = 35;
pub const SYS_RANDOM_FILL: u64 = 36;
/// ADR-0030: user-space process creation.
pub const SYS_PROCESS_SPAWN: u64 = 37;
pub const SYS_PROCESS_CTL: u64 = 38;
/// The console capability (ABI 0.27, `crate::terminal`).
pub const SYS_CONSOLE_READ: u64 = 39;
pub const SYS_CONSOLE_BIND: u64 = 40;
pub const SYS_CONSOLE_WRITE: u64 = 41;
/// Read-only system information (ABI 0.28, `crate::sysinfo`).
pub const SYS_INFO: u64 = 42;
/// The starts that stay in the kernel (ABI 0.29, `crate::launcher`).
pub const SYS_LAUNCH: u64 = 43;
/// A terminal window's side of a pseudo-console (ABI 0.33,
/// `crate::terminal::sys_host`).
pub const SYS_CONSOLE_HOST: u64 = 44;
/// How many characters fit on the console (ABI 0.52).
pub const SYS_CONSOLE_SIZE: u64 = 54;
/// A device's firmware-described interrupt line (ABI 0.36, x86-64).
pub const SYS_IRQ_LINE: u64 = 45;
/// Endpoint badges (ABI 0.39, ADR-0037): mint a badged send capability,
/// and read the badge of a received call.
pub const SYS_CAP_BADGE: u64 = 46;
pub const SYS_IPC_BADGE: u64 = 47;
/// Read-only relocated data for programs (ABI 0.44, DOS-234).
pub const SYS_MEM_READ_ONLY: u64 = 48;
/// Send a program's syscalls to code in its own process (ABI 0.46, ADR-0042).
#[cfg(target_arch = "x86_64")]
pub const SYS_SYSCALL_REDIRECT: u64 = 49;
/// Faults and interruptions go to the runtime of a Linux program (ABI 0.57, ADR-0049).
#[cfg(target_arch = "x86_64")]
pub const SYS_THREAD_UPCALL: u64 = 56;
/// Start a copy of a Linux program (ABI 0.58, ADR-0050).
#[cfg(target_arch = "x86_64")]
pub const SYS_PROCESS_CLONE: u64 = 57;
pub const SYS_WALL_CLOCK_SET: u64 = 58;
/// ABI `protection-set`, ADR-0075.
pub const SYS_PROTECTION_SET: u64 = 65;
/// ABI `swap`, ADR-0039.
pub const SYS_SWAP: u64 = 66;
/// Change the access to memory from `mem_map` (ABI 0.48).
pub const SYS_MEM_PROTECT: u64 = 50;
/// Give up system calls for good, for this process and every copy (ABI 0.82, ADR-0063 step 6).
pub const SYS_GIVE_UP_SYSCALLS: u64 = 59;
/// Virtual machines (ABI 0.51, ADR-0044).
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub const SYS_VM_CREATE: u64 = 51;
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub const SYS_VM_RUN: u64 = 52;
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub const SYS_VM_INTERRUPT: u64 = 53;
/// `vm_lend` (ABI `vm-lend`, ADR-0067).
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub const SYS_VM_LEND: u64 = 60;
/// `pci_config_write` (ABI `pci-config-write`, ADR-0067).
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub const SYS_PCI_CONFIG_WRITE: u64 = 62;
/// `vm_map` and `vm_unmap` (ABI `vm-map`, ADR-0071).
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub const SYS_VM_MAP: u64 = 63;
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub const SYS_VM_UNMAP: u64 = 64;
/// The hardware log (ABI 0.55, ADR-0046): a driver's step, or on and off.
pub const SYS_HW_LOG: u64 = 55;

/// Flaggor för `mem_map`.
pub const MAP_WRITE: u64 = 1 << 0;
pub const MAP_EXEC: u64 = 1 << 1;
/// `mem_map` only (ABI 0.53): zero and map each page when it is first touched.
pub const MAP_ON_DEMAND: u64 = 1 << 2;
pub const MAP_FILLED: u64 = 1 << 3;
/// Only with `MAP_FILLED`, to read: the memory is for ordinary programs, also if the caller is not one, so that it can be lent (`mem_create`).
pub const MAP_TO_LEND: u64 = 1 << 4;
/// `source` is a memory object with pages that somebody has lent (`mem_create`), and they become the caller's own.
pub const MAP_LENT: u64 = 1 << 5;
/// Only with `MAP_WRITE`, for the program that has the screen: memory for ordinary programs, and not in its page quota (ADR-0074).
pub const MAP_FOR_APPS: u64 = 1 << 6;
/// Access bits for `mem_protect`.
pub const PROTECT_READ: u64 = 1 << 0;
pub const PROTECT_WRITE: u64 = 1 << 1;
pub const PROTECT_EXEC: u64 = 1 << 2;

/// Längsta text i ett `debug_write`.
pub const DEBUG_WRITE_MAX: usize = 4096;

/// Självtestet fångar `debug_write` i stället för att skriva till konsolen
/// (konsolens utdata kan vara JSON, `selftest --json`).
static CAPTURE: crate::sync::Mutex<Option<alloc::vec::Vec<u8>>> = crate::sync::Mutex::new(None);

/// Fånga all `debug_write`-text medan `f` körs och returnera den.
#[cfg(feature = "test-support")]
pub fn capture_debug_write(f: impl FnOnce()) -> alloc::vec::Vec<u8> {
    *CAPTURE.lock() = Some(alloc::vec::Vec::new());
    f();
    CAPTURE.lock().take().unwrap_or_default()
}

/// Inside `capture_debug_write`: the text captured so far, removed from the
/// capture (a test reads a program's questions while it runs).
#[cfg(feature = "test-cases")]
pub fn capture_drain() -> alloc::vec::Vec<u8> {
    CAPTURE.lock().as_mut().map(core::mem::take).unwrap_or_default()
}

/// Inside `capture_debug_write`: how often `text` has been printed.
#[cfg(feature = "test-cases")]
pub fn capture_count(text: &str) -> usize {
    CAPTURE.lock().as_ref().map_or(0, |out| out.windows(text.len()).filter(|part| *part == text.as_bytes()).count())
}

/// Its frame lies under everything a system call does, on a kernel stack of 16 KiB (`sched::STACK_PAGES`).
/// The handlers with much on the stack are therefore `#[inline(never)]`: inlined, all of them would
/// count for every call. tests/check-kernel-stack.py measures it in the kernel that ships, by its symbol,
/// so it stays one.
///
/// `given_up` is `process::given_up_here` from before interrupts were on.
#[inline(never)]
pub fn dispatch(nr: u64, args: [u64; 6], given_up: u64) -> (u64, u64) {
    // A process that has given up this call (`give_up_syscalls`, ADR-0063) gets nothing. The mask is the
    // CPU's copy of the running process's, set by the scheduler; it is 0 for every process that has given up
    // nothing, so this costs one atomic load in the common case.
    #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
    crate::test::count_entry();
    if given_up != 0 && nr < 64 && given_up & (1 << nr) != 0 {
        return (NOT_SUPPORTED, 0);
    }
    match nr {
        SYS_ABI_VERSION => (OK, (ABI_MAJOR << 32) | ABI_MINOR),
        SYS_EXIT => {
            let code = args[0] as u32;
            if code == crate::syslog::PANIC_EXIT_CODE {
                crate::syslog::program_panicked(args[1], args[2], args[3]);
            }
            crate::process::exit_current(crate::process::ExitStatus::Exited(code))
        }
        SYS_YIELD => {
            crate::sched::yield_now();
            (OK, 0)
        }
        SYS_DEBUG_WRITE => debug_write(args[0], args[1]),
        SYS_CLOCK_GET => (OK, crate::arch::monotonic_ns()),
        SYS_WALL_CLOCK_GET => {
            // Not set: the RTC may answer later, if the platform has one.
            let unset = if cfg!(target_arch = "x86_64") { WOULD_BLOCK } else { NOT_SUPPORTED };
            match args[0] {
                // ABI 0.21: seconds since midnight, for a clock on the screen.
                0 => crate::time::seconds_of_day().map_or((unset, 0), |s| (OK, s)),
                // ABI 0.37 (DOS-214): nanoseconds since 1970.
                1 => crate::time::unix_ns().map_or((unset, 0), |ns| (OK, ns)),
                // ABI 0.70: what a program needs to compute `clock_get` itself.
                2 => crate::arch::user_counter().map_or((NOT_SUPPORTED, 0), |[_, rate]| (OK, rate)),
                3 => crate::arch::user_counter().map_or((NOT_SUPPORTED, 0), |[at_zero, _]| (OK, at_zero)),
                _ => (INVALID_ARGUMENT, 0),
            }
        }
        SYS_WALL_CLOCK_SET => wall_clock_set(args),
        SYS_PROTECTION_SET => protection_set(args),
        SYS_SWAP => swap(args),
        SYS_MEM_MAP => mem_map(args),
        SYS_MEM_UNMAP => mem_unmap(args[0], args[1]),
        SYS_THREAD_CREATE => match crate::process::spawn_thread(args[0], args[1], args[2]) {
            Ok(id) => (OK, id),
            Err(crate::process::ThreadError::TooMany) => (NO_MEMORY, 0),
            Err(_) => (INVALID_ARGUMENT, 0),
        },
        SYS_THREAD_EXIT => crate::process::exit_thread(),
        SYS_THREAD_SET_BASE => thread_set_base(args[0], args[1]),
        SYS_CAP_DERIVE..=SYS_ENDPOINT_CREATE => caps(nr, args),
        SYS_IPC_CALL..=SYS_IPC_REPLY => ipc(nr, args),
        SYS_NOTIFY_CREATE..=SYS_NOTIFY_WAIT => notify(nr, args),
        SYS_MEM_CREATE => mem_create(args[0], args[1]),
        SYS_MEM_MAP_OBJECT => mem_map_object(args),
        SYS_DISPLAY_INFO => display_info(args[0], args[1], args[2]),
        SYS_INPUT_READ => input_read(args[0], args[1], args[2]),
        SYS_INPUT_BIND => input_bind(args[0], args[1], args[2]),
        SYS_ENDPOINT_BIND => endpoint_bind(args[0], args[1], args[2]),
        SYS_PCI_CONFIG_READ => pci_config_read(args[0], args[1]),
        SYS_PCI_MAP_MMIO => {
            let result = pci_map_mmio(args);
            device_step(result.0, format_args!("map BAR{} offset {:#x} length {:#x}", args[1], args[2], args[4]));
            result
        }
        SYS_PCI_DMA_ALLOC_MAP => {
            let result = pci_dma_alloc_map(args);
            device_step(result.0, format_args!("DMA memory length {:#x}", args[2]));
            result
        }
        SYS_PCI_ENABLE_BUS_MASTER => {
            let result = pci_enable_bus_master(args);
            device_step(result.0, format_args!("bus master on"));
            result
        }
        SYS_PCI_IRQ_BIND => {
            let result = pci_irq_bind(args);
            device_step(result.0, format_args!("interrupt"));
            result
        }
        #[cfg(target_arch = "x86_64")]
        SYS_IRQ_LINE => irq_line(args),
        SYS_INPUT_PUSH => input_push(args[0], args[1], args[2]),
        SYS_POINTER_PUSH => pointer_push(args),
        SYS_POWER => power(args),
        SYS_RANDOM_FILL => random_fill(args),
        SYS_PROCESS_SPAWN => crate::programs::spawn::sys_spawn(args[0], args[1], args[2]),
        SYS_PROCESS_CTL => crate::programs::spawn::sys_ctl(args[0], args[1], args[2], args[3]),
        SYS_CONSOLE_READ => crate::terminal::sys_read(args[0], args[1], args[2]),
        SYS_CONSOLE_BIND => crate::terminal::sys_bind(args[0], args[1], args[2]),
        SYS_CONSOLE_WRITE => crate::terminal::sys_write(args[0], args[1], args[2]),
        SYS_INFO => crate::sysinfo::sys_call(args),
        SYS_LAUNCH => crate::launcher::sys_call(args),
        SYS_CONSOLE_SIZE => crate::terminal::sys_size(args[0]),
        SYS_CONSOLE_HOST => crate::terminal::sys_host(args[0], args[1], args[2], args[3]),
        SYS_HW_LOG => hw_log(args),
        SYS_CAP_BADGE => cap_badge(args),
        SYS_IPC_BADGE => ipc_badge(args),
        SYS_MEM_READ_ONLY => mem_read_only(args),
        #[cfg(target_arch = "x86_64")]
        SYS_SYSCALL_REDIRECT => syscall_redirect(args),
        #[cfg(target_arch = "x86_64")]
        SYS_THREAD_UPCALL => crate::upcall::sys_call(args),
        #[cfg(target_arch = "x86_64")]
        SYS_PROCESS_CLONE => crate::programs::spawn::sys_clone(args[0], args[1], args[2]),
        SYS_MEM_PROTECT => mem_protect(args),
        SYS_GIVE_UP_SYSCALLS => match args[1..] {
            [0, 0, 0, 0, 0] => match crate::process::give_up_syscalls(args[0]) {
                Ok(()) => (OK, 0),
                Err(()) => (NOT_SUPPORTED, 0),
            },
            _ => (INVALID_ARGUMENT, 0),
        },
        #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
        SYS_VM_CREATE => crate::virtual_guest::vm::sys_create(args),
        #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
        SYS_VM_RUN => crate::virtual_guest::vm::sys_run(args),
        #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
        SYS_VM_INTERRUPT => crate::virtual_guest::vm::sys_interrupt(args),
        #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
        SYS_VM_LEND => crate::virtual_guest::vm::sys_lend(args),
        #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
        SYS_PCI_CONFIG_WRITE => pci_config_write(args),
        #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
        SYS_VM_MAP => crate::virtual_guest::vm::sys_map(args),
        #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
        SYS_VM_UNMAP => crate::virtual_guest::vm::sys_unmap(args),
        _ => (NOT_SUPPORTED, 0),
    }
}

/// `wall_clock_set(clock, unix_ns, at)`: at the monotonic time `at` it was `unix_ns`
/// (`crate::time::set_wall`, ADR-0056).
fn wall_clock_set([handle, unix_ns, at, rest @ ..]: [u64; 6]) -> (u64, u64) {
    use crate::cap::{Object, rights};
    if rest != [0; 3] {
        return (INVALID_ARGUMENT, 0);
    }
    let Ok(handle) = u32::try_from(handle) else { return (INVALID_HANDLE, 0) };
    let Some(p) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    match p.caps().object(handle, rights::SEND) {
        Ok(Object::Clock) if crate::time::set_wall(unix_ns, at) => (OK, 0),
        Ok(Object::Clock) => (INVALID_ARGUMENT, 0),
        Ok(_) => (CAP_DENIED, 0),
        Err(e) => (crate::ipc::cap_code(e), 0),
    }
}

/// `protection_set(protection, which, value)`: what programs are protected from, from now on. `which` 1 is how the threads of a
/// core share it (`Threads`), 2 the barrier between programs (1 on, 2 off), 3 the network cards that the driver VM
/// gets (1 only fully shielded ones, 2 all), 4 for whom the kernel is protected against Spectre v2 (`Branches`). OK means that it holds on
/// every core, but the driver VM may still be starting again.
fn protection_set([handle, which, value, rest @ ..]: [u64; 6]) -> (u64, u64) {
    use crate::arch::KernelBranches;
    use crate::cap::{Object, rights};
    let Ok(handle) = u32::try_from(handle) else { return (INVALID_HANDLE, 0) };
    let Some(p) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    match p.caps().object(handle, rights::SEND) {
        Ok(Object::Protection) => {}
        Ok(_) => return (CAP_DENIED, 0),
        Err(e) => return (crate::ipc::cap_code(e), 0),
    }
    let security = crate::arch::security();
    match (which, crate::cpu::Threads::from_number(value), rest) {
        (1, Some(_), [0, 0, 0]) if !security.threads.known => (NOT_SUPPORTED, 0),
        (1, Some(how), [0, 0, 0]) => (if crate::sched::set_sharing(how) { OK } else { TIMED_OUT }, 0),
        (2, _, [0, 0, 0]) if value == 1 && !security.has_barrier => (NOT_SUPPORTED, 0),
        (2, _, [0, 0, 0]) if matches!(value, 1 | 2) => {
            crate::sched::set_barrier(value == 1);
            (OK, 0)
        }
        (3, _, [0, 0, 0]) if matches!(value, 1 | 2) => (if only_shielded_cards(value == 1) { OK } else { NOT_SUPPORTED }, 0),
        (4, _, [0, 0, 0]) => match (crate::cpu::Branches::from_number(value), security.branches) {
            (None, _) => (INVALID_ARGUMENT, 0),
            (Some(who), KernelBranches::EachEntry) => (if crate::arch::smp::set_branches(who) { OK } else { TIMED_OUT }, 0),
            // It is always on, whatever is chosen.
            (Some(_), KernelBranches::Always) => (OK, 0),
            _ => (NOT_SUPPORTED, 0),
        },
        _ => (INVALID_ARGUMENT, 0),
    }
}

/// `swap(swap, operation, value)`: for the program that keeps stowed memory on a disk (`mm::stow`).
///
/// 1: the disk has room for `value` pages. 2 and 3, each from a thread of its own: what it did last is done; wait for the next pages to
/// write, which are in the caller's memory from `value` on then (2), or for the next pages to read, and take those that it was told
/// last from `value` (3). The answer is the first page on the disk, and above 32 bits how many. 4: the disk does not work.
#[inline(never)]
fn swap([handle, operation, value, rest @ ..]: [u64; 6]) -> (u64, u64) {
    use crate::cap::{Object, rights};
    use crate::mm::{PAGE_SIZE, stow};
    let Ok(handle) = u32::try_from(handle) else { return (INVALID_HANDLE, 0) };
    let Some(p) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    match p.caps().object(handle, rights::SEND) {
        Ok(Object::Swap) => {}
        Ok(_) => return (CAP_DENIED, 0),
        Err(e) => return (crate::ipc::cap_code(e), 0),
    }
    let whole = |pages| user_pages(value, PAGE_SIZE.saturating_mul(pages)).is_some();
    // `whole` has seen that the address does not pass the end.
    let at = |page: usize| value.saturating_add(PAGE_SIZE.saturating_mul(page as u64));
    let work = match operation {
        _ if rest != [0; 3] => return (INVALID_ARGUMENT, 0),
        1 => return (if stow::attach(value, &p).is_ok() { OK } else { NOT_SUPPORTED }, 0),
        2 if whole(stow::MOST_WRITTEN as u64) => stow::next_write(|i, page| p.space().copy_to_user(at(i), page).is_ok()),
        3 if whole(stow::MOST_READ as u64) => stow::next_read(|i, page| p.space().copy_from_user(at(i), page).is_ok()),
        4 if value == 0 => {
            stow::failed();
            return (OK, 0);
        }
        _ => return (INVALID_ARGUMENT, 0),
    };
    work.map_or((PEER_DEAD, 0), |work| (OK, work.pages << 32 | work.first))
}

/// `false`: the choice does not hold before the next start.
fn only_shielded_cards(_only: bool) -> bool {
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    return crate::virtual_guest::host::set_only_shielded(_only);
    #[cfg(not(all(feature = "hypervisor", target_arch = "x86_64")))]
    false
}

/// Validate the bounds of a user buffer before allocating or starting the operation.
fn user_buffer(addr: u64, len: u64) -> bool {
    len == 0 || crate::mm::addrspace::user_range_end(addr, len).is_some()
}

/// While a self-test captures program output (`capture_debug_write`), add
/// `text` to it: `Some(Err)` without memory for it, `None` when nothing
/// captures. `console_write` is captured the same way.
pub fn capture(text: &str) -> Option<Result<(), ()>> {
    let mut c = CAPTURE.lock();
    let v = c.as_mut()?;
    if v.try_reserve(text.len()).is_err() {
        return Some(Err(()));
    }
    v.extend_from_slice(text.as_bytes());
    Some(Ok(()))
}

/// `debug_write(ptr, len)`: skriv UTF-8-text till konsolen. Tillfälligt
/// (docs/ABI.md): försvinner när konsolen blir en tjänst. Värde: antal byte.
fn debug_write(ptr: u64, len: u64) -> (u64, u64) {
    if len > DEBUG_WRITE_MAX as u64 || !user_buffer(ptr, len) {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    // Fallibel allokering (DOS-033): vid minnesbrist får programmet
    // NO_MEMORY i stället för att kärnan stannar (`vec!` kan inte
    // misslyckas, bara avbryta).
    let mut buf = alloc::vec::Vec::new();
    if buf.try_reserve_exact(len as usize).is_err() {
        return (NO_MEMORY, 0);
    }
    buf.resize(len as usize, 0u8);
    if p.space().copy_from_user(ptr, &mut buf).is_err() {
        return (INVALID_ARGUMENT, 0);
    }
    let Ok(text) = core::str::from_utf8(&buf) else { return (INVALID_ARGUMENT, 0) };
    // A parent that spawned this process with `CAPTURE_OUTPUT` reads it.
    if p.capture_output(text).is_some() {
        return (OK, len);
    }
    // A process on a terminal window's console writes there (ABI 0.33).
    if p.tty().is_some_and(|t| t.pty_write(text)) {
        return (OK, len);
    }
    match capture(text) {
        Some(Err(())) => return (NO_MEMORY, 0),
        Some(Ok(())) => return (OK, len),
        None => {}
    }
    // Through the console filter (DOS-197): colours and clear only, every
    // other escape and control character dropped, as for `console_write`.
    // Any process may call this without a capability, so raw text must not
    // reach the serial line's terminal or forge cursor moves on the screen.
    crate::syslog::program(p.id, p.name(), text);
    crate::terminal::write(text);
    (OK, len)
}

/// `thread_set_base(which, value)`: the calling thread's FS base (`which` =
/// 0) or GS base (1) in user mode, on aarch64 its TPIDR_EL0 (0) (ADR-0017 requirement 6). `value` must be
/// in the user half (0 is fine): the exception stub decides `swapgs` by the
/// sign of the GS base, so a kernel-half base must never reach the register
/// (DOS-029). Applies only to the calling thread; a new thread starts at 0.
///
/// 2, for a process with the Linux personality: the GS base that the thread gets each time it goes from
/// the program to the runtime (`sched::enter_runtime`).
///
/// 3, for the same processes unless they have given up calls (`give_up_syscalls`): the thread may run 32-bit
/// code from now on, and `value`, below 4 GiB, is the base of its data segment (`arch::compat`).
fn thread_set_base(which: u64, value: u64) -> (u64, u64) {
    #[cfg(target_arch = "x86_64")]
    if which == 2
        && value < crate::arch::paging::USER_END
        && crate::sched::current_process().is_some_and(|p| p.personality() == crate::process::Personality::Linux)
    {
        crate::sched::set_runtime_gs(value);
        return (OK, 0);
    }
    #[cfg(target_arch = "x86_64")]
    if which == 3
        && let Ok(base) = u32::try_from(value)
        && crate::sched::current_process().is_some_and(|p| p.personality() == crate::process::Personality::Linux && !p.locked_in())
    {
        crate::sched::set_compat(Some(base));
        return (OK, 0);
    }
    // aarch64 has only one such register, TPIDR_EL0.
    if which > u64::from(cfg!(target_arch = "x86_64")) || value >= crate::arch::paging::USER_END {
        return (INVALID_ARGUMENT, 0);
    }
    crate::sched::set_current_tls(which == 1, value);
    (OK, 0)
}

fn cap_error(e: crate::cap::CapError) -> (u64, u64) {
    use crate::cap::CapError;
    let code = match e {
        CapError::InvalidHandle => INVALID_HANDLE,
        CapError::Denied => CAP_DENIED,
        CapError::Busy => WOULD_BLOCK,
        CapError::Revoked => CAP_REVOKED,
        CapError::NoMemory => NO_MEMORY,
        CapError::InvalidArgument => INVALID_ARGUMENT,
    };
    (code, 0)
}

/// A handle argument: handles are 32 bits, a register with any of the
/// upper bits set is no handle.
fn handle_arg(v: u64) -> Result<u32, crate::cap::CapError> {
    u32::try_from(v).map_err(|_| crate::cap::CapError::InvalidHandle)
}

/// A rights or flags argument: unknown bits (also above bit 31) are refused.
fn bits_arg(v: u64) -> Result<u32, crate::cap::CapError> {
    u32::try_from(v).map_err(|_| crate::cap::CapError::InvalidArgument)
}

/// Syscalls 10-14: the capability table (0.5, ADR-0023).
///
/// * `cap_derive(handle, rights, flags)` → new handle with fewer or equal
///   rights.
/// * `cap_revoke(handle)` → number of capabilities freed below it (needs
///   `REVOKE`).
/// * `cap_close(handle)` → 0.
/// * `cap_info(handle)` → `rights | flags << 32 | kind << 40`.
/// * `endpoint_create()` → handle to a new endpoint with send, receive,
///   grant and revoke, transferable.
fn caps(nr: u64, args: [u64; 6]) -> (u64, u64) {
    use crate::cap::{flags, rights, Endpoint, Object};
    let Some(p) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    let t = p.caps();
    let r = (|| match nr {
        SYS_CAP_DERIVE => t.derive(handle_arg(args[0])?, bits_arg(args[1])?, bits_arg(args[2])?).map(u64::from),
        SYS_CAP_REVOKE => t.revoke(handle_arg(args[0])?).map(|n| n as u64),
        SYS_CAP_CLOSE => t.close(handle_arg(args[0])?).map(|()| 0),
        SYS_CAP_INFO => t.info(handle_arg(args[0])?).map(|i| u64::from(i.rights) | u64::from(i.flags) << 32 | (i.kind as u64) << 40),
        _ => {
            let e = Endpoint::create().ok_or(()).map_err(|_| crate::cap::CapError::NoMemory)?;
            let all = rights::SEND | rights::RECEIVE | rights::GRANT | rights::REVOKE;
            t.insert_root(Object::Endpoint(e), all, flags::TRANSFERABLE).map(u64::from)
        }
    })();
    match r {
        Ok(v) => (OK, v),
        Err(e) => cap_error(e),
    }
}

/// Syscall 46 `cap_badge(handle, rights, flags, badge)` → a new handle: a
/// badged, send-side child of an unbadged endpoint capability with
/// `RECEIVE` (ADR-0037, ABI 0.39). Arguments 5 and 6 must be 0.
fn cap_badge(args: [u64; 6]) -> (u64, u64) {
    let Some(p) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    if args[4] != 0 || args[5] != 0 {
        return (INVALID_ARGUMENT, 0);
    }
    let r = (|| {
        p.caps().mint_badge(handle_arg(args[0])?, bits_arg(args[1])?, bits_arg(args[2])?, args[3]).map(u64::from)
    })();
    match r {
        Ok(v) => (OK, v),
        Err(e) => cap_error(e),
    }
}

/// Syscall 47 `ipc_badge(token)` → the badge of the capability the open call
/// `token` came through, 0 for an unbadged one (ADR-0037, ABI 0.39). An unknown
/// token (answered, aborted or another process's): `INVALID_ARGUMENT`.
/// Arguments 2-6 must be 0.
fn ipc_badge(args: [u64; 6]) -> (u64, u64) {
    let Some(p) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    if args[1..].iter().any(|&a| a != 0) {
        return (INVALID_ARGUMENT, 0);
    }
    match p.ipc().badge(args[0]) {
        Some(b) => (OK, b),
        None => (INVALID_ARGUMENT, 0),
    }
}

/// Syscalls 18-20: notifications (0.5 step 3).
///
/// * `notify_create()` → handle with send, receive and revoke, transferable.
/// * `notify_signal(handle, bits)` → 0 (bits not 0, needs `SEND`).
/// * `notify_wait(handle, deadline)` → the bits, now cleared (needs
///   `RECEIVE`).
fn notify(nr: u64, args: [u64; 6]) -> (u64, u64) {
    use crate::cap::{flags, rights, Object};
    use crate::ipc::{self, Deadline, Notification};
    let Some(p) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    let killed = || p.status().is_some();
    let r = (|| -> Result<u64, u64> {
        match nr {
            SYS_NOTIFY_CREATE => {
                let n = Notification::create().ok_or(()).map_err(|_| NO_MEMORY)?;
                let all = rights::SEND | rights::RECEIVE | rights::REVOKE;
                p.caps().insert_root(Object::Notification(n), all, flags::TRANSFERABLE).map(u64::from).map_err(ipc::cap_code)
            }
            SYS_NOTIFY_SIGNAL => ipc::signal(p.caps(), handle_arg(args[0]).map_err(ipc::cap_code)?, args[1]).map(|()| 0),
            _ => ipc::wait(p.caps(), handle_arg(args[0]).map_err(ipc::cap_code)?, Deadline::from_ns(args[1]), &killed),
        }
    })();
    match r {
        Ok(v) => (OK, v),
        Err(e) => (e, 0),
    }
}

/// The IPC message descriptor in user memory (docs/ABI.md), 40 bytes:
/// `data` u64, `len` u32, `capacity` u32, `caps` [u32; 4], `cap_count` u32,
/// `reply_capacity` u32 (written by `ipc_recv`, must be 0 otherwise).
struct MsgDesc {
    data: u64,
    len: u32,
    capacity: u32,
    caps: [u32; 4],
    cap_count: u32,
}

/// The descriptor's size in u32 words (`data` is the first two).
const MSG_DESC_WORDS: usize = 10;

fn read_desc(space: &crate::mm::addrspace::AddressSpace, at: u64) -> Result<MsgDesc, u64> {
    let mut b = [[0u8; 4]; MSG_DESC_WORDS];
    space.copy_from_user(at, b.as_flattened_mut()).map_err(|_| INVALID_ARGUMENT)?;
    let [data_low, data_high, len, capacity, c0, c1, c2, c3, cap_count, reply_capacity] = b.map(u32::from_le_bytes);
    let d = MsgDesc {
        data: u64::from(data_low) | (u64::from(data_high) << 32),
        len,
        capacity,
        caps: [c0, c1, c2, c3],
        cap_count,
    };
    let max = crate::ipc::MAX_DATA as u32;
    if d.len > max || d.capacity > max || d.cap_count as usize > crate::cap::MAX_TRANSFER || reply_capacity != 0 {
        return Err(INVALID_ARGUMENT);
    }
    Ok(d)
}

/// Write what arrived into the descriptor at `at` and the data buffer.
fn write_back(space: &crate::mm::addrspace::AddressSpace, at: u64, d: &MsgDesc, data: &[u8], handles: &[u32; 4], count: usize, reply_capacity: u32) -> Result<(), u64> {
    space.copy_to_user(d.data, data).map_err(|_| INVALID_ARGUMENT)?;
    // From `caps` to the end of the descriptor.
    let [h0, h1, h2, h3] = *handles;
    let tail = [h0, h1, h2, h3, count as u32, reply_capacity].map(u32::to_le_bytes);
    // `len` at 8; `capacity` (12..16) is left as the program wrote it.
    let len_at = at.checked_add(8).ok_or(INVALID_ARGUMENT)?;
    let caps_at = at.checked_add(16).ok_or(INVALID_ARGUMENT)?;
    space.copy_to_user(len_at, &(data.len() as u32).to_le_bytes()).map_err(|_| INVALID_ARGUMENT)?;
    space.copy_to_user(caps_at, tail.as_flattened()).map_err(|_| INVALID_ARGUMENT)
}

/// The data `d` points at, copied into a fallibly allocated buffer.
fn read_data(space: &crate::mm::addrspace::AddressSpace, d: &MsgDesc) -> Result<alloc::vec::Vec<u8>, u64> {
    let mut v = alloc::vec::Vec::new();
    v.try_reserve_exact(d.len as usize).map_err(|_| NO_MEMORY)?;
    v.resize(d.len as usize, 0);
    space.copy_from_user(d.data, &mut v).map_err(|_| INVALID_ARGUMENT)?;
    Ok(v)
}

/// Syscalls 15-17: synchronous IPC (0.5 step 2, `crate::ipc`).
///
/// * `ipc_call(handle, msg, deadline)` → 0; the reply replaces the message.
/// * `ipc_recv(handle, msg, deadline)` → token for `ipc_reply`.
/// * `ipc_reply(token, msg)` → 0.
fn ipc(nr: u64, args: [u64; 6]) -> (u64, u64) {
    use crate::ipc::{self, Deadline};
    let Some(p) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    let space = p.space();
    let killed = || p.status().is_some();
    let r = (|| -> Result<u64, u64> {
        let d = read_desc(space, args[1])?;
        let buffer_len = match nr {
            SYS_IPC_CALL => d.len.max(d.capacity),
            SYS_IPC_RECV => d.capacity,
            _ => d.len,
        };
        if !user_buffer(d.data, u64::from(buffer_len)) {
            return Err(INVALID_ARGUMENT);
        }
        match nr {
            SYS_IPC_CALL => {
                let h = handle_arg(args[0]).map_err(ipc::cap_code)?;
                let data = read_data(space, &d)?;
                let caps = &d.caps[..d.cap_count as usize];
                let r = ipc::call(p.caps(), h, data, caps, d.capacity as usize, Deadline::from_ns(args[2]), &killed)?;
                write_back(space, args[1], &d, &r.data, &r.handles, r.count, 0)?;
                Ok(0)
            }
            SYS_IPC_RECV => {
                let h = handle_arg(args[0]).map_err(ipc::cap_code)?;
                if d.len != 0 || d.cap_count != 0 {
                    return Err(INVALID_ARGUMENT);
                }
                let r = ipc::recv(p.caps(), p.ipc(), h, d.capacity as usize, Deadline::from_ns(args[2]), &killed)?;
                if let Err(e) = write_back(space, args[1], &d, &r.data, &r.handles, r.count, r.reply_capacity) {
                    // The program cannot learn the token: do not leave the
                    // caller waiting for a reply that never comes.
                    ipc::abort(p.ipc(), r.token);
                    return Err(e);
                }
                Ok(r.token)
            }
            _ => {
                let data = read_data(space, &d)?;
                ipc::reply(p.caps(), p.ipc(), args[0], data, &d.caps[..d.cap_count as usize])?;
                Ok(0)
            }
        }
    })();
    match r {
        Ok(v) => (OK, v),
        Err(e) => (e, 0),
    }
}

/// Sidorna `[addr, addr + len)`, om intervallet är sidjusterat, inte tomt
/// och helt i användarhalvan.
fn user_pages(addr: u64, len: u64) -> Option<(u64, u64)> {
    use crate::mm::PAGE_SIZE;
    if addr % PAGE_SIZE != 0 || len % PAGE_SIZE != 0 || len == 0 {
        return None;
    }
    let pages = len / PAGE_SIZE;
    user_buffer(addr, len).then_some((addr, pages))
}

/// `mem_map(addr, len, flags)`: nollställt minne på en fast, sidjusterad
/// adress. Skrivbart och körbart samtidigt ger `WX_VIOLATION`; bara körbart
/// ger `NOT_SUPPORTED` i 0.4 (JIT med växling W<->X kommer som capability).
/// Allt eller inget: misslyckas en sida tas de redan mappade bort igen.
/// Värde: antal mappade sidor.
///
/// With `MAP_FILLED` the pages hold a copy of the `len` bytes at `source` before any thread sees them, and may
/// be code from the start with a `new-code` capability (ADR-0061).
fn mem_map([addr, len, flags, source, code, rest]: [u64; 6]) -> (u64, u64) {
    use crate::arch::paging::Access;
    use crate::mm::MapFlags;
    if flags & MAP_LENT != 0 {
        return mem_map_lent([addr, len, flags, source, code, rest]);
    }
    if flags & MAP_FOR_APPS != 0 {
        return mem_map_for_apps([addr, len, flags, source, code, rest]);
    }
    let filled = flags & MAP_FILLED != 0;
    if flags & MAP_TO_LEND != 0 && flags != MAP_FILLED | MAP_TO_LEND {
        return (INVALID_ARGUMENT, 0);
    }
    if flags & !(MAP_WRITE | MAP_EXEC | MAP_ON_DEMAND | MAP_FILLED | MAP_TO_LEND) != 0 || filled && flags & MAP_ON_DEMAND != 0 {
        return (INVALID_ARGUMENT, 0);
    }
    if flags & MAP_WRITE != 0 && flags & MAP_EXEC != 0 {
        return (WX_VIOLATION, 0);
    }
    let exec = flags & MAP_EXEC != 0;
    if exec && !filled {
        return (NOT_SUPPORTED, 0);
    }
    // To lend: the notification for when programs wait for memory, and its bits.
    let to_lend = flags & MAP_TO_LEND != 0;
    if filled && (!to_lend && (rest != 0 || !exec && code != 0) || !user_buffer(source, len)) {
        return (INVALID_ARGUMENT, 0);
    }
    let Some((addr, pages)) = user_pages(addr, len) else { return (INVALID_ARGUMENT, 0) };
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    if exec {
        if let Err(e) = may_make_code(&p, code) {
            return (e, 0);
        }
        p.about_to_make_code("filled");
    }
    let fl = if flags & MAP_WRITE != 0 { MapFlags::RW } else { MapFlags::READ };
    // Kvot, mappning och återställning under ett grepp om rymdens lås
    // (DOS-031): samtidiga anrop kan inte tillsammans gå över gränsen, och
    // ett misslyckat anrop tar bara bort sina egna sidor.
    if to_lend && (code, rest) != (0, 0) {
        use crate::cap::{Object, rights};
        if p.account() != crate::mm::frame::Account::Trusted || rest == 0 {
            return (INVALID_ARGUMENT, 0);
        }
        let Ok(told) = handle_arg(code) else { return (INVALID_HANDLE, 0) };
        match p.caps().object(told, rights::SEND) {
            Ok(Object::Notification(n)) => crate::mm::given_back::ask_from_now(n, rest),
            Ok(_) => return (CAP_DENIED, 0),
            Err(e) => return (crate::ipc::cap_code(e), 0),
        }
    }
    let map = || if filled {
        let access = match (exec, fl.write) {
            (true, _) => Access::ReadExecute,
            (false, true) => Access::ReadWrite,
            (false, false) => Access::Read,
        };
        if flags & MAP_TO_LEND != 0 {
            p.space().map_to_lend(addr, pages, source, p.page_limit())
        } else {
            p.space().map_filled(addr, pages, source, access, p.page_limit())
        }
    } else if flags & MAP_ON_DEMAND != 0 {
        p.space().map_on_demand(addr, pages, fl.write, p.page_limit())
    } else {
        p.space().map_new(addr, pages, fl, p.page_limit())
    };
    let mapped = if p.account() == crate::mm::frame::Account::Apps {
        use crate::mm::addrspace::MapNewError;
        let short = |e: &MapNewError| matches!(e, MapNewError::NoMemory | MapNewError::Map(crate::mm::MapError::OutOfMemory));
        crate::mm::given_back::wait_for(crate::mm::given_back::Need::Pages(pages), short, &|| p.status().is_some(), map)
    } else {
        map()
    };
    new_pages(mapped, pages)
}

/// `mem_map` with `MAP_FOR_APPS` (ADR-0074): only one of Toren's own programs may, and only the one that has the screen.
fn mem_map_for_apps([addr, len, flags, source, code, rest]: [u64; 6]) -> (u64, u64) {
    if flags != MAP_FOR_APPS | MAP_WRITE || source != 0 || code != 0 || rest != 0 {
        return (INVALID_ARGUMENT, 0);
    }
    let Some((addr, pages)) = user_pages(addr, len) else { return (INVALID_ARGUMENT, 0) };
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    if p.space().account() != crate::mm::frame::Account::Trusted || crate::display::holder() != p.id {
        return (CAP_DENIED, 0);
    }
    new_pages(p.space().map_for_apps(addr, pages, p.page_limit()), pages)
}

/// The answer of `mem_map`.
fn new_pages(mapped: Result<(), crate::mm::addrspace::MapNewError>, pages: u64) -> (u64, u64) {
    use crate::mm::addrspace::MapNewError;
    match mapped {
        Ok(()) => (OK, pages),
        // Också när en mellanliggande sidtabell inte kan skapas (DOS-034).
        Err(MapNewError::Quota | MapNewError::NoMemory | MapNewError::Map(crate::mm::MapError::OutOfMemory)) => (NO_MEMORY, 0),
        Err(MapNewError::BadRange | MapNewError::Map(_)) => (INVALID_ARGUMENT, 0),
    }
}

/// `mem_map` with `MAP_LENT` (ADR-0066): from page `first` of the object, to read or with `MAP_EXEC` as code.
fn mem_map_lent([addr, len, flags, object, code, first]: [u64; 6]) -> (u64, u64) {
    use crate::arch::paging::Access;
    use crate::cap::{Object, rights};
    let exec = flags & MAP_EXEC != 0;
    if flags & !MAP_EXEC != MAP_LENT || !exec && code != 0 {
        return (INVALID_ARGUMENT, 0);
    }
    let Some((addr, pages)) = user_pages(addr, len) else { return (INVALID_ARGUMENT, 0) };
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    if exec {
        if let Err(e) = may_make_code(&p, code) {
            return (e, 0);
        }
    }
    let Ok(object) = handle_arg(object) else { return (INVALID_HANDLE, 0) };
    let object = match p.caps().object(object, rights::MAP | rights::READ) {
        Ok(Object::Memory(object)) => object,
        Ok(_) => return (CAP_DENIED, 0),
        Err(e) => return (crate::ipc::cap_code(e), 0),
    };
    let Some(part) = object.part(first, pages) else { return (INVALID_ARGUMENT, 0) };
    let access = if exec { Access::ReadExecute } else { Access::Read };
    // Code from a file, such as a library, is not new. Pages that the program lent out itself are.
    if exec && !object.is_lent_by_toren() {
        p.about_to_make_code("lent");
    }
    new_pages(p.space().map_lent(addr, &object, part, access, p.page_limit()), pages)
}

/// `mem_create(pages, source)`: a new memory object of `pages` zeroed pages, charged to the caller's quota for as
/// long as it exists. Value: a handle with READ, WRITE, MAP and REVOKE,
/// transferable. With `source` it has the caller's own pages from there, which nobody can write to, and the handle has no WRITE
/// (`AddressSpace::lend`).
///
/// With `FOR_APPS` as `source` a program that Toren itself needs gets zeroed pages of the memory for ordinary programs, beside its
/// quota (`AddressSpace::create_object_for_apps`).
fn mem_create(pages: u64, source: u64) -> (u64, u64) {
    /// No address of pages.
    const FOR_APPS: u64 = 1;
    use crate::cap::{Object, flags, rights};
    use crate::mm::memobj::CreateError;
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let lent = source != 0 && source != FOR_APPS;
    let made = if source == FOR_APPS {
        p.space().create_object_for_apps(pages)
    } else if lent {
        p.space().lend(source, pages, p.page_limit())
    } else if p.account() == crate::mm::frame::Account::Apps {
        let short = |e: &CreateError| matches!(e, CreateError::NoMemory);
        crate::mm::given_back::wait_for(crate::mm::given_back::Need::Fixed(pages), short, &|| p.status().is_some(), || p.space().create_object(pages, p.page_limit()))
    } else {
        p.space().create_object(pages, p.page_limit())
    };
    let obj = match made {
        Ok(o) => o,
        Err(CreateError::BadSize) => return (INVALID_ARGUMENT, 0),
        Err(CreateError::Quota | CreateError::NoMemory) => return (NO_MEMORY, 0),
    };
    let all = rights::READ | rights::MAP | rights::REVOKE | if lent { 0 } else { rights::WRITE };
    match p.caps().insert_root(Object::Memory(obj), all, flags::TRANSFERABLE) {
        Ok(h) => (OK, u64::from(h)),
        Err(e) => (crate::ipc::cap_code(e), 0),
    }
}

/// `mem_map_object(handle, addr, flags, notify, bits, part)`: map the object
/// from `addr`: all of it, or with `part` the pages from its bits 0-31, as
/// many as bits 32-63 say (`INVALID_ARGUMENT` if the object has not got them). Needs MAP and READ, and WRITE for `MAP_WRITE`.
/// Executable mappings of shared memory are refused (`NOT_SUPPORTED`; W^X
/// across processes needs its own rules). If a capability above `handle`
/// is revoked, the mapping is cut (read-only pages show zeros, writable
/// pages are unmapped) and, when `notify` is a notification handle (needs
/// SEND; 0 = none), `bits` (not 0) are raised in it. Value: page count.
fn mem_map_object([handle, addr, flags, notify, bits, part]: [u64; 6]) -> (u64, u64) {
    use crate::cap::{Object, rights};
    use crate::mm::addrspace::MapObjectError;
    use crate::mm::memobj::{MapThroughError, MemObject};
    if flags & !(MAP_WRITE | MAP_EXEC) != 0 {
        return (INVALID_ARGUMENT, 0);
    }
    if flags & MAP_WRITE != 0 && flags & MAP_EXEC != 0 {
        return (WX_VIOLATION, 0);
    }
    if flags & MAP_EXEC != 0 {
        return (NOT_SUPPORTED, 0);
    }
    if (notify == 0) != (bits == 0) {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let Ok(h) = handle_arg(handle) else { return (INVALID_HANDLE, 0) };
    let notify = if notify == 0 {
        None
    } else {
        let Ok(nh) = handle_arg(notify) else { return (INVALID_HANDLE, 0) };
        match p.caps().object(nh, rights::SEND) {
            Ok(Object::Notification(n)) => Some((n, bits)),
            Ok(_) => return (CAP_DENIED, 0),
            Err(e) => return (crate::ipc::cap_code(e), 0),
        }
    };
    let writable = flags & MAP_WRITE != 0;
    let need = rights::MAP | rights::READ | if writable { rights::WRITE } else { 0 };
    // The kind first, so that no node is made for another kind of object.
    match p.caps().object(h, need) {
        Ok(Object::Memory(_)) => {}
        // Another kind of object: the right to map it does not exist.
        Ok(_) => return (CAP_DENIED, 0),
        Err(e) => return (crate::ipc::cap_code(e), 0),
    }
    let (node, obj) = match p.caps().derive_mapping(h, need) {
        Ok((node, Object::Memory(m))) => (node, m),
        Ok((node, _)) => {
            crate::cap::close_mapping_node(node);
            return (CAP_DENIED, 0);
        }
        Err(e) => return (crate::ipc::cap_code(e), 0),
    };
    let part = if part == 0 { Some(obj.whole()) } else { obj.part(part & 0xffff_ffff, part >> 32) };
    let Some(part) = part else {
        crate::cap::close_mapping_node(node);
        return (INVALID_ARGUMENT, 0);
    };
    match MemObject::map_through(&obj, part, node, p.space(), addr, writable, p.id, notify, p.page_limit()) {
        Ok(n) => (OK, n),
        Err(MapThroughError::NoMemory | MapThroughError::Map(MapObjectError::NoMemory)) => (NO_MEMORY, 0),
        Err(MapThroughError::Revoked | MapThroughError::Map(MapObjectError::Revoked)) => (CAP_REVOKED, 0),
        Err(MapThroughError::Map(MapObjectError::BadRange | MapObjectError::Overlap)) => (INVALID_ARGUMENT, 0),
    }
}

/// `display_info(handle, buf, len)`: the screen's geometry and pixel
/// format (24 bytes, `display::DisplayInfo::encode`) into `buf`; `len` must
/// be at least 24. `handle` must be the screen (`display` in the startup
/// block) with `READ`; another memory object or kind: `CAP_DENIED`.
/// Value: bytes written.
fn display_info(handle: u64, buf: u64, len: u64) -> (u64, u64) {
    use crate::cap::{Object, rights};
    use crate::display::INFO_SIZE;
    if len < INFO_SIZE as u64 || !user_buffer(buf, len) {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let Ok(h) = handle_arg(handle) else { return (INVALID_HANDLE, 0) };
    match p.caps().object(h, rights::READ) {
        Ok(Object::Memory(m)) if crate::display::is_display(&m) => {}
        Ok(_) => return (CAP_DENIED, 0),
        Err(e) => return (crate::ipc::cap_code(e), 0),
    }
    let Some(info) = crate::display::info() else { return (CAP_DENIED, 0) };
    match p.space().copy_to_user(buf, &info.encode()) {
        Ok(()) => (OK, INFO_SIZE as u64),
        Err(_) => (INVALID_ARGUMENT, 0),
    }
}

/// The input queue behind `h` (an `input` capability with `RECEIVE`).
fn input_queue(p: &crate::process::Process, handle: u64) -> Result<crate::mm::tryarc::TryArc<crate::input::InputQueue>, u64> {
    use crate::cap::{Object, rights};
    let h = handle_arg(handle).map_err(|_| INVALID_HANDLE)?;
    match p.caps().object(h, rights::RECEIVE) {
        Ok(Object::Input(q)) => Ok(q),
        Ok(_) => Err(CAP_DENIED),
        Err(e) => Err(crate::ipc::cap_code(e)),
    }
}

/// `input_read(handle, buf, max)`: take up to `max` (1 to 32) keyboard and
/// mouse events, 16 bytes each, into `buf`; never blocks. Value: events
/// written (0 = none waiting).
fn input_read(handle: u64, buf: u64, max: u64) -> (u64, u64) {
    use crate::input::{EVENT_SIZE, Event};
    const MAX: usize = 32;
    let Ok(max @ 1..=MAX) = usize::try_from(max) else {
        return (INVALID_ARGUMENT, 0);
    };
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let q = match input_queue(&p, handle) {
        Ok(q) => q,
        Err(e) => return (e, 0),
    };
    // Check the buffer before taking events, so none are lost to a bad
    // pointer.
    let mut out = [[0u8; EVENT_SIZE]; MAX];
    if p.space().copy_to_user(buf, out[..max].as_flattened()).is_err() {
        return (INVALID_ARGUMENT, 0);
    }
    let mut events = [Event { kind: 0, code: 0, value: 0, time_ms: 0 }; MAX];
    let n = q.read(&mut events[..max]);
    for (b, e) in out.iter_mut().zip(&events[..n]) {
        *b = e.encode();
    }
    match p.space().copy_to_user(buf, out[..n].as_flattened()) {
        Ok(()) => (OK, n as u64),
        Err(_) => (INVALID_ARGUMENT, 0),
    }
}

/// `input_push(handle, keys, count)`: add `count` (1 to 32) whole keys,
/// little-endian u16 each (bits 0-6 the set-1 code, bit 7 released, bit 8
/// the `0xE0` prefix, other bits 0), to the keyboard input, as a keyboard
/// would. Needs a `input-source` capability with `SEND`, which only the
/// kernel's own keyboard drivers get. All keys or none: `WOULD_BLOCK` when
/// the queue lacks room. Value: 0.
fn input_push(handle: u64, keys: u64, count: u64) -> (u64, u64) {
    use crate::cap::{Object, rights};
    use crate::input::{PUSH_MAX, push_keys, valid_key_entry};
    let Ok(count @ 1..=PUSH_MAX) = usize::try_from(count) else {
        return (INVALID_ARGUMENT, 0);
    };
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let Ok(h) = handle_arg(handle) else { return (INVALID_HANDLE, 0) };
    match p.caps().object(h, rights::SEND) {
        Ok(Object::InputSource(_)) => {}
        Ok(_) => return (CAP_DENIED, 0),
        Err(e) => return (crate::ipc::cap_code(e), 0),
    }
    let mut bytes = [[0u8; 2]; PUSH_MAX];
    if p.space().copy_from_user(keys, bytes[..count].as_flattened_mut()).is_err() {
        return (INVALID_ARGUMENT, 0);
    }
    let mut entries = [0u16; PUSH_MAX];
    for (entry, pair) in entries.iter_mut().zip(&bytes[..count]) {
        *entry = u16::from_le_bytes(*pair);
        if !valid_key_entry(*entry) {
            return (INVALID_ARGUMENT, 0);
        }
    }
    if push_keys(&entries[..count]) { (OK, 0) } else { (WOULD_BLOCK, 0) }
}

/// `pointer_push(handle, dx, dy, wheel, buttons)`: pointer motion (x
/// right, y down) and wheel (positive up), each a sign-extended i32, then
/// button changes: `buttons` bits 0-2 = which of left, right, middle
/// changed, bits 8-10 = their new state (1 down), other bits 0. Needs SEND
/// on an `input-source` capability. Goes only to the program that owns
/// the screen (the console has no pointer); dropped when nobody does.
/// Value: 0.
fn pointer_push(args: [u64; 6]) -> (u64, u64) {
    use crate::cap::{Object, rights};
    let axis = |v: u64| i32::try_from(v as i64).ok();
    let (Some(dx), Some(dy), Some(wheel)) = (axis(args[1]), axis(args[2]), axis(args[3])) else {
        return (INVALID_ARGUMENT, 0);
    };
    let buttons = args[4];
    if buttons & !0x707 != 0 || args[5] != 0 {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let Ok(h) = handle_arg(args[0]) else { return (INVALID_HANDLE, 0) };
    match p.caps().object(h, rights::SEND) {
        Ok(Object::InputSource(_)) => {}
        Ok(_) => return (CAP_DENIED, 0),
        Err(e) => return (crate::ipc::cap_code(e), 0),
    }
    crate::input::push_pointer(dx, dy, wheel, buttons as u8, (buttons >> 8) as u8);
    (OK, 0)
}

/// `power(handle, action)`: 1 = power off, 2 = restart. Needs SEND on a
/// `power` capability, which only the desktop compositor gets. A kernel
/// thread then stops the file service and the drivers and cuts the power
/// (`crate::power`); the call returns 0 at once and the caller keeps
/// running until the end.
fn power(args: [u64; 6]) -> (u64, u64) {
    use crate::power::Action;
    let action = match args[1] {
        1 => Action::PowerOff,
        2 => Action::Restart,
        _ => return (INVALID_ARGUMENT, 0),
    };
    if args[2..].iter().any(|&a| a != 0) {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let Ok(h) = handle_arg(args[0]) else { return (INVALID_HANDLE, 0) };
    if let Err(code) = crate::power::authorized(p.caps(), h) {
        return (code, 0);
    }
    match crate::power::request(action) {
        Ok(()) => (OK, 0),
        Err(()) => (NO_MEMORY, 0),
    }
}

/// Largest `random_fill` request, as `getentropy` allows.
pub const RANDOM_FILL_MAX: u64 = 256;

/// `random_fill(buf, len)`: `len` (1 to 256) random bytes from the kernel's
/// generator (`crate::entropy`) into `buf`. Value: 1 if a hardware seed
/// source seeded it, 0 if only timing jitter did (no key material then).
/// Needs no capability, like `clock_get`.
fn random_fill(args: [u64; 6]) -> (u64, u64) {
    let (buf, len) = (args[0], args[1]);
    if len == 0 || len > RANDOM_FILL_MAX || !user_buffer(buf, len) || args[2..].iter().any(|&a| a != 0) {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let mut bytes = [0u8; RANDOM_FILL_MAX as usize];
    let out = &mut bytes[..len as usize];
    let quality = crate::entropy::fill(out);
    let copied = p.space().copy_to_user(buf, out);
    for b in bytes.iter_mut() {
        // SAFETY: a valid, exclusive reference; volatile so the wipe is kept.
        unsafe { core::ptr::write_volatile(b, 0) };
    }
    match copied {
        Ok(()) => (OK, quality as u64),
        Err(_) => (INVALID_ARGUMENT, 0),
    }
}

/// `input_bind(handle, notify, bits)`: raise `bits` in notification
/// `notify` (needs `SEND`) whenever events arrive, at once if some are
/// waiting; replaces an earlier binding. `notify` and `bits` both 0 remove
/// it. Value: 0.
fn input_bind(handle: u64, notify: u64, bits: u64) -> (u64, u64) {
    use crate::cap::{Object, rights};
    if (notify == 0) != (bits == 0) {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let q = match input_queue(&p, handle) {
        Ok(q) => q,
        Err(e) => return (e, 0),
    };
    let binding = if notify == 0 {
        None
    } else {
        let Ok(nh) = handle_arg(notify) else { return (INVALID_HANDLE, 0) };
        match p.caps().object(nh, rights::SEND) {
            Ok(Object::Notification(n)) => Some((n, bits)),
            Ok(_) => return (CAP_DENIED, 0),
            Err(e) => return (crate::ipc::cap_code(e), 0),
        }
    };
    q.bind(binding);
    (OK, 0)
}

/// `endpoint_bind(handle, notify, bits)` (GUI-017): raise `bits` in
/// notification `notify` (needs `SEND`) whenever a call is queued on
/// endpoint `handle` (needs `RECEIVE`) or its last sender goes, at once if
/// calls are waiting or no sender is left; replaces an earlier binding.
/// `notify` and `bits` both 0 remove it. A server with many endpoints then
/// sleeps in one `notify_wait`. Value: 0.
fn endpoint_bind(handle: u64, notify: u64, bits: u64) -> (u64, u64) {
    use crate::cap::{Object, rights};
    if (notify == 0) != (bits == 0) {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let Ok(h) = handle_arg(handle) else { return (INVALID_HANDLE, 0) };
    let binding = if notify == 0 {
        None
    } else {
        let Ok(nh) = handle_arg(notify) else { return (INVALID_HANDLE, 0) };
        match p.caps().object(nh, rights::SEND) {
            Ok(Object::Notification(n)) => Some((n, bits)),
            Ok(_) => return (CAP_DENIED, 0),
            Err(e) => return (crate::ipc::cap_code(e), 0),
        }
    };
    match crate::ipc::bind_endpoint(p.caps(), h, binding) {
        Ok(()) => (OK, 0),
        Err(e) => (e, 0),
    }
}

/// `mem_read_only(addr, len)` (DOS-234): take write access away from the
/// process's own pages in the range, all or nothing. There is no call that
/// gives it back. A program uses it on its relocated pointer tables.
/// Value: page count.
fn mem_read_only([addr, len, rest @ ..]: [u64; 6]) -> (u64, u64) {
    let Some((addr, pages)) = user_pages(addr, len) else { return (INVALID_ARGUMENT, 0) };
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    if rest != [0; 4] || !p.space().make_read_only(addr, pages) {
        return (INVALID_ARGUMENT, 0);
    }
    (OK, pages)
}

/// `mem_protect(addr, len, access)`: what the program may do with its own
/// pages from `mem_map` from now on: nothing (0), read (`PROTECT_READ`), or
/// read and write, or read and execute (`may_make_code`). All or nothing. Not
/// pages that `mem_read_only` has locked. Value: page count.
fn mem_protect([addr, len, access, code, rest @ ..]: [u64; 6]) -> (u64, u64) {
    use crate::arch::paging::Access;
    use crate::mm::addrspace::ProtectError;
    if access & (PROTECT_WRITE | PROTECT_EXEC) == PROTECT_WRITE | PROTECT_EXEC {
        return (WX_VIOLATION, 0);
    }
    const READ_WRITE: u64 = PROTECT_READ | PROTECT_WRITE;
    const READ_EXEC: u64 = PROTECT_READ | PROTECT_EXEC;
    let access = match access {
        0 => Access::None,
        PROTECT_READ => Access::Read,
        READ_WRITE => Access::ReadWrite,
        READ_EXEC => Access::ReadExecute,
        // The hardware has no pages that can only be written or executed.
        _ => return (INVALID_ARGUMENT, 0),
    };
    if rest != [0; 2] || access != Access::ReadExecute && code != 0 {
        return (INVALID_ARGUMENT, 0);
    }
    let Some((addr, pages)) = user_pages(addr, len) else { return (INVALID_ARGUMENT, 0) };
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    if access == Access::ReadExecute {
        if let Err(e) = may_make_code(&p, code) {
            return (e, 0);
        }
        p.about_to_make_code("protected");
    }
    // Pages that it shares with others need new ones when it may write there.
    let need = crate::mm::given_back::Need::AtMost(pages);
    let ordinary = p.account() == crate::mm::frame::Account::Apps;
    let short = |e: &ProtectError| ordinary && matches!(e, ProtectError::NoMemory);
    match crate::mm::given_back::wait_for(need, short, &|| p.status().is_some(), || p.space().protect(addr, pages, access)) {
        Ok(()) => (OK, pages),
        Err(ProtectError::NotChangeable) => (INVALID_ARGUMENT, 0),
        Err(ProtectError::NoMemory) => (NO_MEMORY, 0),
    }
}

/// Whether `p` may turn its own pages into code, with the `new-code`
/// capability `handle` (ADR-0047). So far only the runtime of a Linux program
/// may, so for native programs even the capability is not enough.
fn may_make_code(p: &crate::process::Process, handle: u64) -> Result<(), u64> {
    use crate::cap::{Object, rights};
    if p.personality() != crate::process::Personality::Linux {
        return Err(NOT_SUPPORTED);
    }
    let handle = u32::try_from(handle).map_err(|_| INVALID_HANDLE)?;
    match p.caps().object(handle, rights::EXECUTE) {
        Ok(Object::NewCode) => Ok(()),
        Ok(_) => Err(CAP_DENIED),
        Err(e) => Err(crate::ipc::cap_code(e)),
    }
}

/// `syscall_redirect(entry, code, len)`: see `process::redirect_syscalls`.
#[cfg(target_arch = "x86_64")]
fn syscall_redirect([entry, code, len, rest @ ..]: [u64; 6]) -> (u64, u64) {
    use crate::process::RedirectError;
    if rest != [0; 3] {
        return (INVALID_ARGUMENT, 0);
    }
    match crate::process::redirect_syscalls(entry, code, len) {
        Ok(()) => (OK, 0),
        Err(RedirectError::NotSupported) => (NOT_SUPPORTED, 0),
        Err(RedirectError::Invalid) => (INVALID_ARGUMENT, 0),
    }
}

/// `mem_unmap(addr, len)`: ta bort mappningarna i intervallet (sidor som
/// inte var mappade hoppas över). Värde: antal borttagna sidor.
fn mem_unmap(addr: u64, len: u64) -> (u64, u64) {
    let Some((addr, pages)) = user_pages(addr, len) else { return (INVALID_ARGUMENT, 0) };
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    // One TLB shootdown per batch, not per page (DOS-037).
    (OK, p.space().unmap_range(addr, pages))
}


/// `hw_log(0, buf, len)`: `syslog::hardware_step`. `hw_log(1, handle, on)`: turn the hardware log on
/// (1) or off (0); needs a system information capability, as reading it does. Value: 0.
fn hw_log([op, a, b, rest @ ..]: [u64; 6]) -> (u64, u64) {
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    match op {
        _ if rest != [0; 3] => (INVALID_ARGUMENT, 0),
        0 => crate::syslog::hardware_step(&p, a, b),
        1 if b <= 1 => {
            let Ok(handle) = handle_arg(a) else { return (INVALID_HANDLE, 0) };
            match crate::sysinfo::authorized(p.caps(), handle) {
                Err(e) => (e, 0),
                Ok(()) if crate::syslog::turn_hardware(b == 1) => (OK, 0),
                Ok(()) => (NO_MEMORY, 0),
            }
        }
        _ => (INVALID_ARGUMENT, 0),
    }
}

/// What a driver asked of its device, for the hardware log.
fn device_step(status: u64, what: core::fmt::Arguments) {
    if !crate::syslog::hardware_on() {
        return;
    }
    if let Some(p) = crate::sched::current_process() {
        crate::syslog::hardware(p.id, p.name(), format_args!("{what}: {}", if status == OK { "ok" } else { "refused" }));
    }
}

/// `pci_config_write(device, offset, value)`: only what a guest's Broadcom Wi-Fi driver needs.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
#[inline(never)] // its own stack frame: see `dispatch`
fn pci_config_write([handle, offset, value, rest @ ..]: [u64; 6]) -> (u64, u64) {
    use crate::cap::{Object, rights};
    let Some(process) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    let Ok(handle) = handle_arg(handle) else { return (INVALID_HANDLE, 0) };
    let Ok(value) = u32::try_from(value) else { return (INVALID_ARGUMENT, 0) };
    if rest != [0; 3] {
        return (INVALID_ARGUMENT, 0);
    }
    let result = match process.caps().object(handle, rights::WRITE) {
        Ok(Object::PciDevice(device)) => device.write_config(process.id, offset, value),
        Ok(_) => return (CAP_DENIED, 0),
        Err(error) => Err(error),
    };
    (result.map_or_else(crate::ipc::cap_code, |()| OK), 0)
}

fn pci_config_read(handle: u64, offset: u64) -> (u64, u64) {
    use crate::cap::{Object, rights};
    let Some(process) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    let Ok(handle) = handle_arg(handle) else { return (INVALID_HANDLE, 0) };
    match process.caps().object(handle, rights::READ) {
        Ok(Object::PciDevice(device)) => match device.read_config(offset) {
            Some(value) => (OK, u64::from(value)),
            None => (INVALID_ARGUMENT, 0),
        },
        Ok(_) => (CAP_DENIED, 0),
        Err(error) => (crate::ipc::cap_code(error), 0),
    }
}

fn pci_map_mmio([handle, bar, offset, addr, len, flags]: [u64; 6]) -> (u64, u64) {
    use crate::cap::{CapError, Object, rights};
    use crate::mm::addrspace::MapObjectError;
    use crate::mm::memobj::{MapThroughError, MemObject};

    if flags & !MAP_WRITE != 0 || user_pages(addr, len).is_none() {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(process) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    let Ok(handle) = handle_arg(handle) else { return (INVALID_HANDLE, 0) };
    let mut denial = None;
    let mut subpage = None;
    // A writable mapping needs WRITE as well (DOS-199): READ alone gives
    // read-only registers, as for memory objects.
    let need = rights::READ | if flags & MAP_WRITE != 0 { rights::WRITE } else { 0 };
    let (node, object) = match process.caps().derive_mapping_with(handle, need, |object| {
        let Object::PciDevice(lease) = object else { return Err(CapError::Denied) };
        if lease.only_for_guests() {
            return Err(CapError::Denied);
        }
        let (interval, small) = lease.mmio_range_checked(bar, offset, len).map_err(|(error, detail)| {
            denial = Some(detail);
            error
        })?;
        subpage = small;
        MemObject::pci_device(interval.start, len / crate::mm::PAGE_SIZE, lease)
            .map(Object::Memory).ok_or(CapError::NoMemory)
    }) {
        Ok((node, Object::Memory(object))) => (node, object),
        Ok(_) => unreachable!("PCI mapping constructor returns a memory object"),
        Err(error) => {
            // Console output must run after releasing the capability and PCI locks.
            if let Some(detail) = denial {
                // A sub-page BAR's denial is always logged: real hardware
                // decides it, and the boot log must say why (#308).
                if let Some(bar) = &detail.subpage {
                    crate::arch::pci::log_subpage(bar, Some(&detail));
                }
                if crate::arch::pci::BOOT_USB_MMIO_TRACE.load(core::sync::atomic::Ordering::Acquire) {
                    crate::arch::pci::log_usb_denial(bar, offset, &detail);
                }
            }
            return (crate::ipc::cap_code(error), 0);
        }
    };
    match MemObject::map_through(
        &object, object.whole(), node, process.space(), addr, flags & MAP_WRITE != 0, process.id, None,
        process.page_limit()
    ) {
        Ok(pages) => {
            if let Some(bar) = &subpage {
                crate::arch::pci::log_subpage(bar, None);
            }
            (OK, pages)
        }
        Err(MapThroughError::NoMemory | MapThroughError::Map(MapObjectError::NoMemory)) => (NO_MEMORY, 0),
        Err(MapThroughError::Revoked | MapThroughError::Map(MapObjectError::Revoked)) => (CAP_REVOKED, 0),
        Err(MapThroughError::Map(MapObjectError::BadRange | MapObjectError::Overlap)) => (INVALID_ARGUMENT, 0),
    }
}

/// Allocate one assignment-scoped direct DMA buffer and map it into the
/// caller. The device address becomes visible only after pinning.
fn pci_dma_alloc_map([handle, addr, len, reserved0, reserved1, reserved2]: [u64; 6]) -> (u64, u64) {
    use crate::cap::{CapError, Object, rights};
    use crate::mm::addrspace::MapObjectError;
    use crate::mm::memobj::{MapThroughError, MemObject};

    const MAX_DMA_PAGES: u64 = 256;
    let Some((addr, pages)) = user_pages(addr, len).filter(|&(_, pages)| pages <= MAX_DMA_PAGES) else { return (INVALID_ARGUMENT, 0) };
    if !pages.is_power_of_two() || reserved0 | reserved1 | reserved2 != 0 {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(process) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    let Ok(handle) = handle_arg(handle) else { return (INVALID_HANDLE, 0) };
    let mut pending = None;
    let (node, object) = match process.caps().derive_mapping_with(handle, rights::MAP, |object| {
        let Object::PciDevice(device) = object else { return Err(CapError::Denied) };
        let staged = device.stage_dma(process.id, pages.trailing_zeros() as usize, process.space())?;
        let memory = MemObject::pci_dma(staged.backing.clone()).ok_or(CapError::NoMemory)?;
        pending = Some((device, staged));
        Ok(Object::Memory(memory))
    }) {
        Ok((node, Object::Memory(object))) => (node, object),
        Ok(_) => unreachable!("PCI DMA mapping constructor returns a memory object"),
        Err(error) => return (crate::ipc::cap_code(error), 0),
    };
    let (device, staged) = pending.expect("PCI DMA mapping constructor staged a buffer");
    match MemObject::map_through(
        &object, object.whole(), node, process.space(), addr, true, process.id, None,
        process.page_limit(),
    ) {
        Ok(_) => {}
        Err(MapThroughError::NoMemory | MapThroughError::Map(MapObjectError::NoMemory)) => return (NO_MEMORY, 0),
        Err(MapThroughError::Revoked | MapThroughError::Map(MapObjectError::Revoked)) => return (CAP_REVOKED, 0),
        Err(MapThroughError::Map(MapObjectError::BadRange | MapObjectError::Overlap)) => return (INVALID_ARGUMENT, 0),
    }
    match device.commit_dma(process.id, staged) {
        Ok(address) => (OK, address),
        Err((error, staged)) => {
            object.node_gone(node);
            crate::cap::close_mapping_node(node);
            drop(staged);
            (crate::ipc::cap_code(error), 0)
        }
    }
}

fn pci_enable_bus_master([handle, a, b, c, d, e]: [u64; 6]) -> (u64, u64) {
    use crate::cap::{Object, rights};
    if a | b | c | d | e != 0 {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(process) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    let Ok(handle) = handle_arg(handle) else { return (INVALID_HANDLE, 0) };
    match process.caps().object(handle, rights::MAP) {
        Ok(Object::PciDevice(device)) => match device.enable_bus_master(process.id) {
            Ok(()) => (OK, 0),
            Err(error) => (crate::ipc::cap_code(error), 0),
        },
        Ok(_) => (CAP_DENIED, 0),
        Err(error) => (crate::ipc::cap_code(error), 0),
    }
}

fn pci_irq_bind([device, notification, bits, a, b, c]: [u64; 6]) -> (u64, u64) {
    use crate::cap::{Object, rights};
    if bits == 0 || a | b | c != 0 {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(process) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    let result = (|| {
        use crate::cap::CapError;
        let Object::PciDevice(device) = process.caps().object(handle_arg(device)?, rights::MAP)? else {
            return Err(CapError::Denied);
        };
        let Object::Notification(notification) = process.caps().object(handle_arg(notification)?, rights::SEND)? else {
            return Err(CapError::Denied);
        };
        device.bind_irq(process.id, notification, bits)
    })();
    match result {
        Ok(()) => (OK, 0),
        Err(error) => (crate::ipc::cap_code(error), 0),
    }
}

/// `device`, `op`, then for op 1 (bind) `notification`, `bits`, `gsi`, `mode`; op 2 (ack)
/// and op 3 (unbind) take zeros.
#[cfg(target_arch = "x86_64")]
fn irq_line([device, op, notification, bits, gsi, mode]: [u64; 6]) -> (u64, u64) {
    use crate::cap::{CapError, Object, rights};
    let Some(process) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    let valid = match op {
        1 => bits != 0 && u32::try_from(gsi).is_ok(),
        2 | 3 => notification | bits | gsi | mode == 0,
        _ => false,
    };
    if !valid {
        return (INVALID_ARGUMENT, 0);
    }
    let result = (|| {
        let Object::PciDevice(device) = process.caps().object(handle_arg(device)?, rights::MAP)? else {
            return Err(CapError::Denied);
        };
        let bind = if op == 1 {
            let Object::Notification(notification) = process.caps().object(handle_arg(notification)?, rights::SEND)? else {
                return Err(CapError::Denied);
            };
            Some((gsi as u32, mode, notification, bits))
        } else {
            None
        };
        device.irq_line(process.id, bind, op == 2)
    })();
    match result {
        Ok(()) => (OK, 0),
        Err(error) => (crate::ipc::cap_code(error), 0),
    }
}
