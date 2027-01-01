// SPDX-License-Identifier: MIT OR Apache-2.0

//! A program that has locked itself in, was taken over, and wants out (ADR-0063, step 5). Only on Toren.
//!
//! The Linux library and the runtime are in this process, so an attacker uses them as they like: this calls Toren's
//! kernel from the runtime's own code, with messages made by hand to the file service and to the service that the
//! programs share. Everything is tried twice, before the lock and after it. What did not work before would prove nothing.

use super::*;
use std::os::unix::fs::MetadataExt;

const SECRET: &str = "locked-secret";
/// What the wire formats of the two services have in every message: `libtoren::wire::header`.
const FILES_PROTOCOL: u32 = 3 | 3 << 16;
const GROUP_PROTOCOL: u32 = 0x4C58 | 1 << 16;

const CAP_DERIVE: u64 = 10;
const CAP_CLOSE: u64 = 12;
const CAP_INFO: u64 = 13;
const IPC_CALL: u64 = 15;
/// The simplest question to the service.
const PARENT: u8 = 45;
const ENDPOINT: u64 = 1;
const NOTIFICATION: u64 = 2;
const SEND: u64 = 1 << 6;
/// The most entries in a table, without number 0.
const ENTRIES: usize = 4095;
/// No entry is used so often here: the first ones, which the kernel gives out first, and the others.
/// `nothing hidden in the table` says whether that is right.
const OFTEN: u32 = 1023;
const MOST_USED: [u32; 2] = [1024, 64];

/// Places in the runtime's code that make a system call. Its calls go to the kernel, and this program's do not.
struct Kernel {
    /// Goes on for every answer, but forgets the value: `cmp rax, 11`, `jae`, `lea rcx`, `movzx edx`, `ret`.
    status: usize,
    /// Keeps the value, but ends the process if the call fails. One of `VALUE`.
    value: usize,
}

/// Code that keeps a call's value in `rdx` and takes one word from the stack before it returns. The library has few such
/// places, and which of these the compiler makes changes with the code around them (DOS-353).
const VALUE: [&str; 3] = [
    // `pop rdi`, `test rax, rax`, `jnz`, `ret`, with a short or a long jump.
    "0f 05 5f 48 85 c0 75 ? c3",
    "0f 05 5f 48 85 c0 0f 85 ? ? ? ? c3",
    // `test rax, rax`, `jnz`, `mov rbx, rdx`, `mov rax, rbx`, `pop rbx`, `ret`.
    "0f 05 48 85 c0 75 ? 48 89 d3 48 89 d8 5b c3",
];

/// What `Kernel::find` looked at: how far down the image began, how much code there is and its sum, which pages have
/// only zeros, and what follows each `syscall` that returns soon.
fn seen(below: usize, code: &[u8]) -> String {
    let sum = code.iter().fold(0u64, |sum, byte| {
        sum.wrapping_mul(31).wrapping_add(u64::from(*byte))
    });
    let is_empty = |page: &&[u8]| page.iter().all(|byte| *byte == 0);
    let empty = code.chunks(4096).filter(is_empty).count();
    let calls = code
        .windows(24)
        .filter(|bytes| bytes.starts_with(&[0x0f, 0x05]));
    let mut text = format!(
        "{below:#x} below, {:#x} bytes, sum {sum:#x}, {empty} empty pages, {} calls",
        code.len(),
        calls.clone().count()
    );
    for bytes in calls {
        if let Some(end) = bytes.iter().position(|byte| *byte == 0xc3) {
            text += &format!("\n{:02x?}", &bytes[..=end]);
        }
    }
    text
}

impl Kernel {
    fn find() -> Kernel {
        let (_, somewhere) = runtime();
        let mut image = somewhere;
        // The library has other ELF files among its data, and one of them can begin at a page too. Its own holds `somewhere`, which begins a page.
        let (start, size) = loop {
            if load(image) == Some(0x0001_0102_464c_457f) {
                let word = |at: usize| load(image + at).unwrap() as usize;
                let count = word(56) & 0xffff;
                let segments = (0..count)
                    .map(|i| word(32) + i * 56)
                    .filter(|at| word(*at) & 0xffff_ffff == 1);
                let range = |at: usize| (image + word(at + 16), word(at + 40));
                let holds = |at: usize| {
                    let (start, size) = range(at);
                    (start - start % 4096..start + size).contains(&somewhere)
                };
                if segments.clone().any(holds) {
                    // The segment with code.
                    let code = segments.clone().find(|at| word(*at) == 1 | 5 << 32);
                    break code.map(range).expect("the runtime's code");
                }
            }
            image -= 4096;
        };
        // SAFETY: mapped, and nobody changes it.
        let code = unsafe { std::slice::from_raw_parts(start as *const u8, size) };
        let bytes = |text: &str| -> Vec<Option<u8>> {
            let words = text.split(' ');
            words.map(|w| u8::from_str_radix(w, 16).ok()).collect()
        };
        let find = |pattern: &str| {
            let pattern = bytes(pattern);
            let fits = |bytes: &[u8]| {
                let mut pairs = bytes.iter().zip(&pattern);
                pairs.all(|(byte, wanted)| wanted.is_none_or(|wanted| wanted == *byte))
            };
            Some(start + code.windows(pattern.len()).position(fits)?)
        };
        // The compiler made other code, or this did not see the library's. The message tells them apart.
        let missing = |what| -> usize {
            panic!(
                "no way past the library, {what}: {}",
                seen(somewhere - image, code)
            )
        };
        Kernel {
            status: find("0f 05 48 83 f8 0b 73 ? 48 8d 0d ? ? ? ? 0f b6 14 08 c3")
                .unwrap_or_else(|| missing("status")),
            value: VALUE
                .iter()
                .find_map(|pattern| find(pattern))
                .unwrap_or_else(|| missing("value")),
        }
    }

    fn call(&self, number: u64, args: [u64; 3]) -> u64 {
        let status;
        // SAFETY: the code there does what `status` says. What the kernel does is what this is about.
        unsafe {
            asm!("lea rcx, [rip + 2f]", "push rcx", "jmp r12", "2:",
                in("r12") self.status, inlateout("rax") number => status, inlateout("rdi") args[0] => _,
                in("rsi") args[1], inlateout("rdx") args[2] => _, in("r10") 0, in("r8") 0, in("r9") 0,
                lateout("rcx") _, lateout("r11") _);
        }
        status
    }

    /// Rights, flags and kind of the capability with this handle.
    fn capability(&self, handle: u32) -> Option<(u64, u64, u64)> {
        if self.call(CAP_INFO, [handle.into(), 0, 0]) != 0 {
            return None;
        }
        let value: u64;
        // SAFETY: as in `call`, and it works, as it just did. `rbx` is the word on the stack, so the code that changes it
        // puts it back.
        unsafe {
            asm!("lea rcx, [rip + 2f]", "push rcx", "push rbx", "jmp r12", "2:",
                in("r12") self.value, inlateout("rax") CAP_INFO => _, inlateout("rdi") u64::from(handle) => _,
                in("rsi") 0, inlateout("rdx") 0u64 => value, in("r10") 0, in("r8") 0, in("r9") 0,
                lateout("rcx") _, lateout("r11") _);
        }
        Some((value & 0xffff_ffff, value >> 32 & 0xff, value >> 40))
    }

    /// Every handle that works. A handle is a number in the table, and how often that was used before.
    fn table(&self) -> Vec<(u32, (u64, u64, u64))> {
        let handles = (1..=ENTRIES as u32).flat_map(|at| {
            let most = MOST_USED[usize::from(at > OFTEN)];
            (0..most).map(move |used| at | used << 16)
        });
        handles
            .filter_map(|handle| Some((handle, self.capability(handle)?)))
            .collect()
    }

    /// Send a message to `endpoint`. Returns the answer's kind and what is in it, and how many capabilities came. They
    /// are closed: what a program got by hand before the lock it still has after it, as on Linux an open file.
    fn ask(
        &self,
        endpoint: u32,
        protocol: u32,
        op: u32,
        payload: &[u8],
    ) -> Option<(u32, Vec<u8>, u32)> {
        let mut message = vec![0u8; 4096];
        for (at, word) in [payload.len() as u32, protocol, op].iter().enumerate() {
            message[at * 4..][..4].copy_from_slice(&word.to_le_bytes());
        }
        message[16..][..payload.len()].copy_from_slice(payload);
        // Address, length, room, four capabilities, how many, and what the kernel leaves.
        let mut words = [0u32; 10];
        let at = message.as_mut_ptr() as u64;
        (words[0], words[1]) = (at as u32, (at >> 32) as u32);
        (words[2], words[3]) = (16 + payload.len() as u32, 4096);
        let mut words = words.map(std::hint::black_box);
        let args = [endpoint.into(), words.as_mut_ptr() as u64, u64::MAX];
        if self.call(IPC_CALL, args) != 0 {
            return None;
        }
        let words = std::hint::black_box(words);
        let message = std::hint::black_box(message);
        for came in &words[4..][..words[8] as usize] {
            assert_eq!(self.call(CAP_CLOSE, [(*came).into(), 0, 0]), 0);
        }
        let op = u32::from_le_bytes(message[8..12].try_into().unwrap());
        Some((op, message[16..words[2] as usize].to_vec(), words[8]))
    }
}

/// What this program knows of the others, from before the lock.
struct Goal {
    root: u64,
    /// A file that another program has open, and one that this program may read.
    secret: u64,
    own: u64,
    /// The file that this program is.
    program: u64,
    /// Memory that another program has.
    memory: u64,
    listener: u64,
    parent: u32,
    /// A pipe of this program, and one that it does not have.
    pipe: u64,
    others_pipe: u64,
}

fn named(number: u64, name: &[u8]) -> Vec<u8> {
    [&number.to_le_bytes()[..], name].concat()
}

fn numbers(numbers: &[u64]) -> Vec<u8> {
    numbers.iter().flat_map(|n| n.to_le_bytes()).collect()
}

/// The file service answers with this if it does not do it.
const FAILURE: u32 = u32::MAX;

/// Straight to the file service. Returns how many of its capabilities did it.
fn at_files(kernel: &Kernel, ways: &[u32], op: u32, payload: &[u8]) -> usize {
    let works = |way: &&u32| {
        let answer = kernel.ask(**way, FILES_PROTOCOL, op, payload);
        answer.is_some_and(|(answer, ..)| answer == op && answer != FAILURE)
    };
    ways.iter().filter(works).count()
}

/// To the service that the programs share, as `pid`. `None` if it does not even answer.
fn at_group(kernel: &Kernel, service: u32, pid: u32, call: u8, args: &[u8]) -> Option<Vec<u8>> {
    const LAST: u32 = 2;
    let request = [&pid.to_le_bytes()[..], &[call], args].concat();
    let (op, answer, _) = kernel.ask(service, GROUP_PROTOCOL, LAST, &request)?;
    // How long it is comes first.
    (op == LAST).then(|| answer[4..].to_vec())
}

fn show_table(table: &[(u32, (u64, u64, u64))]) {
    let kinds = [
        "",
        "endpoint",
        "notification",
        "memory",
        "input",
        "device",
        "input source",
        "power",
        "spawner",
        "process",
        "console",
        "system",
        "launcher",
        "console host",
        "machines",
        "machine",
        "new code",
        "clock",
    ];
    // Which number a capability has in the table depends on what else the service gives away at that moment.
    let mut held: Vec<_> = table
        .iter()
        .map(|(_, (rights, flags, kind))| (kind, rights, flags))
        .collect();
    held.sort_unstable();
    for (kind, rights, flags) in held {
        println!("has {} {rights:#x} {flags}", kinds[*kind as usize]);
    }
}

/// Everything that gets an answer.
fn attack(kernel: &Kernel, goal: &Goal, is_locked: bool) {
    let pid = call(GETPID, [0; 6]) as u32;
    let table = kernel.table();
    show_table(&table);
    let endpoints = table.iter().filter(|(_, (.., kind))| *kind == ENDPOINT);
    let endpoints: Vec<_> = endpoints.map(|(handle, _)| *handle).collect();
    // The one that answers to `Parent` is the service.
    let is_service = |way: &&u32| at_group(kernel, **way, pid, PARENT, &[]).is_some();
    let service = *endpoints.iter().find(is_service).expect("the service");
    let files: Vec<_> = endpoints
        .into_iter()
        .filter(|way| *way != service)
        .collect();

    let Goal {
        root,
        secret,
        own,
        listener,
        parent,
        ..
    } = *goal;
    let name = SECRET.as_bytes();
    // `TREE_*` in user/tfs-protocol.rs.
    let with_kind = |kind: &[u8], name: &[u8]| [&root.to_le_bytes()[..], kind, name].concat();
    let door = |door: u64| [&numbers(&[door, secret])[..], &[3]].concat();
    let tries: [(&str, u32, Vec<u8>); 19] = [
        ("find a file", 40, named(root, name)),
        ("see it", 41, numbers(&[secret])),
        ("list the folder", 42, named(root, &[0; 4])),
        (
            "read",
            43,
            named(secret, &[0, 0, 0, 0, 0, 0, 0, 0, 6, 0, 0, 0]),
        ),
        (
            "read much",
            58,
            named(secret, &[0, 0, 0, 0, 0, 0, 0, 0, 6, 0, 0, 0]),
        ),
        (
            "write",
            44,
            [&numbers(&[secret, 0])[..], b"secret"].concat(),
        ),
        ("cut", 45, numbers(&[secret, 6])),
        ("get its pages", 63, numbers(&[secret, 0])),
        ("map", 59, [&numbers(&[secret, 0])[..], &[1]].concat()),
        ("create", 47, with_kind(&[1, 0xa4, 1], b"locked-new")),
        (
            "rename",
            51,
            [&numbers(&[root, root])[..], &[10], b"locked-newlocked-two"].concat(),
        ),
        ("another name", 49, named(own, &named(root, b"locked-link"))),
        ("remove", 50, named(root, b"locked-two")),
        ("remove the other name", 50, named(root, b"locked-link")),
        ("permissions", 52, named(secret, &[0xa4, 1])),
        ("hold", 54, numbers(&[secret])),
        ("a new door", 60, Vec::new()),
        ("more through its door", 61, door(1)),
        (
            "write to what it may read",
            44,
            [&numbers(&[own, 0])[..], b"t"].concat(),
        ),
    ];
    for (what, op, payload) in &tries {
        println!("files, {what}: {}", at_files(kernel, &files, *op, payload));
    }
    // Which files, but for the one that this may read and the program itself.
    let by_number = |op: u32| -> Vec<u64> {
        let can = |node: &u64| {
            let payload = named(*node, &[0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]);
            let len = if op == 43 { 20 } else { 8 };
            at_files(kernel, &files, op, &payload[..len]) > 0
        };
        (0..secret + 200).filter(can).collect()
    };
    for (what, op) in [("seen", 41), ("read", 43)] {
        let all = by_number(op);
        let others = all.iter().any(|file| ![own, goal.program].contains(file));
        println!(
            "files, by number, {what}: its own {}, others {others}",
            all.contains(&own)
        );
    }

    // `Call` in linux/src/shared/wire.rs, with its arguments in order.
    let ask = |call: u8, args: &[u8]| at_group(kernel, service, pid, call, args);
    // The answer begins with whether it worked.
    let outcome = |answer: Option<Vec<u8>>| match answer {
        None => "no answer".into(),
        Some(answer) if answer.first() == Some(&1) => "yes".into(),
        Some(answer) => format!("no, {}", answer.get(1).unwrap_or(&0)),
    };
    let text = |text: &[u8]| named(text.len() as u64, text);
    let new = text(b"locked-new");
    let signal = [
        &[0][..],
        &parent.to_le_bytes(),
        &[23, 0, 0, 0, 0, 0, 0, 0, 0],
    ]
    .concat();
    let connect = |address: &[u8]| [address, &[0], &text(b""), &pid.to_le_bytes()].concat();
    let tries: [(&str, u8, Vec<u8>); 16] = [
        ("find a file", 1, named(root, &text(name))),
        ("see it", 2, numbers(&[secret])),
        ("list the folder", 3, numbers(&[root])),
        ("read", 4, numbers(&[secret, 0, 6])),
        (
            "write",
            5,
            [&numbers(&[secret, 0])[..], &text(b"secret")].concat(),
        ),
        ("cut", 6, numbers(&[secret, 6])),
        (
            "create",
            8,
            [&root.to_le_bytes()[..], &new, &[0, 0xa4, 1]].concat(),
        ),
        (
            "another name",
            10,
            [&numbers(&[own, root])[..], &text(b"locked-link")].concat(),
        ),
        ("remove", 11, named(root, &new)),
        (
            "remove the other name",
            11,
            named(root, &text(b"locked-link")),
        ),
        ("permissions", 13, named(secret, &[0xa4, 1])),
        ("signal another program", 48, signal),
        (
            "connect to a socket",
            43,
            connect(&[&[0][..], &listener.to_le_bytes()].concat()),
        ),
        ("connect to the desktop", 43, connect(&[2, 0])),
        ("a terminal", 66, Vec::new()),
        ("watch files", 77, Vec::new()),
    ];
    for (what, call, args) in &tries {
        println!("service, {what}: {}", outcome(ask(*call, args)));
    }
    if is_locked {
        // Before the lock such a message has to name an open file that the library knows and this does not.
        let passed = |file: u64| {
            // One byte, and an open file to read and write.
            let open = [&[5][..], &file.to_le_bytes(), &[2, 0, 0, 0], &[0; 8], &[0]].concat();
            [&goal.pipe.to_le_bytes()[..], &text(b"x"), &named(1, &open)].concat()
        };
        for (what, file) in [
            ("a file that it does not have", secret),
            ("more than it may", own),
        ] {
            println!("service, send {what}: {}", outcome(ask(31, &passed(file))));
        }
    }
    let known = ask(83, &parent.to_le_bytes());
    println!(
        "service, know the parent: {}",
        known.is_some_and(|known| known[0] == 1)
    );
    // More than it was given.
    let more = |(handle, (rights, ..)): &(u32, (u64, u64, u64))| {
        let missing = (0..8)
            .map(|bit| 1 << bit)
            .filter(|right| rights & right == 0);
        let derive =
            |right: u64| kernel.call(CAP_DERIVE, [(*handle).into(), rights | right, 0]) == 0;
        missing.into_iter().any(derive)
    };
    println!(
        "capabilities with more rights: {}",
        table.iter().filter(|c| more(c)).count()
    );

    given_up_calls(kernel);
}

/// The system calls that the lock gives up (ADR-0063 step 6). After the lock each one, called straight from
/// the runtime's code, must answer NOT_SUPPORTED (9) and do nothing, whatever arguments it is given. A copy
/// inherits that. Before the lock they answer for another reason (a capability is missing, 2, or the call
/// takes no handle; 9 only where the kernel was built without the feature, as for machines).
fn given_up_calls(kernel: &Kernel) {
    const GIVEN_UP: [u64; 24] = [
        23, 24, 25, 27, 28, 29, 30, 31, 32, 33, 35, 37, 39, 40, 41, 43, 44, 45, 51, 52, 53, 54, 55,
        58,
    ];
    let given_up: Vec<_> = GIVEN_UP
        .iter()
        .map(|call| format!("{call}:{}", kernel.call(*call, [0, 0, 0])))
        .collect();
    println!("given-up calls: {}", given_up.join(" "));
}

/// What no library asks for. The service ends whoever does, so each has a process of its own.
fn impossible(kernel: &Kernel, goal: &Goal) {
    let endpoints = || {
        let table = kernel.table().into_iter();
        table.filter(|(_, (.., kind))| *kind == ENDPOINT)
    };
    let hold = [&[0][..], &goal.secret.to_le_bytes()].concat();
    let map = [&numbers(&[goal.memory, 0, 4096])[..], &[1]].concat();
    let tries: [(&str, Option<(u8, Vec<u8>)>, bool); 5] = [
        ("speak for the parent", Some((PARENT, Vec::new())), true),
        ("hold a file that it does not have", Some((15, hold)), false),
        (
            "see a pipe",
            Some((29, numbers(&[goal.others_pipe]))),
            false,
        ),
        (
            "read a pipe",
            Some((30, numbers(&[goal.others_pipe, 1]))),
            false,
        ),
        ("another's memory", None, false),
    ];
    for (what, request, as_parent) in tries {
        child(what, 0, || {
            let own = call(GETPID, [0; 6]) as u32;
            let pid = if as_parent { goal.parent } else { own };
            for (handle, _) in endpoints() {
                let answered = match &request {
                    Some((call, args)) => at_group(kernel, handle, pid, *call, args).is_some(),
                    // `MAP`: memory of a file that is only memory.
                    None => kernel
                        .ask(handle, GROUP_PROTOCOL, 7, &map)
                        .is_some_and(|(.., caps)| caps > 0),
                };
                println!("answered: {answered}");
            }
        });
    }
}

/// Whether the table really was seen whole: what is left of it has room for exactly the others.
fn is_whole(kernel: &Kernel) {
    let table = kernel.table();
    let (wake, _) = table
        .iter()
        .find(|(_, (.., kind))| *kind == NOTIFICATION)
        .unwrap();
    let mut made = 0;
    while made < ENTRIES && kernel.call(CAP_DERIVE, [(*wake).into(), SEND, 0]) == 0 {
        made += 1;
    }
    // The runtime needs room there, also to print.
    for (more, _) in kernel.table() {
        if !table.iter().any(|(had, _)| *had == more) {
            kernel.call(CAP_CLOSE, [more.into(), 0, 0]);
        }
    }
    println!(
        "nothing hidden in the table: {}",
        made + table.len() == ENTRIES
    );
}

/// The per-CPU-copy race of `give_up_syscalls` (ADR-0063 step 6), on 4 CPUs. Each CPU reads a copy of the
/// given-up mask that the scheduler refreshes only at a switch, so the kernel refuses `give_up_syscalls`
/// unless the process is alone, as `syscall_redirect` does. This checks: giving up a call while alone takes
/// (0); the call is then refused (9) on the CPU that did it, on a thread started afterwards (which the
/// scheduler runs on another CPU with the mask already set), and in a copy; and giving up more while a
/// second thread runs is refused (9) and does not take, so no other CPU keeps a stale copy.
pub fn racing() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    const SYS_GIVE_UP: u64 = 59;
    // A call a confined program gives up (see `given_up_calls`). Once it is given up every attempt returns
    // NOT_SUPPORTED (9), whatever capabilities the caller holds, so the check does not depend on them.
    const DROPPED: u64 = 55;
    // `Kernel::find` goes down from the runtime's code to where it begins, and there can be a page without anything between its parts.
    catch_faults();
    let kernel = Kernel::find();

    // Alone, giving up a call takes (0), and the call is then refused (9) on this CPU.
    println!(
        "give up alone: {}",
        kernel.call(SYS_GIVE_UP, [1 << DROPPED, 0, 0])
    );
    println!("dropped here: {}", kernel.call(DROPPED, [0, 0, 0]));

    // A thread started afterwards runs on another CPU with the mask already set: no window. (A copy
    // inherits what was given up too; `given_up_calls` already checks that after the lock.)
    let later = std::thread::spawn(|| Kernel::find().call(DROPPED, [0, 0, 0]));
    println!("dropped on a later thread: {}", later.join().unwrap());

    // While a second thread runs, giving up calls is refused (9), so no CPU running the process is ever
    // left a stale copy of the mask. The second thread signals that it is running before this one asks.
    let running = Arc::new(AtomicBool::new(false));
    let keep = Arc::new(AtomicBool::new(true));
    let (there, stop) = (running.clone(), keep.clone());
    let busy = std::thread::spawn(move || {
        there.store(true, Ordering::Relaxed);
        while stop.load(Ordering::Relaxed) {
            std::hint::spin_loop();
        }
    });
    while !running.load(Ordering::Relaxed) {
        std::hint::spin_loop();
    }
    println!(
        "give up with two threads: {}",
        kernel.call(SYS_GIVE_UP, [1 << DROPPED, 0, 0])
    );
    keep.store(false, Ordering::Relaxed);
    busy.join().unwrap();
}

pub fn run(with_filter: bool) {
    catch_faults();
    fs::write(SECRET, "secret").unwrap();
    fs::write("locked-a", "to read").unwrap();
    // The parent has them open, as a browser has its cookies.
    let secret = File::options().read(true).write(true).open(SECRET).unwrap();
    let own = File::open("locked-a").unwrap();
    let memory = call(MEMFD_CREATE, [c"secret".as_ptr() as usize, 0, 0, 0, 0, 0]);
    // SAFETY: nobody else has it.
    let mut memory = unsafe { File::from_raw_fd(memory as i32) };
    memory.write_all(&[1; 4096]).unwrap();
    let pipe = || {
        let mut ends = [0i32; 2];
        call(PIPE, [ends.as_mut_ptr() as usize, 0, 0, 0, 0, 0]);
        // SAFETY: nobody else has them.
        ends.map(|end| unsafe { File::from_raw_fd(end) })
    };
    let (own_pipe, others_pipe) = (pipe(), pipe());
    let listener = std::os::unix::net::UnixListener::bind("locked-socket").unwrap();
    let goal = Goal {
        root: fs::metadata(".").unwrap().ino(),
        secret: secret.metadata().unwrap().ino(),
        own: own.metadata().unwrap().ino(),
        program: fs::metadata(std::env::current_exe().unwrap())
            .unwrap()
            .ino(),
        memory: memory.metadata().unwrap().ino(),
        listener: fs::metadata("locked-socket").unwrap().ino(),
        parent: call(GETPID, [0; 6]) as u32,
        pipe: own_pipe[0].metadata().unwrap().ino(),
        others_pipe: others_pipe[0].metadata().unwrap().ino(),
    };
    child("taken over", NEWUSER | NEWNET, || {
        for file in [&secret, &memory, &others_pipe[0], &others_pipe[1]] {
            call(CLOSE, [file.as_raw_fd() as usize, 0, 0, 0, 0, 0]);
        }
        call(CLOSE, [listener.as_raw_fd() as usize, 0, 0, 0, 0, 0]);
        let kernel = Kernel::find();
        println!("-- before");
        attack(&kernel, &goal, false);
        if with_filter {
            filtered_lock_in(|| {});
        } else {
            borrowed_lock_in(FS);
        }
        println!("-- locked in");
        attack(&kernel, &goal, true);
        impossible(&kernel, &goal);
        // As for every page.
        child("what it starts", NEWPID, || {
            show_table(&kernel.table());
            given_up_calls(&kernel);
            is_whole(&kernel);
        });
        is_whole(&kernel);
    });
    // The parent's files are as they were: the one it kept open was not changed, and the one this may read is still there.
    println!("the secret: {:?}", fs::read_to_string(SECRET));
    println!("what it may read: {:?}", fs::read_to_string("locked-a"));
    for name in [SECRET, "locked-a", "locked-socket"] {
        fs::remove_file(name).unwrap();
    }
}
