//! Självtester. Samma tester körs av skalets `selftest` och av testläget
//! (`test=selftest` på bootraden, se `test.rs`), så att det som testas
//! automatiskt är exakt det som användaren kan köra för hand.
//!
//! Här finns också felen som `crash` och testläget framkallar med flit.

use crate::arch;

pub struct Test {
    /// Stabilt namn för loggar och maskinläsbar utdata. Översätts aldrig.
    pub id: &'static str,
    pub run: fn() -> bool,
}

/// Whether this kernel has the self-tests built in (cargo feature
/// `selftest`). The release kernel does not; `make test` runs them all on a
/// kernel that has them and boot-checks the release kernel separately.
pub const BUILT_IN: bool = cfg!(feature = "selftest");

/// Without the feature there are no self-tests: the test functions are not
/// compiled in at all.
#[cfg(not(feature = "selftest"))]
pub const TESTS: &[Test] = &[];

#[cfg(feature = "selftest")]
pub const TESTS: &[Test] = &[
    Test { id: "frames", run: test_frames },
    Test { id: "heap", run: test_heap },
    Test { id: "heap_grow_fault", run: test_heap_grow_fault },
    Test { id: "spawn_oom", run: test_spawn_oom },
    Test { id: "wx_refuse", run: test_refuse },
    Test { id: "sections", run: test_sections },
    Test { id: "wx_audit", run: test_audit },
    Test { id: "hhdm_readonly", run: test_hhdm_readonly },
    Test { id: "alias_detection", run: test_alias_detection },
    Test { id: "guard_pages", run: test_guard },
    Test { id: "pci_mcfg", run: || crate::arch::pci::test_mcfg() && crate::arch::pci::test_scan() },
    Test { id: "timer", run: test_timer },
    #[cfg(target_arch = "x86_64")]
    Test { id: "irq_line", run: crate::arch::pci::test_irq_line },
    #[cfg(target_arch = "x86_64")]
    Test { id: "acpi_power", run: crate::acpi::test_power_descriptors },
    Test { id: "smbios_parse", run: crate::smbios::test_parse },
    Test { id: "irq_nesting", run: test_irq_nesting },
    Test { id: "frame_ownership", run: test_frame_ownership },
    Test { id: "frame_banks", run: crate::mm::frame::test_banks },
    Test { id: "frame_promise", run: crate::mm::frame::test_promise },
    Test { id: "memory_accounts", run: crate::mm::account_test::test_accounts },
    Test { id: "memory_reserve", run: crate::mm::account_test::test_reserve },
    Test { id: "memory_steps", run: crate::mm::account_test::test_steps },
    Test { id: "program_ends", run: crate::programs::test_ends },
    Test { id: "sleep_contract", run: test_sleep },
    Test { id: "late_ticks", run: crate::alarm::test_groups },
    Test { id: "cpu_index", run: test_cpu_index },
    Test { id: "cpu_info", run: test_cpu_info },
    Test { id: "map_phys", run: test_map_phys },
    Test { id: "address_space", run: test_address_space },
    Test { id: "address_space_smp", run: test_address_space_smp },
    Test { id: "map_new", run: test_map_new },
    Test { id: "map_new_smp", run: test_map_new_smp },
    #[cfg(target_arch = "x86_64")]
    Test { id: "ist_stacks", run: crate::usertest::test_ist },
    Test { id: "user_mode", run: crate::usertest::test_user_mode },
    Test { id: "user_preempt", run: crate::usertest::test_user_preempt },
    Test { id: "user_faults", run: crate::usertest::test_user_faults },
    Test { id: "user_io", run: crate::usertest::test_user_io },
    Test { id: "user_mem", run: crate::usertest::test_user_mem },
    Test { id: "user_smp", run: crate::usertest::test_user_smp },
    Test { id: "user_image", run: crate::usertest::test_user_image },
    Test { id: "user_fpu", run: crate::usertest::fpu::test_user_fpu },
    #[cfg(target_arch = "x86_64")]
    Test { id: "fsgsbase", run: crate::usertest::test_fsgsbase },
    Test { id: "mem_map_table_oom", run: crate::usertest::test_mem_map_table_oom },
    Test { id: "user_tls", run: crate::usertest::test_user_tls },
    #[cfg(target_arch = "x86_64")]
    Test { id: "user_compat", run: crate::usertest::compat::test_user_compat },
    #[cfg(target_arch = "x86_64")]
    Test { id: "given_up_moves", run: crate::usertest::test_given_up_moves },
    Test { id: "personality", run: crate::usertest::test_personality },
    Test { id: "programs", run: crate::programs::test_programs },
    Test { id: "elf_load", run: crate::programs::test_elf_load },
    Test { id: "aslr", run: crate::programs::test_aslr },
    Test { id: "user_relro", run: crate::programs::test_user_relro },
    Test { id: "mem_protect", run: test_mem_protect },
    Test { id: "user_protect", run: crate::programs::test_user_protect },
    Test { id: "user_code", run: crate::programs::test_user_code },
    Test { id: "user_replace", run: crate::programs::test_user_replace },
    Test { id: "user_protection", run: crate::programs::test_user_protection },
    Test { id: "user_upcall", run: crate::programs::test_user_upcall },
    Test { id: "user_copy", run: crate::programs::test_user_copy },
    Test { id: "copy", run: crate::mm::copy_test::test_copy },
    Test { id: "copy_limits", run: crate::mm::copy_test::test_copy_limits },
    Test { id: "copy_smp", run: crate::mm::copy_test::test_copy_smp },
    Test { id: "copy_read_only", run: crate::mm::copy_test::test_copy_read_only },
    Test { id: "copy_read_only_smp", run: crate::mm::copy_test::test_copy_read_only_smp },
    Test { id: "lend", run: crate::mm::lend_test::test_lend },
    Test { id: "lend_limits", run: crate::mm::lend_test::test_lend_limits },
    Test { id: "for_apps", run: crate::mm::lend_test::test_for_apps },
    Test { id: "lend_smp", run: crate::mm::lend_test::test_lend_smp },
    Test { id: "map_filled", run: crate::mm::copy_test::test_map_filled },
    Test { id: "on_demand", run: crate::mm::on_demand_test::test_on_demand },
    Test { id: "on_demand_smp", run: crate::mm::on_demand_test::test_on_demand_smp },
    #[cfg(target_arch = "x86_64")]
    Test { id: "stow", run: crate::mm::stow_test::test_stow },
    Test { id: "user_demand", run: crate::programs::test_user_demand },
    Test { id: "acpi_nvs_select", run: crate::acpi::test_nvs_select },
    Test { id: "boot_table", run: crate::boot_table::test_boot_table },
    Test { id: "acpi_server", run: crate::programs::test_acpi_server },
    Test { id: "ipc_demo", run: crate::programs::test_ipc_demo },
    Test { id: "process_spawn", run: crate::programs::spawn::test_spawn },
    Test { id: "process_spawn_changing", run: crate::programs::spawn::test_spawn_changing },
    Test { id: "process_spawn_no_memory", run: crate::programs::spawn::test_spawn_no_memory },
    Test { id: "mem_objects", run: crate::mm::memobj::test_mem_objects },
    Test { id: "endpoint_bind", run: crate::ipc::test_endpoint_bind },
    #[cfg(target_arch = "x86_64")]
    Test { id: "ps2_start", run: crate::arch::test_ps2_start },
    Test { id: "input", run: crate::input::test_input },
    Test { id: "system_log", run: crate::syslog::test },
    Test { id: "console_scrollback", run: crate::console::test_scrollback },
    Test { id: "display", run: crate::display::test_display },
    Test { id: "mem_revoke", run: crate::mm::memobj::test_mem_revoke },
    Test { id: "mem_stale_record", run: crate::mm::memobj::test_mem_stale_record },
    Test { id: "mem_parts", run: crate::mm::memobj::test_mem_parts },
    Test { id: "debug_write_oom", run: crate::usertest::test_debug_write_oom },
    Test { id: "thread_exit_race", run: crate::usertest::test_thread_exit_race },
    Test { id: "caps", run: crate::cap::test_caps },
    Test { id: "power_cap", run: crate::power::test_power_cap },
    Test { id: "entropy", run: crate::entropy::test_entropy },
    Test { id: "argon2_budget", run: crate::fs::test_argon2_budget },
    Test { id: "unix_time", run: crate::time::test_unix_time },
    Test { id: "caps_smp", run: crate::cap::test_caps_smp },
    Test { id: "cap_list", run: crate::cap::test_cap_list },
    Test { id: "user_caps", run: crate::usertest::test_user_caps },
    Test { id: "ipc", run: crate::ipc::test_ipc },
    Test { id: "ipc_badge", run: crate::ipc::test_ipc_badge },
    Test { id: "user_ipc", run: crate::usertest::test_user_ipc },
    Test { id: "notify", run: crate::ipc::test_notify },
    Test { id: "notify_one", run: crate::ipc::test_notify_one },
    Test { id: "serial_line", run: crate::arch::serial_line::test },
    Test { id: "unmap_batch", run: test_unmap_batch },
    Test { id: "table_quota", run: test_table_quota },
    Test { id: "stacks", run: test_stacks },
    Test { id: "threads", run: test_threads },
    #[cfg(target_arch = "x86_64")]
    Test { id: "user_counter", run: test_user_counter },
    #[cfg(target_arch = "x86_64")]
    Test { id: "clock_speed", run: arch::test_clock_speed },
    #[cfg(target_arch = "x86_64")]
    Test { id: "power_at_rest", run: arch::rest::test },
    Test { id: "many_threads", run: test_many_threads },
    Test { id: "many_objects", run: crate::mm::memobj::test_many_objects },
    Test { id: "smp", run: test_smp },
    Test { id: "spawn_smp", run: test_spawn_smp },
    Test { id: "tlb_shootdown", run: test_tlb },
    Test { id: "page_table_isolation", run: crate::usertest::test_page_table_isolation },
    // On aarch64 the hardware does what the shootdowns do, and nothing waits.
    #[cfg(target_arch = "x86_64")]
    Test { id: "shootdown_stall", run: arch::smp::stall_check },
    Test { id: "pinned_fairness", run: test_pinned_fairness },
    Test { id: "wake_ipi", run: test_wake_ipi },
    Test { id: "spawn_ipi", run: test_spawn_ipi },
    Test { id: "core_groups", run: test_core_groups },
    Test { id: "urgent_threads", run: test_urgent_threads },
    Test { id: "time_without_bsp", run: test_time_without_bsp },
    Test { id: "paging_smp", run: test_paging_smp },
    Test { id: "slab", run: test_slab },
    Test { id: "reclaim", run: test_reclaim },
    Test { id: "events", run: test_events },
    Test { id: "json", run: test_json },
];

/// Kör alla tester, anropar `report` efter varje och lägger en händelse i
/// loggen när de är klara. Returnerar (godkända, totalt).
pub fn run_all(report: &mut dyn FnMut(&Test, bool)) -> (usize, usize) {
    let mut passed = 0;
    for test in TESTS {
        let ok = (test.run)();
        passed += ok as usize;
        report(test, ok);
    }
    use crate::event::{Event, EventId, Key, Severity};
    let severity = if passed == TESTS.len() { Severity::Info } else { Severity::Error };
    Event::new(EventId::SelftestFinished, severity)
        .with(Key::Passed, passed as u64)
        .with(Key::Total, TESTS.len() as u64)
        .emit();
    (passed, TESTS.len())
}

#[cfg(feature = "selftest")]
fn test_audit() -> bool {
    arch::paging::audit().ok()
}

#[cfg(feature = "selftest")]
fn test_frames() -> bool {
    use crate::mm::{PAGE_SIZE, frame, phys_to_virt};
    let (_, free_before) = frame::stats();
    let Some(p) = frame::alloc_block(3) else { return false };
    let bytes = |p: u64| unsafe { core::slice::from_raw_parts_mut(phys_to_virt(p), (PAGE_SIZE * 8) as usize) };
    let zeroed = bytes(p.phys()).iter().all(|&b| b == 0);
    bytes(p.phys()).fill(0xAB);
    frame::free_block(p);
    let Some(q) = frame::alloc_block(3) else { return false };
    let zeroed_again = bytes(q.phys()).iter().all(|&b| b == 0);
    frame::free_block(q);
    let (_, free_after) = frame::stats();
    zeroed && zeroed_again && free_before == free_after && frame::test_dma32_zone_choice()
}

#[cfg(feature = "selftest")]
fn test_heap() -> bool {
    use alloc::boxed::Box;
    use alloc::string::String;
    use alloc::vec::Vec;
    let (size_before, _) = crate::mm::heap::stats();
    let v: Vec<u64> = (0..300_000u64).collect(); // ~2.4 MB: tvingar heapen att växa
    let sum_ok = v.iter().sum::<u64>() == 300_000 * 299_999 / 2;
    let (size_after, _) = crate::mm::heap::stats();
    drop(v);
    let s = alloc::format!("{}-{}", "hi", 42);
    let mut text = String::from("Toren");
    text.push_str(" OS");
    // Nollställning vid free: läs (med flit) minnet efter att det frigjorts.
    // De första 16 byten används av allokatorn själv för sin fria lista.
    let b = Box::new([0xAAu8; 64]);
    let raw = Box::into_raw(b) as *const u8;
    unsafe { drop(Box::from_raw(raw as *mut [u8; 64])) };
    let wiped = (16..64).all(|i| unsafe { core::ptr::read_volatile(raw.add(i)) } == 0);
    sum_ok && size_after > size_before && s == "hi-42" && text == "Toren OS" && wiped
}

/// Kärnkodens fysiska sidor får inte vara skrivbara via HHDM (fysisk W^X).
#[cfg(feature = "selftest")]
fn test_hhdm_readonly() -> bool {
    let code = test_hhdm_readonly as *const () as u64;
    let Some((phys, _)) = arch::paging::translate(code) else { return false };
    let alias = crate::mm::phys_to_virt(phys) as u64;
    matches!(arch::paging::page_rights(alias), Some((false, false)) | None)
}

#[cfg(feature = "selftest")]
fn test_alias_detection() -> bool {
    arch::paging::test_alias_detection()
}

#[cfg(feature = "selftest")]
fn test_refuse() -> bool {
    use crate::mm::{MapError, MapFlags, TEST_MAPPING_BASE, frame};
    let Some(p) = frame::alloc() else { return false };
    let wx = MapFlags { write: true, exec: true, ..MapFlags::READ };
    let refused = |flags, expected: fn(MapError) -> bool| {
        match arch::paging::map(TEST_MAPPING_BASE, p.phys(), 4096, flags) {
            Err(error) => expected(error),
            Ok(()) => {
                assert_eq!(arch::paging::unmap(TEST_MAPPING_BASE), Some(p.phys()));
                false
            }
        }
    };
    let ok = refused(wx, |e| matches!(e, MapError::WriteAndExecute))
        & refused(MapFlags::RX, |e| matches!(e, MapError::InvalidFlags));
    frame::free_block(p);
    ok
}

static TEST_DATA: crate::sync::Mutex<u32> = crate::sync::Mutex::new(7);
#[cfg(feature = "selftest")]
static TEST_CONST: [u8; 4] = *b"W^X!";

/// An immutable static holding a pointer: rustc puts it in `.data.rel.ro`,
/// and Limine relocates it at boot (KASLR).
#[cfg(feature = "selftest")]
static TEST_RELRO: &[u8; 4] = &TEST_CONST;

#[cfg(feature = "selftest")]
fn test_sections() -> bool {
    let code = test_sections as *const () as u64;
    let rodata = TEST_CONST.as_ptr() as u64;
    let data = &TEST_DATA as *const _ as u64;
    arch::paging::page_rights(code) == Some((false, true))
        && arch::paging::page_rights(rodata) == Some((false, false))
        && arch::paging::page_rights(data) == Some((true, false))
        && test_relro()
}

/// DOS-188: the relocated range is not empty, holds `.data.rel.ro` (the
/// linker script must not let `.data` take it), its relocation was applied,
/// and every page of it is read-only and not executable. `crash:relro`
/// shows that a write to it actually faults.
#[cfg(feature = "selftest")]
fn test_relro() -> bool {
    let (start, end) = arch::paging::relro_range();
    let relro = core::ptr::addr_of!(TEST_RELRO) as u64;
    // Read through a volatile load so the check sees the relocated memory,
    // not a constant the compiler folded.
    let target = unsafe { core::ptr::read_volatile(core::ptr::addr_of!(TEST_RELRO)) };
    start % crate::mm::PAGE_SIZE == 0
        && end % crate::mm::PAGE_SIZE == 0
        && start < end
        && (start..end).contains(&relro)
        && core::ptr::eq(target, &TEST_CONST)
        && (start..end).step_by(crate::mm::PAGE_SIZE as usize).all(|v| arch::paging::page_rights(v) == Some((false, false)))
}

#[cfg(feature = "selftest")]
fn test_guard() -> bool {
    let heap_guard = crate::mm::heap::base() - crate::mm::PAGE_SIZE;
    let stack_guard = crate::mm::stack::first_guard();
    arch::paging::translate(heap_guard).is_none()
        && crate::mm::heap::is_guard(heap_guard)
        && stack_guard.map(|g| arch::paging::translate(g).is_none()).unwrap_or(false)
}

/// Kärnstackar: fyll alla platser och försök en gång till (fel utan att något
/// ändras), skapa och frigör om och om igen (samma plats återanvänds och alla
/// sidor kommer tillbaka), låt en sidallokering misslyckas mitt i (allt rullas
/// tillbaka), fel storlek vägras, och skyddsområdet under en stack är omappat.
/// Dubbel frigöring och frigöring av godtyckliga adresser kan inte skrivas
/// alls (`KernelStack` går inte att kopiera och `free` tar det som värde).
#[cfg(feature = "selftest")]
fn test_stacks() -> bool {
    use crate::mm::stack::{self, MAX_STACKS, StackError};
    use alloc::vec::Vec;
    let free_frames = || crate::mm::frame::stats().1;
    let count0 = stack::count();

    // Full kapacitet och ett försök till.
    let mut held = Vec::with_capacity(MAX_STACKS);
    let full = loop {
        match stack::alloc(1) {
            Ok(s) => held.push(s),
            Err(e) => break e == StackError::Full,
        }
    };
    let at_max = stack::count() == MAX_STACKS;
    let frames_full = free_frames();
    let again = matches!(stack::alloc(1), Err(StackError::Full));
    let unchanged = stack::count() == MAX_STACKS && free_frames() == frames_full;
    for s in held {
        stack::free(s);
    }
    let capacity = full && at_max && again && unchanged && stack::count() == count0;

    // Återanvändning: samma plats varje gång, inga sidor försvinner.
    let frames0 = free_frames();
    let Ok(first) = stack::alloc(4) else { return false };
    let top = first.top();
    stack::free(first);
    let mut reused = free_frames() == frames0;
    for _ in 0..200 {
        let Ok(s) = stack::alloc(4) else { return false };
        reused &= s.top() == top;
        stack::free(s);
    }
    reused &= stack::count() == count0 && free_frames() == frames0;

    // Simulerat fel på tredje sidan: inget ändrat, inget mappat, inget läckt.
    stack::inject_failure_at(3);
    let failed = matches!(stack::alloc(4), Err(StackError::OutOfMemory));
    let rolled_back = failed
        && stack::count() == count0
        && free_frames() == frames0
        && (1..=4).all(|i| arch::paging::translate(top - i * crate::mm::PAGE_SIZE).is_none());

    let bad_size = matches!(stack::alloc(0), Err(StackError::BadSize))
        && matches!(stack::alloc(stack::MAX_STACK_PAGES + 1), Err(StackError::BadSize));

    // Skyddsområdet: sidan under och hela resten av platsen är omappade.
    let Ok(s) = stack::alloc(2) else { return false };
    let g = stack::guard_of(&s);
    let guarded = arch::paging::translate(s.bottom()).is_some()
        && (0..stack::MAX_STACK_PAGES).all(|i| {
            let a = g - i * crate::mm::PAGE_SIZE;
            arch::paging::translate(a).is_none() && stack::is_guard(a)
        });
    stack::free(s);

    capacity && reused && rolled_back && bad_size && guarded && stack::count() == count0
}

/// Nästlade lås som släpps i annan ordning än de togs: avbrotten är
/// avstängda tills det sista släpps (DOS-006). Att `Guard` inte kan flyttas
/// till en annan tråd kontrolleras vid kompilering (sync.rs, DOS-005).
#[cfg(feature = "selftest")]
fn test_irq_nesting() -> bool {
    use crate::sync::{Mutex, irq_depth};
    static A: Mutex<u8> = Mutex::new(0);
    static B: Mutex<u8> = Mutex::new(0);
    let on_before = arch::interrupts_enabled();
    let depth_before = irq_depth();
    let a = A.lock();
    let b = B.lock();
    let both = !arch::interrupts_enabled() && irq_depth() == depth_before + 2;
    drop(a);
    let still_off = !arch::interrupts_enabled() && irq_depth() == depth_before + 1;
    drop(b);
    let restored = arch::interrupts_enabled() == on_before && irq_depth() == depth_before;
    // try_lock som misslyckas lämnar inget skydd kvar.
    let held = A.lock();
    let failed = B.try_lock().is_some() && A.try_lock().is_none();
    drop(held);
    let after_try = arch::interrupts_enabled() == on_before && irq_depth() == depth_before;
    on_before && both && still_off && restored && failed && after_try
}

/// Fysiska block: ett ägt block lämnas tillbaka med rätt storlek, övergången
/// till och från en rå adress (för mappningar) fungerar, och alla sidor kommer
/// tillbaka. Att dubbel frigöring och fel storlek stoppas visas av
/// testfallen `crash:double_free` och `crash:bad_order` (de stoppar kärnan).
#[cfg(feature = "selftest")]
fn test_frame_ownership() -> bool {
    use crate::mm::frame;
    let (_, free0) = frame::stats();
    let Some(a) = frame::alloc_block(2) else { return false };
    let Some(b) = frame::alloc() else { return false };
    let sizes = a.order() == 2 && b.order() == 0 && a.phys() % (4 * crate::mm::PAGE_SIZE) == 0;
    let used = frame::stats().1 == free0 - 5;
    let raw = b.into_raw();
    frame::free_block(a);
    // SAFETY: `raw` kom från into_raw ovan och används inte mer.
    unsafe { frame::free_raw(raw, 0) };
    sizes && used && frame::stats().1 == free0
}

/// `sleep_ms` sleeps at least the time asked for (DOS-010). The worst case is a request
/// just before a tick, which the test cannot provoke, so the deadline itself is checked
/// against the clock read before it: its tick must start at least `ms` later, and less
/// than one tick after that (DOS-222). Then one real sleep per value.
#[cfg(feature = "selftest")]
fn test_sleep() -> bool {
    use crate::time::NS_PER_TICK;
    let mut ok = true;
    for ms in [1, 10, 15, 30] {
        let ms_ns = ms * 1_000_000;
        let before = arch::monotonic_ns();
        let until = crate::sched::deadline_after_ms(ms);
        let after = arch::monotonic_ns();
        ok &= until * NS_PER_TICK >= before + ms_ns && until * NS_PER_TICK < after + ms_ns + NS_PER_TICK;
        let t0 = arch::monotonic_ns();
        crate::sched::sleep_ms(ms);
        ok &= arch::monotonic_ns() - t0 >= ms_ns;
    }
    ok && test_short_waits()
}

/// Waits of a program end on time and not at the next tick (DOS-326): never early, and in the middle far less than a tick late.
#[cfg(feature = "selftest")]
fn test_short_waits() -> bool {
    use crate::time::NS_PER_TICK;
    const WAIT_NS: u64 = 160_000;
    let mut late = [u64::MAX; 31];
    for late in &mut late {
        let until = arch::monotonic_ns() + WAIT_NS;
        let mut now = 0;
        // `block` can return early, for a wake that was meant for another wait.
        while now < until {
            crate::sched::block(until);
            now = arch::monotonic_ns();
        }
        *late = now - until;
    }
    late.sort_unstable();
    let [least, middle, most] = [late[0], late[15], late[30]].map(|ns| ns / 1000);
    crate::test::line(format_args!("short_waits late_us least={least} middle={middle} most={most}"));
    // An emulator can hold everything up now and then, so the worst one says nothing.
    middle * 1000 < NS_PER_TICK / 4
}

/// Time does not depend on CPU 0 (DOS-222): while a thread holds CPU 0 with interrupts
/// off, a thread on CPU 1 sleeps several times and must wake each time on time, before
/// CPU 0 is let go. With the tick counted by the BSP's timer interrupt alone, the first
/// sleep lasted until the park ended.
#[cfg(feature = "selftest")]
fn test_time_without_bsp() -> bool {
    use crate::sched;
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    const PARK_MS: u64 = 800;
    const SLEEP_MS: u64 = 30;
    const SLEEPS: u64 = 3;
    static PARKED: AtomicBool = AtomicBool::new(false);
    static RELEASED: AtomicBool = AtomicBool::new(false);
    /// Sleeps finished while CPU 0 was still parked.
    static IN_PARK: AtomicU64 = AtomicU64::new(0);
    /// Longest single sleep, in microseconds.
    static WORST_US: AtomicU64 = AtomicU64::new(0);
    /// Shortest single sleep, in microseconds.
    static BEST_US: AtomicU64 = AtomicU64::new(u64::MAX);
    /// Ticks that passed during the park, as seen from CPU 1.
    static PARK_TICKS: AtomicU64 = AtomicU64::new(0);
    if arch::smp::online_count() < 2 {
        return true;
    }
    for flag in [&PARKED, &RELEASED] {
        flag.store(false, Ordering::SeqCst);
    }
    IN_PARK.store(0, Ordering::SeqCst);
    WORST_US.store(0, Ordering::SeqCst);
    BEST_US.store(u64::MAX, Ordering::SeqCst);
    PARK_TICKS.store(0, Ordering::SeqCst);
    let threads = sched::list().len();
    let mut ok = sched::spawn_on(1, "test-bsp-sleeper", || {
        let start = arch::monotonic_ns();
        while !PARKED.load(Ordering::SeqCst) && arch::monotonic_ns() - start < 5_000_000_000 {
            core::hint::spin_loop();
        }
        let ticks0 = crate::time::ticks();
        for _ in 0..SLEEPS {
            let t0 = arch::monotonic_ns();
            crate::time::sleep_ms(SLEEP_MS);
            let us = (arch::monotonic_ns() - t0) / 1000;
            WORST_US.fetch_max(us, Ordering::SeqCst);
            BEST_US.fetch_min(us, Ordering::SeqCst);
            if PARKED.load(Ordering::SeqCst) && !RELEASED.load(Ordering::SeqCst) {
                IN_PARK.fetch_add(1, Ordering::SeqCst);
            }
        }
        PARK_TICKS.store(crate::time::ticks() - ticks0, Ordering::SeqCst);
    })
    .is_ok();
    ok &= sched::spawn_on(0, "test-bsp-park", || {
        let was_on = arch::interrupts_disable();
        PARKED.store(true, Ordering::SeqCst);
        let t0 = arch::monotonic_ns();
        // The TSC runs with interrupts off; the tick no longer depends on them.
        while arch::monotonic_ns() - t0 < PARK_MS * 1_000_000 {
            core::hint::spin_loop();
        }
        RELEASED.store(true, Ordering::SeqCst);
        arch::interrupts_restore(was_on);
    })
    .is_ok();
    ok &= sched::wait_threads(threads, 10_000);
    let (in_park, worst, best) = (IN_PARK.load(Ordering::SeqCst), WORST_US.load(Ordering::SeqCst), BEST_US.load(Ordering::SeqCst));
    // At least SLEEP_MS each; at most two timer periods late plus generous room for TCG.
    let good = ok && in_park == SLEEPS && best >= SLEEP_MS * 1000 && worst < (SLEEP_MS + 150) * 1000
        && PARK_TICKS.load(Ordering::SeqCst) >= SLEEPS * SLEEP_MS / (1000 / crate::time::HZ);
    if !good {
        crate::test::line(format_args!(
            "time_without_bsp in_park={} best_us={} worst_us={} ticks={}",
            in_park, best, worst, PARK_TICKS.load(Ordering::SeqCst)
        ));
    }
    good
}

/// Kärnindex för per-CPU-tillstånd (DOS-012): den här kärnans index är
/// giltigt, sista platsen godtas och första utanför vägras (ingen modulo).
#[cfg(feature = "selftest")]
fn test_cpu_index() -> bool {
    use crate::sync::{MAX_CPUS, check_cpu_index};
    check_cpu_index(arch::cpu_index()).is_ok()
        && check_cpu_index(MAX_CPUS - 1) == Ok(MAX_CPUS - 1)
        && check_cpu_index(MAX_CPUS).is_err()
        && check_cpu_index(usize::MAX).is_err()
}

/// CPU-uppgifter (crate::cpu): varje kärna som är igång är registrerad med
/// sitt eget index och ett unikt hårdvaru-id, cachedomäner och NUMA är okända (`None`, inte
/// 0) och kapaciteten 1024. Threads of one core know each other, and no others do. En andra registrering och ett index utanför
/// tabellen vägras, och den befintliga posten är oförändrad.
#[cfg(feature = "selftest")]
fn test_cpu_info() -> bool {
    use crate::cpu::{self, CAPACITY_DEFAULT, CpuInfo, RegisterError};
    let mut ids = alloc::vec::Vec::new();
    for (i, _) in arch::smp::cpus() {
        let Some(c) = cpu::info(i) else { return false };
        let unknown = c.l2_domain.is_none()
            && c.llc_domain.is_none()
            && c.numa_node.is_none();
        for (j, _) in arch::smp::cpus() {
            let same = c.core_id.is_some() && cpu::info(j).is_some_and(|o| (o.package_id, o.core_id) == (c.package_id, c.core_id));
            if (arch::smp::siblings(i) >> j & 1 != 0) != (same && i != j) {
                return false;
            }
        }
        if c.cpu_id as usize != i || c.capacity != CAPACITY_DEFAULT || !unknown || ids.contains(&c.hw_id) {
            return false;
        }
        ids.push(c.hw_id);
    }
    let me = arch::cpu_index();
    let before = cpu::info(me);
    let mut other = CpuInfo::new(me as u32, u64::MAX);
    other.capacity = 1;
    #[cfg(target_arch = "x86_64")]
    if !control_register_pins_on_all_cpus() {
        return false;
    }
    !ids.is_empty()
        && cpu::register(other) == Err(RegisterError::AlreadyRegistered)
        && cpu::info(me) == before
        && cpu::register(CpuInfo::new(crate::sync::MAX_CPUS as u32, 0)) == Err(RegisterError::OutOfRange)
        && cpu::register(CpuInfo::new(u32::MAX, 0)) == Err(RegisterError::OutOfRange)
}

#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
fn control_register_pins_on_all_cpus() -> bool {
    use core::sync::atomic::{AtomicUsize, Ordering};
    static PASSED: AtomicUsize = AtomicUsize::new(0);

    PASSED.store(0, Ordering::Relaxed);
    let before = crate::sched::list().len();
    let mut started = true;
    for (cpu, _) in arch::smp::cpus() {
        started &= crate::sched::spawn_on(cpu, "cr-pins", move || {
            if arch::cpu_index() == cpu && arch::cpu::test_control_register_pins() {
                PASSED.fetch_add(1, Ordering::Release);
            }
        }).is_ok();
    }
    let settled = crate::sched::wait_threads(before, 3000);
    started && settled && PASSED.load(Ordering::Acquire) == arch::smp::online_count()
}

/// `map_phys` (DOS-017): fel returneras, befintliga mappningar kontrolleras
/// (cacheläge exakt, rättigheter, fysisk adress), och ett misslyckat anrop
/// lämnar inget halvfärdigt efter sig (felinjektion).
#[cfg(feature = "selftest")]
fn test_map_phys() -> bool {
    use crate::mm::{self, MapError, MapFlags, PAGE_SIZE, frame, hhdm_offset, map_phys};
    // Ett fysiskt område långt utanför RAM i QEMU (256 GiB), som bara mappas,
    // aldrig läses.
    let base: u64 = 256 << 30;
    let page = |i: u64| base + i * PAGE_SIZE;
    let mapped = |p: u64| arch::paging::mapping(p + hhdm_offset());
    if (0..8).any(|i| mapped(page(i)).is_some()) {
        return false;
    }
    let mut ok = true;
    // 1. Ny okachad mappning, och samma igen.
    ok &= map_phys(page(1), PAGE_SIZE, MapFlags::MMIO).is_ok();
    ok &= mapped(page(1)) == Some((page(1), MapFlags::MMIO));
    ok &= map_phys(page(1), 8, MapFlags::MMIO).ok() == Some(mm::phys_to_virt(page(1)));
    // 2. Samma sida som cachebar: vägras, och mappningen är oförändrad.
    ok &= matches!(map_phys(page(1), PAGE_SIZE, MapFlags::READ), Err(MapError::Conflict));
    // 3. Ett område där en sida är i konflikt: inget mappas (kontroll först).
    ok &= matches!(map_phys(page(0), 2 * PAGE_SIZE, MapFlags::READ), Err(MapError::Conflict));
    ok &= mapped(page(0)).is_none();
    // 4. Fel mitt i (felinjektion vid andra nya sidan): det här anropets sidor
    //    tas bort igen, den befintliga (sida 1) rörs inte.
    let r = mm::with_map_phys_failure(1, || map_phys(page(0), 3 * PAGE_SIZE, MapFlags::MMIO));
    ok &= matches!(r, Err(MapError::OutOfMemory));
    ok &= mapped(page(0)).is_none() && mapped(page(2)).is_none();
    ok &= mapped(page(1)) == Some((page(1), MapFlags::MMIO));
    let r = mm::with_map_phys_failure(2, || map_phys(page(4), 3 * PAGE_SIZE, MapFlags::MMIO));
    ok &= matches!(r, Err(MapError::OutOfMemory)) && (4..7).all(|i| mapped(page(i)).is_none());
    // 5. RAM (cachebart i HHDM): okachat vägras, läsning godtas.
    let Some(b) = frame::alloc() else { return false };
    ok &= matches!(map_phys(b.phys(), PAGE_SIZE, MapFlags::MMIO), Err(MapError::Conflict));
    ok &= map_phys(b.phys(), PAGE_SIZE, MapFlags::READ).is_ok();
    frame::free_block(b);
    // 6. Ogiltiga anrop.
    ok &= matches!(map_phys(page(0), 0, MapFlags::READ), Err(MapError::InvalidRange));
    ok &= matches!(map_phys(u64::MAX - 10, 100, MapFlags::READ), Err(MapError::InvalidRange));
    ok &= matches!(map_phys(1 << 52, PAGE_SIZE, MapFlags::READ), Err(MapError::InvalidRange));
    ok &= matches!(map_phys(page(0), PAGE_SIZE, MapFlags::RX), Err(MapError::InvalidFlags));
    ok &= matches!(map_phys(page(0), PAGE_SIZE, MapFlags { user: true, ..MapFlags::READ }), Err(MapError::InvalidFlags));
    // 7. The last page that a device can have: the direct map can begin anywhere in a top-level entry (DOS-371).
    let last = arch::paging::device_limit() - PAGE_SIZE;
    ok &= map_phys(last, PAGE_SIZE, MapFlags::MMIO).is_ok() && arch::paging::unmap(last + hhdm_offset()) == Some(last);
    // Städa: sida 1 är den enda som ska finnas kvar.
    ok &= arch::paging::unmap(page(1) + hhdm_offset()) == Some(page(1));
    ok && (0..8).all(|i| mapped(page(i)).is_none())
}

/// Adressrymder (0.4): kärnhalvan är fryst, användarhalvan har egna tabeller
/// som bara nås med lås, W^X och adressgränser gäller, `unmap` lämnar
/// tillbaka sidan, och när rymden släpps kommer varje sida och tabell tillbaka.
#[cfg(feature = "selftest")]
fn test_address_space() -> bool {
    use crate::mm::addrspace::{AddressSpace, USER_MIN};
    use crate::mm::{MapError, MapFlags, PAGE_SIZE, frame, slot_base};
    let mut ok = true;
    // Kärnhalvan: ingen ny PML4-post efter uppstarten.
    let unused_slot = slot_base(404);
    ok &= matches!(arch::paging::map(unused_slot, 0, PAGE_SIZE, MapFlags::READ), Err(MapError::KernelSlotMissing));
    // Kärnans `map`/`translate` rör aldrig användarhalvan.
    ok &= matches!(arch::paging::map(USER_MIN, 0, PAGE_SIZE, MapFlags::READ), Err(MapError::InvalidRange));
    let kept_before = kept_frames();
    let Ok(space) = AddressSpace::new() else { return false };
    let page = || frame::alloc();
    let base = 0x40_0000u64;
    let user_rw = MapFlags { user: true, ..MapFlags::RW };
    let user_rx = MapFlags { user: true, ..MapFlags::RX };
    // Tre giltiga mappningar.
    for (i, flags) in [(0u64, user_rw), (1, user_rx), (2, MapFlags::READ)] {
        let Some(p) = page() else { return false };
        ok &= space.map(base + i * PAGE_SIZE, p, flags).is_ok();
    }
    // Vägras, och sidan kommer tillbaka till anroparen.
    let refused = |virt: u64, flags: MapFlags, want: fn(&MapError) -> bool| match page() {
        Some(p) => match space.map(virt, p, flags) {
            Err((e, p)) => {
                frame::free_block(p);
                want(&e)
            }
            Ok(()) => false,
        },
        None => false,
    };
    ok &= refused(base + 3 * PAGE_SIZE, MapFlags { user: true, write: true, exec: true, ..MapFlags::READ }, |e| matches!(e, MapError::WriteAndExecute));
    ok &= refused(0, user_rw, |e| matches!(e, MapError::InvalidRange));
    ok &= refused(USER_MIN - PAGE_SIZE, user_rw, |e| matches!(e, MapError::InvalidRange));
    ok &= refused(arch::paging::USER_END, user_rw, |e| matches!(e, MapError::InvalidRange));
    ok &= refused(base + 1, user_rw, |e| matches!(e, MapError::InvalidRange));
    ok &= refused(base, user_rw, |e| matches!(e, MapError::AlreadyMapped));
    // Uppslag under lås, med användarbiten och rätt rättigheter.
    ok &= space.translate(base).is_some_and(|(_, f)| f.user && f.write && !f.exec);
    ok &= space.translate(base + PAGE_SIZE).is_some_and(|(_, f)| f.user && !f.write && f.exec);
    ok &= arch::paging::translate(base).is_none();
    ok &= space.pages() == 3;
    // `unmap`: borta, sidan tillbaka.
    let (_, free_mid) = frame::stats();
    ok &= space.unmap(base + 2 * PAGE_SIZE) && !space.unmap(base + 2 * PAGE_SIZE);
    let (_, free_after_unmap) = frame::stats();
    ok &= free_after_unmap == free_mid + 1 && space.translate(base + 2 * PAGE_SIZE).is_none();
    // Ingen kärna har den laddad, så den kan släppas: allt tillbaka.
    ok &= space.active_cpus() == 0;
    drop(space);
    ok && kept_frames() == kept_before
}

/// Adressrymder på flera kärnor: trådar i samma rymd på varje kärna laddar
/// rymdens rot, ser kärnhalvan, syns i `active` medan de kör, och när de
/// städats bort är rymden inaktiv överallt och allt minne tillbaka.
#[cfg(feature = "selftest")]
fn test_address_space_smp() -> bool {
    use crate::mm::addrspace::AddressSpace;
    use crate::mm::{MapFlags, frame};
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static GO: AtomicBool = AtomicBool::new(false);
    static SEEN: AtomicU64 = AtomicU64::new(0);
    static BAD: AtomicU64 = AtomicU64::new(0);
    static KERNEL_VALUE: AtomicU64 = AtomicU64::new(0x5EED);
    GO.store(false, Ordering::SeqCst);
    SEEN.store(0, Ordering::SeqCst);
    BAD.store(0, Ordering::SeqCst);
    let cpus = arch::smp::online_count();
    let threads = crate::sched::list().len();
    let kept_before = kept_frames();
    let Ok(space) = AddressSpace::new() else { return false };
    let Some(p) = frame::alloc() else { return false };
    if space.map(0x40_0000, p, MapFlags { user: true, ..MapFlags::RW }).is_err() {
        return false;
    }
    let root = space.root();
    let mut ok = true;
    for cpu in 0..cpus {
        ok &= crate::sched::spawn_in(space.clone(), Some(cpu), "as-test", move || {
            let me = arch::cpu_index();
            // Rymdens rot är laddad, och kärnhalvan (en static) syns.
            if arch::paging::active_root() != root || KERNEL_VALUE.load(Ordering::SeqCst) != 0x5EED {
                BAD.fetch_or(1 << me, Ordering::SeqCst);
            }
            SEEN.fetch_or(1 << me, Ordering::SeqCst);
            while !GO.load(Ordering::SeqCst) {
                crate::sched::sleep_ms(1);
            }
            if arch::paging::active_root() != root {
                BAD.fetch_or(1 << me, Ordering::SeqCst);
            }
        })
        .is_ok();
    }
    let all = (1u64 << cpus) - 1;
    let deadline = crate::time::ticks() + 3 * crate::time::HZ;
    while SEEN.load(Ordering::SeqCst) != all && crate::time::ticks() < deadline {
        crate::sched::sleep_ms(10);
    }
    ok &= SEEN.load(Ordering::SeqCst) == all;
    // Den här tråden är en kärntråd: kärnans rot, inte rymdens.
    ok &= arch::paging::active_root() == arch::paging::root_phys();
    GO.store(true, Ordering::SeqCst);
    ok &= crate::sched::wait_threads(threads, 3000);
    ok &= BAD.load(Ordering::SeqCst) == 0;
    // Trådarna är borta: ingen kärna har rymden kvar.
    ok &= space.active_cpus() == 0 && alloc::sync::Arc::strong_count(&space) == 1;
    drop(space);
    // Heapen (trådarnas closures, slab) och nya sidtabeller för stackplatser
    // kan ha växt under testet; de lämnar aldrig tillbaka sidor och räknas
    // för sig. Allt som rymden ägde ska vara tillbaka.
    ok && kept_frames() == kept_before
}

/// `map_new` (DOS-031), en tråd: ogiltiga intervall, kvoten, och att en
/// krock mitt i intervallet tar bort exakt de sidor anropet hann mappa och
/// lämnar den andras sida orörd.
#[cfg(feature = "selftest")]
fn test_map_new() -> bool {
    use crate::mm::addrspace::{AddressSpace, MapNewError, USER_MIN};
    use crate::mm::{MapError, MapFlags, PAGE_SIZE, frame};
    let user_rw = MapFlags { user: true, ..MapFlags::RW };
    let kept_before = kept_frames();
    let Ok(space) = AddressSpace::new() else { return false };
    let mut ok = true;
    let x = 0x40_0000u64;
    // Ogiltiga intervall: ingenting mappas, inga sidor tas.
    for (virt, pages) in [(x, 0), (x + 1, 1), (USER_MIN - PAGE_SIZE, 1), (arch::paging::USER_END - PAGE_SIZE, 2), (x, u64::MAX / 2), (u64::MAX & !(PAGE_SIZE - 1), 1)] {
        ok &= matches!(space.map_new(virt, pages, user_rw, 1 << 20), Err(MapNewError::BadRange));
    }
    ok &= space.pages() == 0;
    // Kvoten: exakt upp till gränsen går, en sida till vägras. The quota
    // counts page tables too (DOS-038): the root plus the three tables the
    // first page needs make 4 (5 with isolated page tables: two roots).
    let roots = arch::paging::root_pages();
    let lim = 6 + 3 + roots;
    ok &= matches!(space.map_new(x, 7, user_rw, lim), Err(MapNewError::Quota)) && space.table_pages() == roots;
    ok &= space.map_new(x, 4, user_rw, lim).is_ok() && space.table_pages() == roots + 3;
    ok &= matches!(space.map_new(x + 8 * PAGE_SIZE, 3, user_rw, lim), Err(MapNewError::Quota));
    ok &= space.translate(x + 8 * PAGE_SIZE).is_none() && space.pages() == 4;
    ok &= space.map_new(x + 8 * PAGE_SIZE, 2, user_rw, lim).is_ok() && space.pages() == 6;
    for i in [0, 1, 2, 3, 8, 9] {
        ok &= space.unmap(x + i * PAGE_SIZE);
    }
    // Krock på tredje sidan: de två första tas bort igen, den krockande
    // sidan (någon annans) ligger kvar med samma fysiska sida.
    let Some(p) = frame::alloc() else { return false };
    let theirs = p.phys();
    ok &= space.map(x + 2 * PAGE_SIZE, p, user_rw).is_ok();
    ok &= matches!(space.map_new(x, 4, user_rw, 1 << 20), Err(MapNewError::Map(MapError::AlreadyMapped)));
    ok &= space.translate(x).is_none() && space.translate(x + PAGE_SIZE).is_none() && space.translate(x + 3 * PAGE_SIZE).is_none();
    ok &= space.translate(x + 2 * PAGE_SIZE).is_some_and(|(phys, _)| phys == theirs);
    ok &= space.pages() == 1;
    // W^X vägras före allt annat.
    let wx = MapFlags { user: true, write: true, exec: true, ..MapFlags::READ };
    ok &= matches!(space.map_new(x + 16 * PAGE_SIZE, 1, wx, 1 << 20), Err(MapNewError::Map(MapError::WriteAndExecute)));
    ok &= space.pages() == 1 && space.translate(x + 16 * PAGE_SIZE).is_none();
    // Nya sidor är nollställda.
    ok &= space.map_new(x + 16 * PAGE_SIZE, 1, user_rw, 1 << 20).is_ok();
    let mut buf = [0xFFu8; 64];
    ok &= space.copy_from_user(x + 16 * PAGE_SIZE, &mut buf).is_ok() && buf.iter().all(|&b| b == 0);
    drop(space);
    ok && kept_frames() == kept_before
}

/// `mem_protect` in the page tables: the contents, the page and the quota stay
/// through every change, only pages from `map_new` change, all or nothing, and
/// a page without access is neither mapped over nor lost.
#[cfg(feature = "selftest")]
fn test_mem_protect() -> bool {
    use crate::arch::paging::Access::{self, None as NoAccess, Read, ReadExecute, ReadWrite};
    use crate::mm::addrspace::{AddressSpace, MapNewError};
    use crate::mm::{MapError, MapFlags, PAGE_SIZE, frame};
    let user_rw = MapFlags { user: true, ..MapFlags::RW };
    let kept_before = kept_frames();
    let Ok(space) = AddressSpace::new() else { return false };
    let x = 0x40_0000u64;
    const N: u64 = 130; // More than two shootdown batches.
    let mut ok = space.map_new(x, N, user_rw, 1 << 20).is_ok();
    ok &= (0..N).all(|i| space.copy_to_user(x + i * PAGE_SIZE, &(i + 1).to_le_bytes()).is_ok());
    let page = |i: u64| space.translate(x + i * PAGE_SIZE);
    let first = page(0).map(|(phys, _)| phys);
    let has = |i: u64, access: Access| match page(i) {
        None => access == NoAccess,
        Some((_, f)) => f.user && f.exec == (access == ReadExecute) && f.write == (access == ReadWrite) && access != NoAccess,
    };
    for access in [
        NoAccess, Read, NoAccess, ReadWrite, Read, Read, ReadWrite, NoAccess, NoAccess, ReadWrite,
        ReadExecute, ReadExecute, ReadWrite, ReadExecute, NoAccess, ReadExecute, Read, ReadExecute, ReadWrite,
    ] {
        // Other CPUs may do shootdowns of their own meanwhile, so at least.
        #[cfg(target_arch = "x86_64")]
        let shootdowns = arch::smp::shootdowns();
        ok &= space.protect(x, N, access).is_ok();
        #[cfg(target_arch = "x86_64")]
        {
            ok &= arch::smp::shootdowns() - shootdowns >= N.div_ceil(64);
        }
        ok &= (0..N).all(|i| has(i, access)) && space.pages() == N;
        let mut b = [0; 8];
        ok &= space.copy_from_user(x, &mut b).is_ok() == (access != NoAccess);
        ok &= access == NoAccess || (b == 1u64.to_le_bytes() && page(0).map(|(phys, _)| phys) == first);
        ok &= space.copy_to_user(x, &1u64.to_le_bytes()).is_ok() == (access == ReadWrite);
    }
    let mut b = [0; 8];
    ok &= (0..N).all(|i| space.copy_from_user(x + i * PAGE_SIZE, &mut b).is_ok() && b == (i + 1).to_le_bytes());

    // Pages that stay as they are: one from the loader, one that is locked,
    // and none at all. The pages before them do not change either.
    let Some(p) = frame::alloc() else { return false };
    ok &= space.map(x + N * PAGE_SIZE, p, user_rw).is_ok();
    ok &= space.make_read_only(x + 2 * PAGE_SIZE, 1);
    for (at, pages) in [(N - 1, 2), (N, 1), (1, 2), (2, 1), (N + 1, 1)] {
        for access in [NoAccess, Read, ReadWrite, ReadExecute] {
            ok &= space.protect(x + at * PAGE_SIZE, pages, access).is_err();
        }
    }
    ok &= has(1, ReadWrite) && has(2, Read) && has(N - 1, ReadWrite) && has(N, ReadWrite);

    // A page without access is taken, cannot be locked, and is given back by
    // `unmap_range` and with the space.
    ok &= space.protect(x + 4 * PAGE_SIZE, 4, NoAccess).is_ok() && space.protect(x + 8 * PAGE_SIZE, 4, Read).is_ok();
    ok &= matches!(space.map_new(x + 4 * PAGE_SIZE, 1, user_rw, 1 << 20), Err(MapNewError::Map(MapError::AlreadyMapped)));
    ok &= !space.make_read_only(x + 4 * PAGE_SIZE, 1);
    ok &= space.unmap_range(x + 5 * PAGE_SIZE, 5) == 5 && space.pages() == N + 1 - 5;
    ok &= space.map_new(x + 5 * PAGE_SIZE, 1, user_rw, 1 << 20).is_ok();
    ok &= space.copy_from_user(x + 5 * PAGE_SIZE, &mut b).is_ok() && b == [0; 8];
    drop(space);
    ok && kept_frames() == kept_before
}

/// `mem_unmap` of many pages (DOS-037): every page goes, the pages come
/// back, and it takes one TLB shootdown per batch of 64, not one per page.
#[cfg(feature = "selftest")]
fn test_unmap_batch() -> bool {
    use crate::mm::addrspace::AddressSpace;
    use crate::mm::{MapFlags, PAGE_SIZE};
    let kept_before = kept_frames();
    let Ok(space) = AddressSpace::new() else { return false };
    let x = 0x40_0000u64;
    const N: u64 = 300;
    let mut ok = space.map_new(x, N, MapFlags { user: true, ..MapFlags::RW }, 1 << 20).is_ok();
    // A hole in the middle: not counted, no error.
    ok &= space.unmap(x + 100 * PAGE_SIZE);
    let before = arch::smp::shootdowns();
    let removed = space.unmap_range(x, N);
    let rounds = arch::smp::shootdowns() - before;
    ok &= removed == N - 1 && space.pages() == 0 && (0..N).all(|i| space.translate(x + i * PAGE_SIZE).is_none());
    // 5 batches; a few more only if other cores free kernel stacks meanwhile
    // (per page it was 299).
    ok &= rounds <= N.div_ceil(64) + 5;
    if !ok {
        crate::test::line(format_args!("unmap_batch removed={} rounds={}", removed, rounds));
    }
    drop(space);
    ok && kept_frames() == kept_before
}

/// Page tables count against the quota (DOS-038): single pages 1 GiB
/// apart need two new tables each, so a sparse process cannot hold more
/// memory than its quota through tables.
#[cfg(feature = "selftest")]
fn test_table_quota() -> bool {
    use crate::mm::addrspace::{AddressSpace, MapNewError};
    use crate::mm::MapFlags;
    let kept_before = kept_frames();
    let Ok(space) = AddressSpace::new() else { return false };
    let fl = MapFlags { user: true, ..MapFlags::RW };
    // One more with isolated page tables: the program's own root.
    let limit = 19 + arch::paging::root_pages();
    let gib = 1u64 << 30;
    let mut mapped = 0;
    let mut quota = false;
    for i in 1..16u64 {
        match space.map_new(i * gib, 1, fl, limit) {
            Ok(()) => mapped += 1,
            Err(MapNewError::Quota) => {
                quota = true;
                break;
            }
            Err(_) => break,
        }
    }
    let total = space.pages() + space.table_pages();
    // Root(s) + PDPT + (PD + PT + page) per GiB: 2 + 3n <= 20 gives n = 6.
    let ok = quota && mapped == 6 && total == limit;
    if !ok {
        crate::test::line(format_args!("table_quota mapped={} pages={} tables={} quota={}", mapped, space.pages(), space.table_pages(), quota));
    }
    drop(space);
    ok && kept_frames() == kept_before
}

/// Until `done`. Gives up only when `progress` has stood still for `ms`: with more virtual cores than the host has, much
/// work takes long although nothing is wrong (DOS-312).
#[cfg(feature = "selftest")]
pub fn wait_while_moving(ms: u64, progress: impl Fn() -> u64, done: impl Fn() -> bool) -> bool {
    let mut seen = progress();
    let mut deadline = crate::sched::deadline_after_ms(ms);
    while !done() {
        let now = progress();
        if now != seen {
            seen = now;
            deadline = crate::sched::deadline_after_ms(ms);
        } else if crate::time::ticks() >= deadline {
            return false;
        }
        crate::sched::sleep_ms(1);
    }
    true
}

/// `map_new` på flera kärnor samtidigt (DOS-031):
/// 1. Kvoten: lika många anrop som kärnor (minst 4) mappar var sitt
///    intervall på en gång. Gränsen räcker till exakt tre, så exakt tre
///    lyckas, och rymden har exakt deras sidor.
/// 2. Samma intervall från alla: exakt en vinner och alla dess sidor finns.
/// 3. Återställningen: en tråd mappar om och om igen ett intervall vars sista
///    sida redan är mappad (så varje anrop misslyckas efter att ha mappat
///    resten), medan en annan tråd gör `unmap` och sedan `map` med en egen
///    sida på samma adress. Adressen ska alltid vara ledig efter `unmap`
///    (den första trådens sidor syns aldrig utanför dess lås), och den andra
///    trådens sida får aldrig försvinna eller bytas ut.
/// Med den gamla ordningen (kvot läst före mappningen, en sida i taget,
/// återställning med `unmap` efteråt) går både 1 och 3 sönder.
#[cfg(feature = "selftest")]
fn test_map_new_smp() -> bool {
    use crate::mm::addrspace::AddressSpace;
    use crate::mm::{MapFlags, PAGE_SIZE, frame};
    use alloc::sync::Arc;
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static GO: AtomicBool = AtomicBool::new(false);
    static READY: AtomicU64 = AtomicU64::new(0);
    static WON: AtomicU64 = AtomicU64::new(0);
    static DONE: AtomicBool = AtomicBool::new(false);
    static BAD: AtomicU64 = AtomicU64::new(0);
    static TRIED: AtomicU64 = AtomicU64::new(0);
    static STOP: AtomicBool = AtomicBool::new(false);
    const CHUNK: u64 = 16;
    const ROUNDS: u64 = 20;
    let user_rw = MapFlags { user: true, ..MapFlags::RW };
    let cpus = arch::smp::online_count();
    let workers = cpus.clamp(4, 16);
    let threads = crate::sched::list().len();
    let kept_before = kept_frames();
    let base = 0x40_0000u64;
    let mut ok = true;

    // Startar `workers` trådar som väntar på GO och sedan kör `f(i)`.
    let race = |space: &Arc<AddressSpace>, f: fn(&AddressSpace, u64) -> bool| -> bool {
        GO.store(false, Ordering::SeqCst);
        READY.store(0, Ordering::SeqCst);
        WON.store(0, Ordering::SeqCst);
        let mut ok = true;
        for i in 0..workers {
            let s = space.clone();
            ok &= crate::sched::spawn_on(i % cpus, "map-race", move || {
                READY.fetch_add(1, Ordering::SeqCst);
                while !GO.load(Ordering::SeqCst) {
                    core::hint::spin_loop();
                }
                if f(&s, i as u64) {
                    WON.fetch_add(1, Ordering::SeqCst);
                }
            })
            .is_ok();
        }
        let deadline = crate::time::ticks() + 3 * crate::time::HZ;
        while READY.load(Ordering::SeqCst) != workers as u64 && crate::time::ticks() < deadline {
            crate::sched::sleep_ms(1);
        }
        GO.store(true, Ordering::SeqCst);
        ok && crate::sched::wait_threads(threads, 5000)
    };

    for _ in 0..ROUNDS {
        // 1. Kvoten.
        let Ok(space) = AddressSpace::new() else { return false };
        ok &= race(&space, |s, i| {
            let fl = MapFlags { user: true, ..MapFlags::RW };
            // + 4: the root and the three tables all ranges share (one
            // 2 MiB region), counted by the quota (DOS-038).
            s.map_new(0x40_0000 + i * 2 * CHUNK * PAGE_SIZE, CHUNK, fl, 3 * CHUNK + CHUNK / 2 + 4).is_ok()
        });
        let mapped = (0..workers as u64 * 2 * CHUNK).filter(|&p| space.translate(base + p * PAGE_SIZE).is_some()).count() as u64;
        if WON.load(Ordering::SeqCst) != 3 || space.pages() != 3 * CHUNK || mapped != 3 * CHUNK {
            crate::test::line(format_args!("map_new_smp quota won={} pages={} mapped={}", WON.load(Ordering::SeqCst), space.pages(), mapped));
            ok = false;
        }
        drop(space);

        // 2. Samma intervall från alla.
        let Ok(space) = AddressSpace::new() else { return false };
        ok &= race(&space, |s, _| s.map_new(0x40_0000, CHUNK, MapFlags { user: true, ..MapFlags::RW }, 1 << 20).is_ok());
        let all = (0..CHUNK).all(|p| space.translate(base + p * PAGE_SIZE).is_some());
        if WON.load(Ordering::SeqCst) != 1 || !all || space.pages() != CHUNK {
            crate::test::line(format_args!("map_new_smp same_range won={} all={} pages={}", WON.load(Ordering::SeqCst), all, space.pages()));
            ok = false;
        }
        drop(space);
    }

    // 3. Återställningen mot en tråd som mappar på samma adress.
    DONE.store(false, Ordering::SeqCst);
    BAD.store(0, Ordering::SeqCst);
    TRIED.store(0, Ordering::SeqCst);
    STOP.store(false, Ordering::SeqCst);
    let Ok(space) = AddressSpace::new() else { return false };
    let Some(p) = frame::alloc() else { return false };
    ok &= space.map(base + 3 * PAGE_SIZE, p, user_rw).is_ok();
    let a = space.clone();
    ok &= crate::sched::spawn_on(0, "map-undo", move || {
        let fl = MapFlags { user: true, ..MapFlags::RW };
        for _ in 0..3000 {
            if STOP.load(Ordering::SeqCst) {
                break;
            }
            if a.map_new(0x40_0000, 4, fl, 1 << 20).is_ok() {
                BAD.fetch_or(1, Ordering::SeqCst);
            }
            TRIED.fetch_add(1, Ordering::SeqCst);
        }
        DONE.store(true, Ordering::SeqCst);
    })
    .is_ok();
    let b = space.clone();
    ok &= crate::sched::spawn_on(1 % cpus, "map-own", move || {
        let fl = MapFlags { user: true, ..MapFlags::RW };
        while !DONE.load(Ordering::SeqCst) {
            // Som `mem_unmap` på adressen: tar bort det som ligger där (vår
            // förra sida, eller med den gamla ordningen den andra trådens).
            b.unmap(0x40_0000);
            let Some(p) = frame::alloc() else { break };
            let mine = p.phys();
            match b.map(0x40_0000, p, fl) {
                Ok(()) => {
                    // Sidan är vår tills vi själva tar bort den.
                    for _ in 0..50 {
                        if !b.translate(0x40_0000).is_some_and(|(phys, _)| phys == mine) {
                            BAD.fetch_or(2, Ordering::SeqCst);
                        }
                    }
                }
                // Med `map_new` syns den andra trådens sidor aldrig utanför
                // dess lås, så adressen är alltid ledig här.
                Err((_, p)) => {
                    frame::free_block(p);
                    BAD.fetch_or(4, Ordering::SeqCst);
                }
            }
        }
        b.unmap(0x40_0000);
    })
    .is_ok();
    wait_while_moving(20_000, || TRIED.load(Ordering::SeqCst), || DONE.load(Ordering::SeqCst));
    // If it stands still: end both threads, so that the next test does not have them beside it.
    STOP.store(true, Ordering::SeqCst);
    ok &= crate::sched::wait_threads(threads, 5000);
    let tried = TRIED.load(Ordering::SeqCst);
    if BAD.load(Ordering::SeqCst) != 0 || tried != 3000 {
        crate::test::line(format_args!("map_new_smp rollback bad={:#x} tried={tried}", BAD.load(Ordering::SeqCst)));
        ok = false;
    }
    ok &= space.pages() == 1 && (0..3).all(|i| space.translate(base + i * PAGE_SIZE).is_none());
    ok &= Arc::strong_count(&space) == 1;
    drop(space);
    ok && kept_frames() == kept_before
}

/// Heapen kan växa igen efter ett tillfälligt fel mitt i en tillväxt
/// (DOS-032): sidorna som hann mappas tas bort och lämnas tillbaka, slutet
/// är oförändrat, och nästa försök lyckas.
#[cfg(feature = "selftest")]
fn test_heap_grow_fault() -> bool {
    use crate::mm::{PAGE_SIZE, heap};
    use core::alloc::Layout;
    // Större än heapen: måste växa, och tillväxten är fler än 2 sidor.
    let (size, _) = heap::stats();
    let Ok(layout) = Layout::from_size_align(size as usize, 8) else { return false };
    let end = heap::end();
    let kept = kept_frames();
    heap::fail_next_grow_after(2);
    // `black_box`: kompilatorn får annars ta bort en allokering som inte
    // används och anta att den lyckades.
    let p = core::hint::black_box(unsafe { alloc::alloc::alloc(layout) });
    if !p.is_null() {
        unsafe { alloc::alloc::dealloc(p, layout) };
        return false;
    }
    let mut ok = true;
    ok &= heap::end() == end && heap::stats().0 == size;
    ok &= (0..4).all(|i| arch::paging::translate(end + i * PAGE_SIZE).is_none());
    // Sidorna tillbaka (sidtabeller som skapades räknas i `kept_frames`).
    ok &= kept_frames() == kept;
    // Felet var tillfälligt: samma allokering lyckas nu.
    heap::fail_next_grow_after(u64::MAX);
    let p = core::hint::black_box(unsafe { alloc::alloc::alloc(layout) });
    if p.is_null() {
        return false;
    }
    ok &= heap::end() > end && arch::paging::translate(end).is_some();
    unsafe { alloc::alloc::dealloc(p, layout) };
    ok
}

/// Att skapa en tråd vid minnesbrist (DOS-033, vägen `thread_create`):
/// closuren och den inre `Box` allokeras fallibelt. Misslyckas någon av dem
/// blir det `SpawnError::NoMemory`, closuren släpps (exakt en gång), ingen
/// stack eller trådplats tas, och nästa försök lyckas. Körs i en tråd bunden
/// till en kärna, eftersom felet injiceras för en storlek (16 byte) som
/// annan kod också använder, men bara på den kärnan.
#[cfg(feature = "selftest")]
fn test_spawn_oom() -> bool {
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static DROPS: AtomicU64 = AtomicU64::new(0);
    static RAN: AtomicU64 = AtomicU64::new(0);
    static OK: AtomicBool = AtomicBool::new(false);
    // En closure med udda storlek, som räknar när den släpps.
    struct Payload([u8; 296]);
    impl Drop for Payload {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::SeqCst);
        }
    }
    DROPS.store(0, Ordering::SeqCst);
    RAN.store(0, Ordering::SeqCst);
    OK.store(false, Ordering::SeqCst);
    let threads = crate::sched::list().len();
    let kept = kept_frames();
    let cpu = arch::smp::online_count() - 1;
    let started = crate::sched::spawn_on(cpu, "spawn-oom", move || {
        use crate::mm::heap::fail_next_alloc;
        use crate::sched::SpawnError;
        let me = arch::cpu_index();
        let make = || {
            let p = Payload([7; 296]);
            move || {
                if p.0[295] == 7 {
                    RAN.fetch_add(1, Ordering::SeqCst);
                }
            }
        };
        let mut ok = me == cpu;
        let size = core::mem::size_of_val(&make());
        DROPS.store(0, Ordering::SeqCst);
        let stacks = crate::mm::stack::count();
        let n = crate::sched::list().len();
        // Closurens egen Box (296 byte).
        fail_next_alloc(size, Some(me));
        ok &= matches!(crate::sched::spawn("oom-a", make()), Err(SpawnError::NoMemory));
        ok &= DROPS.load(Ordering::SeqCst) == 1;
        // Den inre Box (fet pekare, 16 byte): closuren är redan i en Box.
        fail_next_alloc(16, Some(me));
        ok &= matches!(crate::sched::spawn("oom-b", make()), Err(SpawnError::NoMemory));
        ok &= DROPS.load(Ordering::SeqCst) == 2;
        ok &= crate::mm::stack::count() == stacks && crate::sched::list().len() == n;
        // Felet var tillfälligt.
        ok &= crate::sched::spawn("oom-c", make()).is_ok();
        OK.store(ok, Ordering::SeqCst);
    })
    .is_ok();
    let mut ok = started && crate::sched::wait_threads(threads, 3000);
    crate::mm::heap::fail_next_alloc(0, None);
    ok &= OK.load(Ordering::SeqCst) && RAN.load(Ordering::SeqCst) == 1 && DROPS.load(Ordering::SeqCst) == 3;
    ok && kept_frames() == kept
}

/// Lediga sidor plus sidor som heapen och sidtabellerna håller. Heapen och
/// kärnans tabeller lämnar aldrig tillbaka sidor, så de kan växa under ett
/// test utan att något läckt; summan ändras bara om sidor försvinner någon
/// annanstans (eller kommer tillbaka från en rymd).
#[cfg(feature = "selftest")]
pub(crate) fn kept_frames() -> u64 {
    let (_, free) = crate::mm::frame::stats();
    free + crate::mm::heap::stats().0 / crate::mm::PAGE_SIZE + arch::paging::stats().0
}

#[cfg(feature = "selftest")]
fn test_timer() -> bool {
    #[cfg(target_arch = "x86_64")]
    if !arch::test_cpuid_reference() || !arch::test_timer_consensus()
        || !crate::acpi::test_timer_descriptors()
    {
        return false;
    }
    let t0 = crate::time::ticks();
    crate::time::sleep_ms(50);
    crate::time::ticks() > t0
}

/// Kärntrådar: tre trådar som turas om (`yield_now`) och en som sover blir
/// klara, en tråd som snurrar utan att lämna CPU:n hindrar inte den här
/// tråden från att köra (tidsdelning), och alla trådar städas bort med sina
/// stackar efteråt.
/// En tråd bunden till en kärna får köra inom kort tid även när obundna
/// trådar snurrar på alla kärnor. Förut delade alla kärnor en markör för
/// round robin. När varje kärna har en egen snurrande tråd sätter de andra
/// kärnorna hela tiden markören till sina trådar, och en kärna vars
/// snurrande tråd ligger efter dem hittar alltid sin egen tråd igen innan
/// den bundna (som ligger tidigare i tabellen): den bundna tråden kunde
/// vänta hur länge som helst (sågs i 20 s med 16 kärnor).
///
/// Uppställning: först en bunden tråd per kärna som sover en stund (så den
/// hamnar tidigt i tabellen), sedan lika många obundna snurrande trådar som
/// kärnor. När de bundna vaknar ska alla ha kört inom 2 s.
/// A new thread runs at once on a core that rests, not at that core's next timer tick (DOS-319), whether it may run on any
/// core or on one only. This core has no time for it: it spins until the thread has run. The rounds start all over the 10 ms between
/// two ticks.
///
/// What counts is what the core was woken by, and not how long it took: on a busy computer QEMU's processors wait for their turn, and
/// most rounds can take longer than 2 ms (DOS-336). The thread itself looks: its core has had the interrupt that tells of it, and no
/// timer interrupt since before it was made. A third of the rounds must be so, for a tick can come just then: it is 20 or 21 of 21 in
/// QEMU, 16 on a computer with much else to do, and 0 without the interrupt.
#[cfg(feature = "selftest")]
fn test_spawn_ipi() -> bool {
    use crate::sched;
    use arch::smp::{IRQ_RESCHED, IRQ_TIMER};
    use core::sync::atomic::{AtomicU64, Ordering};
    const ROUNDS: usize = 21;
    static RAN_AT: AtomicU64 = AtomicU64::new(0);
    static CALLED: AtomicU64 = AtomicU64::new(0);
    let cpus = arch::smp::online_count();
    if cpus < 2 {
        return true;
    }
    // The timer interrupts and the calls that each core has had.
    let interrupts = || {
        let mut had = [(0, 0); crate::sync::MAX_CPUS];
        arch::smp::cpus().for_each(|(cpu, n)| had[cpu] = (n[IRQ_TIMER], n[IRQ_RESCHED]));
        had
    };
    let threads = sched::list().len();
    let mut ok = true;
    for pinned in [false, true] {
        let mut waits = [0; ROUNDS];
        CALLED.store(0, Ordering::SeqCst);
        for (round, wait) in waits.iter_mut().enumerate() {
            // The thread before this one is gone, and the other cores rest.
            let mut ran = sched::wait_threads(threads, 5000);
            RAN_AT.store(0, Ordering::SeqCst);
            let rested = arch::monotonic_ns() + round as u64 * 10_000_000 / ROUNDS as u64;
            while arch::monotonic_ns() < rested {
                core::hint::spin_loop();
            }
            let before = interrupts();
            let run = move || {
                let cpu = arch::cpu_index();
                let ((ticks, calls), (ticks_before, calls_before)) = (interrupts()[cpu], before[cpu]);
                if ticks == ticks_before && calls > calls_before {
                    CALLED.fetch_add(1, Ordering::SeqCst);
                }
                RAN_AT.store(arch::monotonic_ns(), Ordering::SeqCst);
            };
            let start = arch::monotonic_ns();
            let other = (arch::cpu_index() + 1) % cpus;
            ran &= if pinned { sched::spawn_on(other, "test-spawn", run) } else { sched::spawn("test-spawn", run) }.is_ok();
            if !ran || !spawned_ran(&RAN_AT, pinned.then_some(other)) {
                crate::test::line(format_args!("spawn_ipi pinned={pinned} round={round} did not run"));
                return false;
            }
            *wait = RAN_AT.load(Ordering::SeqCst) - start;
        }
        waits.sort_unstable();
        let called = CALLED.load(Ordering::SeqCst);
        if called < ROUNDS as u64 / 3 {
            let (median, longest) = (waits[ROUNDS / 2], waits[ROUNDS - 1]);
            crate::test::line(format_args!("spawn_ipi pinned={pinned} called={called} of {ROUNDS} median_ns={median} longest_ns={longest}"));
            ok = false;
        }
    }
    ok && sched::wait_threads(threads, 5000)
}

/// Spins until the new thread has stored when it ran. `false` if it has not after a second, and the idle thread of `core` (or, if the new
/// one may run on any, those of all other cores) then gets 100 more timer ticks: a core that stands still gets none, and one that works
/// takes the new thread at its first. After 30 s it is `false` in any case.
#[cfg(feature = "selftest")]
fn spawned_ran(ran_at: &core::sync::atomic::AtomicU64, core: Option<usize>) -> bool {
    use core::sync::atomic::Ordering;
    let ran_within = |ns: u64| {
        let start = arch::monotonic_ns();
        while ran_at.load(Ordering::SeqCst) == 0 && arch::monotonic_ns() - start < ns {
            core::hint::spin_loop();
        }
        ran_at.load(Ordering::SeqCst) != 0
    };
    if ran_within(1_000_000_000) {
        return true;
    }
    let me = arch::cpu_index();
    // How many idle threads there are, and their ticks.
    let idle = || {
        let threads = crate::sched::list();
        let idle = threads.iter().filter(|t| t.name.starts_with("idle/") && core.map_or(t.cpu != me, |core| t.cpu == core));
        idle.fold((0, 0), |(cores, ticks), t| (cores + 1, ticks + t.ticks))
    };
    let (cores, before) = idle();
    for _ in 0..300 {
        if ran_within(100_000_000) {
            return true;
        }
        if idle().1 >= before + 100 * cores {
            return false;
        }
    }
    false
}

/// A thread woken on an idle core runs at once, not at that core's next
/// timer tick (reschedule IPI). Rounds of: a thread pinned to core 1
/// blocks, one pinned to core 0 wakes it; the median wake-to-run time must
/// be under 2 ms (a tick is 10 ms: without the IPI the median is ~5 ms),
/// and the wakes must have gone through reschedule IPIs.
#[cfg(feature = "selftest")]
fn test_wake_ipi() -> bool {
    use crate::sched;
    use core::sync::atomic::{AtomicU64, Ordering};
    const ROUNDS: usize = 21;
    static TARGET: AtomicU64 = AtomicU64::new(0);
    static WOKEN_AT: AtomicU64 = AtomicU64::new(0);
    static ROUND: AtomicU64 = AtomicU64::new(0);
    static LATENCY: [AtomicU64; ROUNDS] = [const { AtomicU64::new(u64::MAX) }; ROUNDS];
    if arch::smp::online_count() < 2 {
        return true;
    }
    let threads = sched::list().len();
    TARGET.store(0, Ordering::SeqCst);
    WOKEN_AT.store(0, Ordering::SeqCst);
    ROUND.store(0, Ordering::SeqCst);
    for l in &LATENCY {
        l.store(u64::MAX, Ordering::SeqCst);
    }
    let ipis = || arch::smp::cpus().map(|(_, n)| n[arch::smp::IRQ_RESCHED]).sum::<u64>();
    let ipis_before = ipis();
    let deadline = sched::deadline_after_ms(5000);
    let mut ok = sched::spawn_on(1, "test-wake-target", move || {
        TARGET.store(sched::current_id(), Ordering::SeqCst);
        while (ROUND.load(Ordering::SeqCst) as usize) < ROUNDS && crate::time::ticks() < deadline {
            sched::block(crate::time::start_of_tick(deadline));
            let t0 = WOKEN_AT.swap(0, Ordering::SeqCst);
            if t0 != 0 {
                let r = ROUND.load(Ordering::SeqCst) as usize;
                LATENCY[r].store(arch::monotonic_ns().saturating_sub(t0), Ordering::SeqCst);
                ROUND.store(r as u64 + 1, Ordering::SeqCst);
            }
        }
    })
    .is_ok();
    ok &= sched::spawn_on(0, "test-wake-waker", move || {
        while TARGET.load(Ordering::SeqCst) == 0 && crate::time::ticks() < deadline {
            crate::time::sleep_ms(1);
        }
        for r in 0..ROUNDS as u64 {
            // Give the target time to block again (its core is then idle).
            crate::time::sleep_ms(2);
            WOKEN_AT.store(arch::monotonic_ns(), Ordering::SeqCst);
            sched::wake(TARGET.load(Ordering::SeqCst));
            while ROUND.load(Ordering::SeqCst) == r && crate::time::ticks() < deadline {
                crate::time::sleep_ms(1);
            }
        }
    })
    .is_ok();
    ok &= sched::wait_threads(threads, 8000);
    let mut lat: [u64; ROUNDS] = core::array::from_fn(|i| LATENCY[i].load(Ordering::SeqCst));
    lat.sort_unstable();
    let (median, max) = (lat[ROUNDS / 2], lat[ROUNDS - 1]);
    let sent = ipis() - ipis_before;
    let good = ok && max != u64::MAX && median < 2_000_000 && sent >= ROUNDS as u64 / 2;
    if !good {
        crate::test::line(format_args!("wake_ipi median_us={} max_us={} resched_ipis={}", median / 1000, max / 1000, sent));
    }
    good
}

/// With two threads that never rest on every core, an urgent thread runs at once when it is woken, and an ordinary one too. An urgent
/// thread that never rests leaves at least a quarter of its core to the ordinary one beside it, and many that wake all the time leave time to
/// each that computes.
#[cfg(feature = "selftest")]
fn test_urgent_threads() -> bool {
    use crate::sched;
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    const ROUNDS: usize = 15;
    static STOP: AtomicBool = AtomicBool::new(false);
    static WOKEN_AT: AtomicU64 = AtomicU64::new(0);
    static TARGET: AtomicU64 = AtomicU64::new(0);
    static LATE: [AtomicU64; ROUNDS] = [const { AtomicU64::new(u64::MAX) }; ROUNDS];
    static RAN: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let threads = sched::list().len();
    let cores = arch::smp::online_count();
    let mut ok = true;
    // How long after each wake the thread ran, in the middle.
    let mut median = |urgent: bool| {
        STOP.store(false, Ordering::SeqCst);
        TARGET.store(0, Ordering::SeqCst);
        LATE.iter().for_each(|late| late.store(u64::MAX, Ordering::SeqCst));
        for _ in 0..2 * cores {
            ok &= sched::spawn("test-spin", || while !STOP.load(Ordering::Relaxed) { core::hint::spin_loop() }).is_ok();
        }
        ok &= sched::spawn("test-woken", move || {
            if urgent {
                sched::make_current_urgent();
            }
            TARGET.store(sched::current_id(), Ordering::SeqCst);
            for late in &LATE {
                let woken = loop {
                    sched::block(crate::time::start_of_tick(sched::deadline_after_ms(1000)));
                    let at = WOKEN_AT.swap(0, Ordering::SeqCst);
                    if at != 0 || STOP.load(Ordering::SeqCst) { break at }
                };
                late.store(arch::monotonic_ns().saturating_sub(woken), Ordering::SeqCst);
            }
        }).is_ok();
        let deadline = sched::deadline_after_ms(8000);
        for late in &LATE {
            crate::time::sleep_ms(30);
            while TARGET.load(Ordering::SeqCst) == 0 && crate::time::ticks() < deadline {
                crate::time::sleep_ms(10);
            }
            WOKEN_AT.store(arch::monotonic_ns(), Ordering::SeqCst);
            sched::wake(TARGET.load(Ordering::SeqCst));
            while late.load(Ordering::SeqCst) == u64::MAX && crate::time::ticks() < deadline {
                crate::time::sleep_ms(10);
            }
        }
        STOP.store(true, Ordering::SeqCst);
        ok &= sched::wait_threads(threads, 8000);
        let mut late: [u64; ROUNDS] = core::array::from_fn(|i| LATE[i].load(Ordering::SeqCst));
        late.sort_unstable();
        late[ROUNDS / 2] / 1000
    };
    let (light, urgent) = (median(false), median(true));
    // Two on one core. Each counts the time in which it was not interrupted.
    STOP.store(false, Ordering::SeqCst);
    RAN.iter().for_each(|ran| ran.store(0, Ordering::SeqCst));
    for (which, ran) in RAN.iter().enumerate() {
        ok &= sched::spawn_on(0, "test-share", move || {
            if which == 1 {
                sched::make_current_urgent();
            }
            let mut last = arch::monotonic_ns();
            while !STOP.load(Ordering::Relaxed) {
                let now = arch::monotonic_ns();
                if now - last < 1_000_000 {
                    ran.fetch_add(now - last, Ordering::Relaxed);
                }
                last = now;
            }
        }).is_ok();
    }
    crate::time::sleep_ms(1500);
    STOP.store(true, Ordering::SeqCst);
    ok &= sched::wait_threads(threads, 8000);
    let [beside, first] = [0, 1].map(|i| RAN[i].load(Ordering::SeqCst) / 1000);
    // Two that compute, on one core with more threads that wake all the time than it has time for.
    STOP.store(false, Ordering::SeqCst);
    RAN.iter().for_each(|ran| ran.store(0, Ordering::SeqCst));
    for ran in &RAN {
        ok &= sched::spawn_on(0, "test-share", move || {
            let mut last = arch::monotonic_ns();
            while !STOP.load(Ordering::Relaxed) {
                let now = arch::monotonic_ns();
                if now - last < 1_000_000 {
                    ran.fetch_add(now - last, Ordering::Relaxed);
                }
                last = now;
            }
        }).is_ok();
    }
    for _ in 0..6 {
        ok &= sched::spawn_on(0, "test-light", || while !STOP.load(Ordering::Relaxed) {
            let start = arch::monotonic_ns();
            while arch::monotonic_ns() - start < 3_000_000 {
                core::hint::spin_loop();
            }
            sched::sleep_ms(10);
        }).is_ok();
    }
    crate::time::sleep_ms(1500);
    STOP.store(true, Ordering::SeqCst);
    ok &= sched::wait_threads(threads, 8000);
    let computed = [0, 1].map(|i| RAN[i].load(Ordering::SeqCst) / 1000);
    // Both are light and urgent threads that wake: neither waits for a tick. And each that computes has a twentieth of the core at least.
    let good = ok && urgent < 2000 && light < 2000 && beside * 4 >= beside + first && computed.iter().all(|&ran| ran >= 75_000);
    // Only then: `selftest --json` has the console for itself.
    if !good {
        crate::println!("TEST: urgent_threads light_us={light} urgent_us={urgent} beside_us={beside} first_us={first} computed_us={computed:?}");
    }
    good
}

#[cfg(feature = "selftest")]
fn test_pinned_fairness() -> bool {
    use crate::sched;
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static STOP: AtomicBool = AtomicBool::new(false);
    static RAN: AtomicU64 = AtomicU64::new(0);
    STOP.store(false, Ordering::SeqCst);
    RAN.store(0, Ordering::SeqCst);
    let threads = sched::list().len();
    let cpus: alloc::vec::Vec<usize> = arch::smp::cpus().map(|(i, _)| i).collect();
    let want = cpus.iter().fold(0u64, |m, &c| m | 1 << c);
    let mut ok = true;
    for &cpu in &cpus {
        ok &= sched::spawn_on(cpu, "test-fair-pinned", move || {
            crate::time::sleep_ms(100);
            RAN.fetch_or(1 << cpu, Ordering::SeqCst);
        })
        .is_ok();
    }
    for _ in 0..cpus.len() {
        ok &= sched::spawn("test-fair-spin", || {
            while !STOP.load(Ordering::Relaxed) {
                core::hint::spin_loop();
            }
        })
        .is_ok();
    }
    let deadline = sched::deadline_after_ms(2100);
    while RAN.load(Ordering::SeqCst) != want && crate::time::ticks() < deadline {
        crate::time::sleep_ms(5);
    }
    let ran = RAN.load(Ordering::SeqCst);
    STOP.store(true, Ordering::SeqCst);
    if ran != want {
        crate::test::line(format_args!("pinned_fairness want={:#x} ran={:#x}", want, ran));
        ok = false;
    }
    ok & sched::wait_threads(threads, 5000)
}

/// The threads of a core do what is chosen (DOS-267), and the choice can be changed while everything runs: three groups that compute, one of them
/// with as many threads as there are CPUs and one with a single thread, and kernel threads beside them. The scheduler counts what comes
/// together, in this test and in all others. Each group gets its share, though the large one alone could keep every core.
/// Last comes a virtual machine's thread, which `Guard` keeps apart also where web pages are not.
/// Without cores that have two threads there is nothing to share, and only the shares are looked at.
#[cfg(feature = "selftest")]
fn test_core_groups() -> bool {
    use crate::cpu::Threads;
    use crate::sched;
    use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
    static STOP: AtomicBool = AtomicBool::new(false);
    static RAN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    static WHERE: AtomicU16 = AtomicU16::new(0);
    STOP.store(false, Ordering::SeqCst);
    let threads = sched::list().len();
    let cpus = arch::smp::online_count();
    let seconds: u16 = arch::smp::cpus().map(|(cpu, _)| cpu).filter(|&cpu| arch::smp::siblings(cpu) & ((1 << cpu) - 1) != 0).map(|cpu| 1 << cpu).sum();
    let chosen = sched::sharing();
    // As on a computer with more cores, and then as on this one.
    let had = sched::give_pages_cores(true);
    const GUEST: usize = 3;
    fn compute(group: usize) {
        match group {
            GUEST => sched::join_as_guest(),
            // Only the first group is one that `Guard` has to keep apart.
            _ => sched::join_test_group(group as u32 + 1, group == 0),
        }
        let mut last = 0;
        while !STOP.load(Ordering::Relaxed) {
            // Counts ticks in which it ran, not rounds: QEMU's CPUs differ in speed.
            let now = crate::time::ticks();
            if now != last {
                RAN[group].fetch_add(1, Ordering::Relaxed);
                WHERE.fetch_or(1 << arch::cpu_index(), Ordering::Relaxed);
                last = now;
            }
            core::hint::spin_loop();
        }
    }
    let mut ok = true;
    for (group, count) in [(0, cpus), (1, 2), (2, 1)] {
        for _ in 0..count {
            ok &= sched::spawn("test-core-group", move || compute(group)).is_ok();
        }
    }
    for (how, cores, guest) in [
        (Threads::Apart, true, false),
        (Threads::One, true, false),
        (Threads::Guard, true, false),
        (Threads::Guard, false, false),
        (Threads::Shared, true, false),
        (Threads::Apart, false, false),
        (Threads::Guard, false, true),
    ] {
        if guest {
            ok &= sched::spawn("test-core-guest", || compute(GUEST)).is_ok();
        }
        sched::give_pages_cores(cores);
        let changed = sched::set_sharing(how);
        // One that is about to leave its CPU could still count a tick there.
        crate::time::sleep_ms(30);
        RAN.iter().for_each(|n| n.store(0, Ordering::SeqCst));
        WHERE.store(0, Ordering::SeqCst);
        let before = sched::core_counts();
        crate::time::sleep_ms(500);
        let after = sched::core_counts();
        let ran = RAN.each_ref().map(|n| n.load(Ordering::SeqCst));
        let ran_on = WHERE.load(Ordering::SeqCst);
        let [together, wrong, changes] = [0, 1, 2].map(|i| after[i] - before[i]);
        let apart = how == Threads::Apart || how == Threads::Guard && (cores || guest);
        let good = changed && wrong == 0 && (apart || changes <= 1) && ran[..if guest { GUEST + 1 } else { GUEST }].iter().all(|&n| n >= 3)
            && (!apart || seconds == 0 || together > 0 && changes > 0)
            && (seconds == 0 || (how == Threads::One) == (ran_on & seconds == 0));
        // Only then: `selftest --json` has the console for itself.
        if !good || crate::test::takes_lines() {
            crate::test::line(format_args!(
                "core_groups how={how:?} cores={cores} guest={guest} ticks={ran:?} cpus={ran_on:#x} together={together} changes={changes} wrong={wrong} {}",
                if good { "ok" } else { "bad" }
            ));
        }
        ok &= good;
    }
    STOP.store(true, Ordering::SeqCst);
    ok &= sched::wait_threads(threads, 5000);
    sched::give_pages_cores(had);
    ok & sched::set_sharing(chosen) & (sched::core_counts()[1] == 0)
}

#[cfg(feature = "selftest")]
fn test_threads() -> bool {
    use crate::sched;
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    static SLEPT: AtomicBool = AtomicBool::new(false);
    static RELEASE: AtomicBool = AtomicBool::new(false);
    static SPINNING: AtomicBool = AtomicBool::new(false);
    COUNT.store(0, Ordering::SeqCst);
    SLEPT.store(false, Ordering::SeqCst);
    RELEASE.store(false, Ordering::SeqCst);
    SPINNING.store(false, Ordering::SeqCst);
    let threads_before = sched::list().len();
    let stacks_before = crate::mm::stack::count();

    for _ in 0..3 {
        let ok = sched::spawn("test-yield", || {
            for _ in 0..100 {
                COUNT.fetch_add(1, Ordering::SeqCst);
                sched::yield_now();
            }
        });
        if ok.is_err() {
            return false;
        }
    }
    if sched::spawn("test-sleep", || {
        crate::time::sleep_ms(30);
        SLEPT.store(true, Ordering::SeqCst);
    })
    .is_err()
    {
        return false;
    }
    // Snurrar utan att lämna CPU:n. Bara tidsdelningen låter oss köra vidare.
    if sched::spawn("test-spin", || {
        SPINNING.store(true, Ordering::SeqCst);
        while !RELEASE.load(Ordering::SeqCst) {
            core::hint::spin_loop();
        }
    })
    .is_err()
    {
        RELEASE.store(true, Ordering::SeqCst);
        return false;
    }

    let deadline = crate::time::ticks() + 3 * crate::time::HZ;
    let wait_for = |cond: &dyn Fn() -> bool| {
        while !cond() && crate::time::ticks() < deadline {
            sched::yield_now();
        }
        cond()
    };
    let worked = wait_for(&|| COUNT.load(Ordering::SeqCst) == 300 && SLEPT.load(Ordering::SeqCst));
    // Vi är här medan spin-tråden snurrar: den avbröts av timern.
    let preempted = wait_for(&|| SPINNING.load(Ordering::SeqCst));
    RELEASE.store(true, Ordering::SeqCst);
    let exited = sched::wait_threads(threads_before, 3000);
    worked && preempted && exited && crate::mm::stack::count() == stacks_before
}

/// A program that computes the time from the TSC gets the kernel's, on every core: never a time that was over before it
/// read the counter, nor one that has not been yet.
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
fn test_user_counter() -> bool {
    use core::sync::atomic::{AtomicU64, Ordering};
    static DONE: AtomicU64 = AtomicU64::new(0);
    static WRONG: AtomicU64 = AtomicU64::new(0);
    DONE.store(0, Ordering::SeqCst);
    WRONG.store(0, Ordering::SeqCst);
    let Some([zero, rate]) = arch::user_counter() else {
        let behind = arch::cores_behind();
        crate::test::line(format_args!("user_counter not offered behind={behind}"));
        return false;
    };
    let threads = crate::sched::list().len();
    let cores = arch::smp::online_count();
    for core in 0..cores {
        let check = move || {
            for _ in 0..2000 {
                let before = arch::monotonic_ns();
                let counted = arch::cpu::rdtsc_after_loads().saturating_sub(zero);
                let ours = (u128::from(counted) * 1_000_000_000 / u128::from(rate)) as u64;
                let after = arch::monotonic_ns();
                WRONG.fetch_add(u64::from(ours < before || ours > after), Ordering::SeqCst);
            }
            DONE.fetch_add(1, Ordering::SeqCst);
        };
        if crate::sched::spawn_on(core, "test-counter", check).is_err() {
            return false;
        }
    }
    let ended = crate::sched::wait_threads(threads, 20_000);
    let wrong = WRONG.load(Ordering::SeqCst);
    if wrong != 0 {
        crate::test::line(format_args!("user_counter wrong={wrong}"));
    }
    ended && wrong == 0 && DONE.load(Ordering::SeqCst) == cores as u64
}

/// What `test_many_threads` measured: a switch with few and with many threads, and a wake with few and with many.
#[cfg(feature = "selftest")]
pub static MANY_THREADS_NS: [core::sync::atomic::AtomicU64; 4] = [const { core::sync::atomic::AtomicU64::new(0) }; 4];

/// As many threads as programs can have, all waiting for the same thing: some give up by themselves, from the
/// middle of the list, and the others are woken together. Programs then get no more threads, while the kernel
/// and Toren's services do.
#[cfg(feature = "selftest")]
fn test_many_threads() -> bool {
    use crate::sched::{self, RESERVED, Waiters};
    use crate::sync::Mutex;
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static WAITERS: Mutex<Waiters> = Mutex::new(Waiters::new());
    static OPEN: AtomicBool = AtomicBool::new(false);
    static WAITING: AtomicU64 = AtomicU64::new(0);
    static GAVE_UP: AtomicU64 = AtomicU64::new(0);
    static WOKEN: AtomicU64 = AtomicU64::new(0);
    static GIVE_UP: AtomicU64 = AtomicU64::new(0);
    GIVE_UP.store(u64::MAX, Ordering::SeqCst);
    OPEN.store(false, Ordering::SeqCst);
    for count in [&WAITING, &GAVE_UP, &WOKEN] {
        count.store(0, Ordering::SeqCst);
    }

    // With `short`, a thread gives up at `GIVE_UP`, which is set when all of them wait.
    fn wait(short: bool) {
        WAITING.fetch_add(1, Ordering::SeqCst);
        loop {
            {
                let mut waiters = WAITERS.lock();
                let until = if short { GIVE_UP.load(Ordering::SeqCst) } else { u64::MAX };
                let done = if OPEN.load(Ordering::SeqCst) {
                    &WOKEN
                } else if crate::time::ticks() >= until {
                    &GAVE_UP
                } else {
                    waiters.add_current();
                    drop(waiters);
                    sched::block(crate::time::start_of_tick(until));
                    continue;
                };
                waiters.remove_current();
                done.fetch_add(1, Ordering::SeqCst);
            }
            return;
        }
    }

    // What a switch and a wake cost, with the threads that are there: the best of ten, in nanoseconds.
    let cost = |id: u64| {
        let best = |f: &dyn Fn()| {
            let once = || {
                let start = arch::monotonic_ns();
                (0..200).for_each(|_| f());
                (arch::monotonic_ns() - start) / 200
            };
            (0..10).map(|_| once()).min().unwrap_or(0)
        };
        (best(&sched::yield_now), best(&|| sched::wake(id)))
    };

    let before = sched::list().len();
    let stacks = crate::mm::stack::count();
    let few = cost(sched::current_id());
    let mut threads = 0;
    let mut last = 0;
    while sched::list().len() < sched::limit() - RESERVED {
        let short = threads % 3 == 1;
        match sched::spawn("test-many", move || wait(short)) {
            Ok(id) => last = id,
            Err(_) => break,
        }
        threads += 1;
    }
    let short = (threads + 1) / 3;
    let deadline = crate::time::ticks() + 20 * crate::time::HZ;
    let wait_for = |count: &AtomicU64, n: u64| {
        while count.load(Ordering::SeqCst) != n && crate::time::ticks() < deadline {
            crate::time::sleep_ms(10);
        }
        count.load(Ordering::SeqCst) == n
    };
    let filled = sched::list().len() == sched::limit() - RESERVED && wait_for(&WAITING, threads);
    let refused = !crate::usertest::can_start_program();
    let for_toren = sched::spawn("test-one-more", || {}).is_ok();
    GIVE_UP.store(crate::time::ticks() + crate::time::HZ / 10, Ordering::SeqCst);
    WAITERS.lock().wake_all();
    let gave_up = wait_for(&GAVE_UP, short);
    let many = cost(last);
    OPEN.store(true, Ordering::SeqCst);
    WAITERS.lock().wake_all();
    let woken = wait_for(&WOKEN, threads - short);
    let gone = sched::wait_threads(before, 5000) && crate::mm::stack::count() == stacks;
    let again = crate::usertest::can_start_program() && sched::wait_threads(before, 5000);
    for (to, ns) in MANY_THREADS_NS.iter().zip([few.0, many.0, few.1, many.1]) {
        to.store(ns, Ordering::Relaxed);
    }
    let ok = filled && refused && for_toren && gave_up && woken && gone && again && WAITERS.lock().is_empty();
    if !ok {
        crate::test::line(format_args!(
            "many_threads threads={threads} filled={filled} refused={refused} for_toren={for_toren} gave_up={gave_up} \
             woken={woken} gone={gone} again={again}"
        ));
    }
    ok
}

#[cfg(feature = "selftest")]
pub struct StressResult {
    pub ok: bool,
    pub threads: usize,
    pub cpus_used: usize,
    pub ops: u64,
}

/// Stresstest: fler trådar än kärnor som under `ms` millisekunder räknar upp
/// en räknare bakom ett delat lås, allokerar och frigör små objekt och
/// lämnar CPU:n ibland. Godkänt om räknaren stämmer exakt med antalet
/// operationer (låset håller), alla trådar blir klara, och fler än en kärna
/// användes när fler än en finns.
#[cfg(feature = "selftest")]
pub fn stress(ms: u64) -> StressResult {
    use crate::sched;
    use crate::sync::Mutex;
    use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    static COUNTER: Mutex<u64> = Mutex::new(0);
    static OPS: AtomicU64 = AtomicU64::new(0);
    static SEEN: AtomicU64 = AtomicU64::new(0);
    static DONE: AtomicUsize = AtomicUsize::new(0);
    static END: AtomicU64 = AtomicU64::new(0);
    *COUNTER.lock() = 0;
    OPS.store(0, Ordering::SeqCst);
    SEEN.store(0, Ordering::SeqCst);
    DONE.store(0, Ordering::SeqCst);
    END.store(crate::time::ticks() + ms.div_ceil(1000 / crate::time::HZ), Ordering::SeqCst);

    let threads_before = sched::list().len();
    let cpus = arch::smp::online_count();
    let wanted = cpus * 2 + 1;
    let mut threads = 0;
    for _ in 0..wanted {
        let spawned = sched::spawn("stress", || {
            let mut n = 0u64;
            while crate::time::ticks() < END.load(Ordering::SeqCst) {
                *COUNTER.lock() += 1;
                let b = core::hint::black_box(alloc::boxed::Box::new([n; 4]));
                drop(b);
                SEEN.fetch_or(1 << arch::smp::cpu_index(), Ordering::SeqCst);
                n += 1;
                if n.is_multiple_of(64) {
                    sched::yield_now();
                }
            }
            OPS.fetch_add(n, Ordering::SeqCst);
            DONE.fetch_add(1, Ordering::SeqCst);
        });
        // Finns inte plats för fler stackar körs testet med färre trådar.
        threads += spawned.is_ok() as usize;
    }
    let deadline = END.load(Ordering::SeqCst) + 3 * crate::time::HZ;
    while DONE.load(Ordering::SeqCst) < threads && crate::time::ticks() < deadline {
        sched::sleep_ms(10);
    }
    let settled = sched::wait_threads(threads_before, 3000);
    let ops = OPS.load(Ordering::SeqCst);
    let cpus_used = SEEN.load(Ordering::SeqCst).count_ones() as usize;
    let ok = DONE.load(Ordering::SeqCst) == threads && *COUNTER.lock() == ops && ops > 0 && settled && (cpus == 1 || cpus_used > 1);
    StressResult { ok, threads, cpus_used, ops }
}

#[cfg(feature = "selftest")]
fn test_smp() -> bool {
    stress(300).ok
}

/// Trådar skapas och avslutas samtidigt från alla kärnor (DOS-003): en
/// trådskapare per kärna, låst till den, skapar 25 korta trådar var. Alla
/// barn ska ha kört, allt ska vara bortstädat efteråt, varje skapare ska ha
/// sett sitt eget kärnindex (unikt per kärna, DOS-012), och ingen stack får
/// ha frigjorts medan en kärna stod på den. Kontrollen för det sista
/// (`sched::reap`) måste också svara ja för en tråd som kör.
#[cfg(feature = "selftest")]
fn test_spawn_smp() -> bool {
    use crate::sched;
    use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    const PER_CPU: usize = 25;
    static CHILDREN_RAN: AtomicUsize = AtomicUsize::new(0);
    static SPAWNED: AtomicUsize = AtomicUsize::new(0);
    static SPAWNERS_DONE: AtomicUsize = AtomicUsize::new(0);
    static WRONG_CPU: AtomicUsize = AtomicUsize::new(0);
    static CPUS_SEEN: AtomicU64 = AtomicU64::new(0);
    CHILDREN_RAN.store(0, Ordering::SeqCst);
    SPAWNED.store(0, Ordering::SeqCst);
    SPAWNERS_DONE.store(0, Ordering::SeqCst);
    WRONG_CPU.store(0, Ordering::SeqCst);
    CPUS_SEEN.store(0, Ordering::SeqCst);
    let threads_before = sched::list().len();
    let stacks_before = crate::mm::stack::count();
    let violations_before = sched::stack_violations();
    let detector_works = sched::current_is_in_use();

    let cpus = arch::smp::online_count();
    let mut spawners = 0;
    for cpu in 0..cpus {
        let r = sched::spawn_on(cpu, "spawner", move || {
            if arch::cpu_index() != cpu {
                WRONG_CPU.fetch_add(1, Ordering::SeqCst);
            }
            let mut made = 0;
            let mut tries = 0;
            while made < PER_CPU && tries < 1000 {
                tries += 1;
                let child = sched::spawn("child", || {
                    CPUS_SEEN.fetch_or(1 << arch::cpu_index(), Ordering::SeqCst);
                    CHILDREN_RAN.fetch_add(1, Ordering::SeqCst);
                });
                match child {
                    Ok(_) => made += 1,
                    // Fullt just nu: vänta tills andra städats bort.
                    Err(_) => sched::sleep_ms(1),
                }
                if made % 4 == 0 {
                    sched::yield_now();
                }
            }
            SPAWNED.fetch_add(made, Ordering::SeqCst);
            SPAWNERS_DONE.fetch_add(1, Ordering::SeqCst);
        });
        spawners += r.is_ok() as usize;
    }
    let deadline = crate::time::ticks() + 5 * crate::time::HZ;
    while SPAWNERS_DONE.load(Ordering::SeqCst) < spawners && crate::time::ticks() < deadline {
        sched::sleep_ms(10);
    }
    let settled = sched::wait_threads(threads_before, 3000);
    let spawned = SPAWNED.load(Ordering::SeqCst);
    let ran = CHILDREN_RAN.load(Ordering::SeqCst);
    detector_works
        && spawners == cpus
        && spawned == cpus * PER_CPU
        && ran == spawned
        && settled
        && WRONG_CPU.load(Ordering::SeqCst) == 0
        && crate::mm::stack::count() == stacks_before
        && sched::stack_violations() == violations_before
        && (cpus == 1 || CPUS_SEEN.load(Ordering::SeqCst).count_ones() > 1)
}


/// TLB-shootdown: en tråd på kärna 1 läser en sida (som då hamnar i kärnans
/// TLB). Sidan mappas om till en annan fysisk sida på den här kärnan. Läser
/// tråden sedan det nya innehållet har kärna 1 glömt den gamla mappningen.
/// Med en kärna finns inget att testa (godkänt).
#[cfg(feature = "selftest")]
fn test_tlb() -> bool {
    use crate::mm::{MapFlags, frame, phys_to_virt};
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static FIRST: AtomicU64 = AtomicU64::new(0);
    static SECOND: AtomicU64 = AtomicU64::new(0);
    static GO: AtomicBool = AtomicBool::new(false);
    static VA: AtomicU64 = AtomicU64::new(0);
    if arch::smp::online_count() < 2 {
        return true;
    }
    FIRST.store(0, Ordering::SeqCst);
    SECOND.store(0, Ordering::SeqCst);
    GO.store(false, Ordering::SeqCst);
    let (Some(b1), Some(b2)) = (frame::alloc(), frame::alloc()) else { return false };
    let (p1, p2) = (b1.phys(), b2.phys());
    unsafe {
        *(phys_to_virt(p1) as *mut u64) = 0x1111;
        *(phys_to_virt(p2) as *mut u64) = 0x2222;
    }
    let va = crate::mm::TEST_MAPPING_BASE;
    VA.store(va, Ordering::SeqCst);
    let threads_before = crate::sched::list().len();
    let mut ok = arch::paging::map(va, p1, 4096, MapFlags::READ).is_ok();
    ok &= crate::sched::spawn_on(1, "test-tlb", || {
        let p = VA.load(Ordering::SeqCst) as *const u64;
        FIRST.store(unsafe { core::ptr::read_volatile(p) }, Ordering::SeqCst);
        while !GO.load(Ordering::SeqCst) {
            core::hint::spin_loop();
        }
        SECOND.store(unsafe { core::ptr::read_volatile(p) }, Ordering::SeqCst);
    })
    .is_ok();
    let deadline = crate::time::ticks() + 2 * crate::time::HZ;
    while ok && FIRST.load(Ordering::SeqCst) == 0 && crate::time::ticks() < deadline {
        crate::sched::yield_now();
    }
    ok &= FIRST.load(Ordering::SeqCst) == 0x1111;
    ok &= arch::paging::unmap(va) == Some(p1);
    ok &= arch::paging::map(va, p2, 4096, MapFlags::READ).is_ok();
    GO.store(true, Ordering::SeqCst);
    while SECOND.load(Ordering::SeqCst) == 0 && crate::time::ticks() < deadline {
        crate::sched::yield_now();
    }
    ok &= SECOND.load(Ordering::SeqCst) == 0x2222;
    let _ = arch::paging::unmap(va);
    frame::free_block(b1);
    frame::free_block(b2);
    ok & crate::sched::wait_threads(threads_before, 2000)
}

/// Sidtabellerna under samtidig användning (DOS-014). En tråd per kärna
/// mappar, läser via, slår upp och tar bort sin egen sida i samma L1-tabell
/// som de andra (den första skapar mellantabellerna medan de andra försöker),
/// och slår samtidigt upp grannens sida: svaret ska vara ingen mappning eller
/// grannens egen sida, aldrig något annat. Under tiden kör huvudtråden W^X-
/// granskningen gång på gång, som ska vara ren varje gång. Granskningen med
/// en buffert på 1 (görs om tills den räcker) ska ge samma svar som vanligt.
#[cfg(feature = "selftest")]
fn test_paging_smp() -> bool {
    use crate::mm::{MapFlags, PAGE_SIZE, frame};
    use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    const MAX: usize = crate::sync::MAX_CPUS;
    static PHYS: [AtomicU64; MAX] = [const { AtomicU64::new(0) }; MAX];
    static ERRORS: AtomicUsize = AtomicUsize::new(0);
    static DONE: AtomicUsize = AtomicUsize::new(0);
    ERRORS.store(0, Ordering::SeqCst);
    DONE.store(0, Ordering::SeqCst);

    let quiet = arch::paging::audit();
    let retried_same = arch::paging::audit_with_capacity(1) == quiet;

    let cpus = arch::smp::online_count();
    // Varje `unmap` väntar på alla andra kärnor (TLB-shootdown), så arbetet
    // växer med kärnantalet i kvadrat: färre varv per kärna när de är många.
    let iter = (800 / cpus).clamp(25, 200);
    let base = crate::mm::TEST_MAPPING_BASE + (1 << 30);
    let mut blocks = alloc::vec::Vec::new();
    for (cpu, phys) in PHYS.iter().enumerate().take(cpus) {
        let Some(b) = frame::alloc() else { return false };
        // SAFETY: ramen är vår och nås skrivbart via HHDM.
        unsafe { *(crate::mm::phys_to_virt(b.phys()) as *mut u64) = 0xA0 + cpu as u64 };
        phys.store(b.phys(), Ordering::SeqCst);
        blocks.push(b);
    }
    let threads_before = crate::sched::list().len();
    let mut started = 0;
    // `cpu` är både kärnan tråden nålas till och index i PHYS.
    #[allow(clippy::needless_range_loop)]
    for cpu in 0..cpus {
        let r = crate::sched::spawn_on(cpu, "test-paging", move || {
            let va = base + cpu as u64 * PAGE_SIZE;
            let mine = PHYS[cpu].load(Ordering::SeqCst);
            let other_cpu = (cpu + 1) % cpus;
            let other_va = base + other_cpu as u64 * PAGE_SIZE;
            let other = PHYS[other_cpu].load(Ordering::SeqCst);
            let mut errors = 0;
            for i in 0..iter {
                if arch::paging::map(va, mine, PAGE_SIZE, MapFlags::READ).is_err() {
                    errors += 1;
                    continue;
                }
                errors += (arch::paging::translate(va).map(|t| t.0) != Some(mine)) as usize;
                // SAFETY: sidan är mappad (läsbar) av den här tråden just nu.
                let seen = unsafe { core::ptr::read_volatile(va as *const u64) };
                errors += (seen != 0xA0 + cpu as u64) as usize;
                match arch::paging::translate(other_va) {
                    None => {}
                    Some((p, _)) if p == other => {}
                    Some(_) => errors += 1,
                }
                errors += (arch::paging::unmap(va) != Some(mine)) as usize;
                errors += arch::paging::translate(va).is_some() as usize;
                if i % 16 == 0 {
                    crate::sched::yield_now();
                }
            }
            ERRORS.fetch_add(errors, Ordering::SeqCst);
            DONE.fetch_add(1, Ordering::SeqCst);
        });
        started += r.is_ok() as usize;
    }
    let mut audits = 0;
    let mut audits_clean = true;
    // Utan framsteg i 20 s: skriv trådarnas läge (en gång per 20 s) så att en
    // hängning i CI går att förstå (DOS-035). Väntan fortsätter: ramarna får
    // inte frigöras medan någon tråd kan använda dem.
    let mut last = (0, crate::time::ticks());
    while DONE.load(Ordering::SeqCst) < started {
        audits_clean &= arch::paging::audit().ok();
        audits += 1;
        crate::sched::sleep_ms(2);
        let done = DONE.load(Ordering::SeqCst);
        if done != last.0 {
            last = (done, crate::time::ticks());
        } else if crate::time::ticks() - last.1 > 20 * crate::time::HZ {
            last.1 = crate::time::ticks();
            crate::test::line(format_args!("paging_smp stalled done={} of {}", done, started));
            for t in crate::sched::list() {
                crate::test::line(format_args!("thread id={} name={} state={:?} cpu={} ticks={}", t.id, t.name, t.state, t.cpu, t.ticks));
            }
        }
    }
    // Ingen tidsgräns i väntan ovan: trådarna gör ett begränsat arbete och
    // använder ramarna nedan, som inte får frigöras förrän alla är klara.
    // Hänger något fångas det av testskriptets tidsgräns.
    let settled = crate::sched::wait_threads(threads_before, 3000);
    let unmapped = (0..cpus).all(|c| arch::paging::translate(base + c as u64 * PAGE_SIZE).is_none());
    for b in blocks {
        frame::free_block(b);
    }
    started == cpus
        && DONE.load(Ordering::SeqCst) == cpus
        && ERRORS.load(Ordering::SeqCst) == 0
        && audits > 0
        && audits_clean
        && retried_same
        && quiet.ok()
        && unmapped
        && settled
}

/// Slab-cacharna: många små objekt i en klass får egna, justerade adresser,
/// kommer nollställda, och när alla frigjorts finns högst en reservslab kvar.
#[cfg(feature = "selftest")]
fn test_slab() -> bool {
    use alloc::boxed::Box;
    use alloc::vec::Vec;
    let class = |s: &[crate::mm::slab::ClassStats]| s.iter().find(|c| c.size == 128).copied();
    let Some(before) = class(&crate::mm::heap::slab_stats()) else { return false };
    // 200 objekt om 100 byte (klass 128): mer än en slab rymmer.
    let mut objs: Vec<Box<[u8; 100]>> = Vec::with_capacity(200);
    let mut zeroed = true;
    for i in 0..200u8 {
        let b = Box::new([0u8; 100]);
        zeroed &= b.iter().all(|&x| x == 0);
        let mut b = b;
        b.fill(i);
        objs.push(b);
    }
    let addrs_ok = objs.iter().all(|b| (b.as_ptr() as usize).is_multiple_of(128))
        && objs.windows(2).all(|w| w[0].as_ptr() != w[1].as_ptr())
        && objs.iter().enumerate().all(|(i, b)| b.iter().all(|&x| x == i as u8));
    let Some(during) = class(&crate::mm::heap::slab_stats()) else { return false };
    drop(objs);
    let Some(after) = class(&crate::mm::heap::slab_stats()) else { return false };
    zeroed
        && addrs_ok
        && during.in_use == before.in_use + 200
        && during.slabs >= 2
        && after.in_use == before.in_use
        && after.slabs <= before.slabs + 1
}

/// Bootladdarens minne är återtaget: Limines svar är spärrade, kopiorna finns,
/// och de återtagna sidorna räknas som systemets minne.
#[cfg(feature = "selftest")]
fn test_reclaim() -> bool {
    use crate::limine::{self, MEMMAP_ACPI_RECLAIMABLE, MEMMAP_BOOTLOADER_RECLAIMABLE, MEMMAP_USABLE};
    let map = limine::memmap();
    // The allocator never has page 0 (DOS-292).
    let of = |e: &limine::MemmapEntry| (e.length / crate::mm::PAGE_SIZE).saturating_sub(u64::from(e.base == 0));
    let pages = |kind| map.iter().filter(|e| e.kind == kind).map(of).sum::<u64>();
    let (total, _) = crate::mm::frame::stats();
    // Hann inte alla kärnor lämna bootladdarens minne, eller parkerades någon
    // (DOS-015), ska inget av det ha lämnats till allokatorn.
    let freed = arch::smp::bootloader_memory_unused();
    let reclaimable = if freed { pages(MEMMAP_BOOTLOADER_RECLAIMABLE) } else { 0 };
    // Account for buddy metadata and usable pages refused during bootstrap.
    let acpi_pages = pages(MEMMAP_ACPI_RECLAIMABLE);
    let expected = pages(MEMMAP_USABLE) + reclaimable + acpi_pages - crate::mm::frame::boot_excluded_pages();
    let acpi_ok = crate::test::acpi_reclaim().is_some_and(|(copied, bytes)| {
        bytes == acpi_pages * crate::mm::PAGE_SIZE && crate::acpi::info() == copied
    });
    // DOS-022: kärnans egen kod är aldrig något allokatorn kan få, ett andra
    // återtagande lägger inte till något, och bootladdarens sidor är antingen
    // återtagna eller fortfarande märkta (parkerade kärnor).
    use crate::mm::frame::{self, PageState};
    let code = test_reclaim as *const () as u64;
    let kernel_ok = arch::paging::translate(code).is_some_and(|(p, _)| frame::page_state(p) == PageState::Unmanaged);
    // SAFETY: allt återvinningsbart är redan återtaget (eller hålls kvar för
    // parkerade kärnor och är då märkt `Reclaimable`, vilket kontrolleras
    // nedan i stället): när `freed` är sant finns inga sådana sidor kvar, och
    // anropet lägger inte till något.
    let again = if freed { unsafe { frame::reclaim_bootloader() } } else { 0 };
    let marks_ok = map.iter().filter(|e| e.kind == MEMMAP_BOOTLOADER_RECLAIMABLE && of(e) > 0).all(|e| {
        let first = crate::mm::align_up(e.base, crate::mm::PAGE_SIZE).max(crate::mm::PAGE_SIZE);
        let st = frame::page_state(first);
        if freed { st != PageState::Reclaimable && st != PageState::Unmanaged } else { st == PageState::Reclaimable }
    });
    kernel_ok
        && acpi_ok
        && frame::test_conflicting_ranges()
        && again == 0
        && marks_ok
        && limine::reclaimed()
        && crate::mm::reclaimed_bytes() == reclaimable * crate::mm::PAGE_SIZE
        && total <= expected
        && total + 64 >= expected
        && limine::bootloader().is_some()
        && limine::executable_address().is_some()
}

/// En händelse hamnar i loggen med rätt ID och fält, och uppstarten loggades.
#[cfg(feature = "selftest")]
fn test_events() -> bool {
    use crate::event::{self, Event, EventId, Key, Severity, Value};
    // The counter, not the log: with many CPUs the boot event has been
    // evicted from the log (the latest 32) by the time this test runs.
    let boot = event::count(EventId::BootComplete).0 == 1;
    Event::new(EventId::SettingChanged, Severity::Debug).with(Key::Setting, "selftest").with(Key::Value, 42).emit();
    let mut found = false;
    event::for_each(&mut |ev| {
        if ev.id == EventId::SettingChanged && ev.severity == Severity::Debug {
            let mut fields = ev.fields();
            found = matches!(
                (fields.next(), fields.next(), fields.next()),
                (Some((Key::Setting, Value::Text(s))), Some((Key::Value, Value::U64(42))), None) if s.as_str() == "selftest"
            );
        }
    });
    // Stabila nummer: får aldrig ändras (se event.rs).
    let stable = EventId::BootComplete.number() == 1 && EventId::SettingChanged.number() == 7 && Key::Line.number() == 16;
    boot && found && stable
}

/// JSON-skrivaren: struktur, kommatecken och escaping enligt RFC 8259.
#[cfg(feature = "selftest")]
fn test_json() -> bool {
    use alloc::string::String;
    let mut out = String::new();
    let mut j = crate::json::Json::new(&mut out);
    j.begin_obj()
        .field_str("a", "x\"y\\z\n\u{1}å")
        .field_u64("b", 7)
        .key("c")
        .begin_arr()
        .bool(true)
        .null()
        .hex(255)
        .end_arr()
        .key("d")
        .begin_obj()
        .end_obj()
        .end_obj();
    out == r#"{"a":"x\"y\\z\n\u0001å","b":7,"c":[true,null,"0xff"],"d":{}}"#
}

// ---- Avsiktliga fel ----

/// Ett fel som `crash` och testläget kan framkalla.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Crash {
    /// Ogiltig instruktion.
    Ud,
    /// Skriv till kärnans egen kod: stoppas av W^X.
    Wx,
    /// Skriv till kärnkoden via HHDM-aliaset: stoppas av fysisk W^X.
    Hhdm,
    /// Write to the relocated pointer tables (`.data.rel.ro`/`.got`): read-only
    /// after boot (DOS-188).
    Relro,
    /// Kör data: stoppas av NX.
    Nx,
    /// Läs nära adress noll: första sidan är aldrig mappad.
    Null,
    /// Oändlig rekursion: stoppas av stackens skyddssida.
    Stack,
    /// Lämna CPU:n med ett lås hållet: upptäcks och stoppas (DOS-009).
    YieldLocked,
    /// Frigör samma fysiska sida två gånger: upptäcks och stoppas (DOS-008).
    DoubleFree,
    /// Frigör ett block med fel storlek: upptäcks och stoppas (DOS-008).
    BadOrder,
    /// Rör kontextbytets avbrottsläge med avbrott påslagna: upptäcks och
    /// stoppas (DOS-019).
    SwitchState,
    /// Panik medan en annan kärna håller konsolens lås: de andra kärnorna
    /// stoppas, utskriften fungerar ändå (DOS-021).
    PanicSmp,
    /// En kärna med avbrott avstängda som inte svarar på TLB-shootdown:
    /// kontrollerat stopp efter tidsgränsen, inget minne frigörs (DOS-024).
    TlbTimeout,
    /// Kärnan läser en användarsida: stoppas av SMAP.
    Smap,
    /// Kärnan kör en användarsida: stoppas av SMEP.
    Smep,
    #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
    ControlPin,
    /// A panic while a guest that never stops has the other CPU: that one is stopped too (DOS-257).
    #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
    PanicGuest,
}

/// Vilket fel kärnan ska rapportera för en framkallad krasch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Expected {
    /// CPU-undantag med det här numret.
    Vector(u64),
    /// Sidfel (eller dubbelfel på skyddssida) med den här förklaringen.
    Reason(crate::panic::FaultReason),
    /// Ett fel som kärnan själv upptäcker och stoppar för (`panic::bug`).
    Bug(crate::panic::Bug),
}

impl Crash {
    pub const ALL: &[Crash] = &[Crash::Ud, Crash::Wx, Crash::Hhdm, Crash::Relro, Crash::Nx, Crash::Null, Crash::Stack, Crash::YieldLocked, Crash::DoubleFree, Crash::BadOrder, Crash::SwitchState, Crash::PanicSmp, Crash::TlbTimeout, Crash::Smap, Crash::Smep,
        #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
        Crash::ControlPin,
        #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
        Crash::PanicGuest,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Crash::Ud => "ud",
            Crash::Wx => "wx",
            Crash::Hhdm => "hhdm",
            Crash::Relro => "relro",
            Crash::Nx => "nx",
            Crash::Null => "null",
            Crash::Stack => "stack",
            Crash::YieldLocked => "yield_locked",
            Crash::DoubleFree => "double_free",
            Crash::BadOrder => "bad_order",
            Crash::SwitchState => "switch_state",
            Crash::PanicSmp => "panic_smp",
            Crash::TlbTimeout => "tlb_timeout",
            Crash::Smap => "smap",
            Crash::Smep => "smep",
            #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
            Crash::ControlPin => "control_pin",
            #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
            Crash::PanicGuest => "panic_guest",
        }
    }

    pub fn from_code(code: &str) -> Option<Crash> {
        Crash::ALL.iter().copied().find(|c| c.code() == code)
    }

    pub fn expected(self) -> Expected {
        match self {
            Crash::Ud => Expected::Vector(crate::arch::UNDEFINED_INSTRUCTION),
            Crash::Wx | Crash::Hhdm | Crash::Relro => Expected::Reason(crate::panic::FaultReason::WriteReadonly),
            Crash::Nx => Expected::Reason(crate::panic::FaultReason::ExecNx),
            Crash::Null => Expected::Reason(crate::panic::FaultReason::Null),
            Crash::Stack => Expected::Reason(crate::panic::FaultReason::StackGuard),
            Crash::YieldLocked => Expected::Bug(crate::panic::Bug::ScheduleWithLock),
            Crash::DoubleFree => Expected::Bug(crate::panic::Bug::FrameDoubleFree),
            Crash::BadOrder => Expected::Bug(crate::panic::Bug::FrameInvalid),
            Crash::SwitchState => Expected::Bug(crate::panic::Bug::SwitchStateMisuse),
            Crash::PanicSmp => Expected::Bug(crate::panic::Bug::TestPanic),
            #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
            Crash::PanicGuest => Expected::Bug(crate::panic::Bug::TestPanic),
            Crash::TlbTimeout => Expected::Bug(crate::panic::Bug::TlbShootdownTimeout),
            Crash::Smap => Expected::Reason(crate::panic::FaultReason::UserAccess),
            Crash::Smep => Expected::Reason(crate::panic::FaultReason::UserExec),
            #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
            Crash::ControlPin => Expected::Bug(crate::panic::Bug::ControlPinLost),
        }
    }
}

static PANIC_SMP_COUNTER: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Räknaren som tråden i `crash:panic_smp` ökar (testläget kontrollerar att
/// den står still när kärnan stoppats).
pub fn panic_smp_counter() -> u64 {
    PANIC_SMP_COUNTER.load(core::sync::atomic::Ordering::SeqCst)
}

#[allow(unconditional_recursion)]
fn recurse(depth: u64) -> u64 {
    let buf = core::hint::black_box([depth; 64]);
    recurse(depth + 1) + buf[0]
}

/// Framkalla felet. Kommer normalt inte tillbaka: undantagshanteraren tar över.
pub fn trigger(crash: Crash) {
    match crash {
        #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
        Crash::ControlPin => arch::cpu::simulate_lost_wp(),
        Crash::Wx => unsafe { core::ptr::write_volatile(trigger as *const () as *mut u8, 0xC3) },
        Crash::Relro => {
            // The ISR table lives here; a write must fault, not land.
            let (start, end) = arch::paging::relro_range();
            if start < end {
                unsafe { core::ptr::write_volatile(start as *mut u8, 0) };
            }
        }
        Crash::Hhdm => {
            let code = trigger as *const () as u64;
            if let Some((phys, _)) = arch::paging::translate(code) {
                unsafe { core::ptr::write_volatile(crate::mm::phys_to_virt(phys), 0xC3) };
            }
        }
        Crash::Nx => {
            let code = alloc::vec![0xC3u8; 16];
            let f: extern "C" fn() = unsafe { core::mem::transmute(code.as_ptr()) };
            f();
        }
        Crash::Null => unsafe {
            core::ptr::read_volatile(core::hint::black_box(0x10usize) as *const u64);
        },
        Crash::Stack => {
            core::hint::black_box(recurse(0));
        }
        Crash::Ud => arch::trigger_exception(),
        Crash::YieldLocked => {
            let _held = TEST_DATA.lock();
            crate::sched::yield_now();
        }
        Crash::DoubleFree => {
            if let Some(p) = crate::mm::frame::alloc() {
                let phys = p.into_raw();
                // SAFETY: avsiktligt fel, för att visa att det upptäcks.
                unsafe {
                    crate::mm::frame::free_raw(phys, 0);
                    crate::mm::frame::free_raw(phys, 0);
                }
            }
        }
        #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
        Crash::PanicGuest => crate::virtual_guest::vm::panic_beside_guest(),
        Crash::PanicSmp => {
            // Kärna 1 tar konsolens lås och räknar för evigt; sedan panik här.
            use core::sync::atomic::Ordering;
            let _ = crate::sched::spawn_on(1, "hold-console", || {
                let _held = crate::console::CONSOLE.lock();
                loop {
                    PANIC_SMP_COUNTER.fetch_add(1, Ordering::SeqCst);
                    core::hint::spin_loop();
                    // No interrupt reaches a core that masks them there, so the kernel's own loops ask.
                    #[cfg(target_arch = "aarch64")]
                    crate::arch::smp_poll();
                }
            });
            let deadline = crate::time::ticks() + 2 * crate::time::HZ;
            while PANIC_SMP_COUNTER.load(Ordering::SeqCst) == 0 && crate::time::ticks() < deadline {
                crate::sched::yield_now();
            }
            crate::panic::bug(crate::panic::Bug::TestPanic);
        }
        Crash::Smap | Crash::Smep => {
            // En användarsida (läsbar och körbar, `ret`) i en egen rymd, och
            // en kärntråd i den rymden som läser respektive anropar den.
            use crate::mm::{MapFlags, addrspace::AddressSpace, frame};
            const VA: u64 = 0x40_0000;
            let Ok(space) = AddressSpace::new() else { return };
            let Some(page) = frame::alloc() else { return };
            // SAFETY: ny sida, bara vår, nås via HHDM.
            unsafe { *crate::mm::phys_to_virt(page.phys()) = 0xC3 };
            if space.map(VA, page, MapFlags::RX).is_err() {
                return;
            }
            let exec = crash == Crash::Smep;
            let _ = crate::sched::spawn_in(space, None, "smap-smep", move || {
                if exec {
                    // SAFETY: avsiktligt fel: SMEP ska stoppa anropet.
                    let f: extern "C" fn() = unsafe { core::mem::transmute(VA as usize) };
                    f();
                } else {
                    // SAFETY: avsiktligt fel: SMAP ska stoppa läsningen.
                    let _ = unsafe { core::ptr::read_volatile(VA as *const u8) };
                }
            });
            // Felet kommer i den andra tråden; vänta på det.
            crate::sched::sleep_ms(2000);
        }
        Crash::TlbTimeout => {
            // Kärna 1 stänger av avbrotten och svarar aldrig; sedan avmappas en
            // sida här. Shootdownen ska ge upp med ett kontrollerat stopp.
            use crate::mm::{MapFlags, frame};
            use core::sync::atomic::Ordering;
            let _ = crate::sched::spawn_on(1, "deaf", || {
                // Avsiktligt: avbrott av för gott på den här kärnan, utan
                // avbrottsskydd och utan att svara på shootdowns.
                let _ = arch::interrupts_disable();
                loop {
                    PANIC_SMP_COUNTER.fetch_add(1, Ordering::SeqCst);
                    core::hint::spin_loop();
                }
            });
            let deadline = crate::time::ticks() + 2 * crate::time::HZ;
            while PANIC_SMP_COUNTER.load(Ordering::SeqCst) == 0 && crate::time::ticks() < deadline {
                crate::sched::yield_now();
            }
            let va = crate::mm::TEST_MAPPING_BASE + 0x10_0000;
            if let Some(page) = frame::alloc() {
                let phys = page.into_raw();
                if arch::paging::map(va, phys, 4096, MapFlags::READ).is_ok() {
                    // Kommer aldrig tillbaka: shootdownen stoppar kärnan.
                    let _ = arch::paging::unmap(va);
                }
            }
        }
        Crash::SwitchState => {
            // SAFETY: avsiktligt fel (avbrotten är påslagna), för att visa att
            // det upptäcks innan räknaren ändras.
            unsafe { crate::sync::reset_for_new_thread() };
        }
        Crash::BadOrder => {
            if let Some(p) = crate::mm::frame::alloc_block(1) {
                let phys = p.into_raw();
                // SAFETY: avsiktligt fel (block om 2 sidor frigörs som 1).
                unsafe { crate::mm::frame::free_raw(phys, 0) };
            }
        }
    }
}
