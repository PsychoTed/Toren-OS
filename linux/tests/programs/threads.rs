// SPDX-License-Identifier: MIT OR Apache-2.0

//! Threads: through the standard library, and what is below it. Prints only what does not depend on
//! which thread is faster.

#[macro_use]
mod call;

use call::call;
use std::cell::Cell;
use std::ffi::c_int;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Barrier, Condvar, Mutex, OnceLock, RwLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// `struct sigaction` of the C libraries.
#[repr(C)]
struct Action {
    handler: usize,
    mask: [u64; 16],
    flags: c_int,
    restorer: usize,
}

unsafe extern "C" {
    fn sigaction(signal: c_int, new: *const Action, old: *mut Action) -> c_int;
}

const SIGUSR1: usize = 10;
const SIGUSR2: usize = 12;
const SA_RESTART: c_int = 0x1000_0000;

const READ: usize = 0;
const CLOSE: usize = 3;
const POLL: usize = 7;
const SIGPROCMASK: usize = 14;
const DUP2: usize = 33;
const NANOSLEEP: usize = 35;
const GETPID: usize = 39;
const SENDFILE: usize = 40;
const ACCEPT: usize = 43;
const FORK: usize = 57;
const EXECVE: usize = 59;
const EXIT: usize = 60;
const WAIT4: usize = 61;
const KILL: usize = 62;
const SIGKILL: usize = 9;
const FLOCK: usize = 73;
const SIGTIMEDWAIT: usize = 128;
const GETTID: usize = 186;
const TKILL: usize = 200;
const FUTEX: usize = 202;
const EXIT_GROUP: usize = 231;
const EPOLL_WAIT: usize = 232;
const TGKILL: usize = 234;
const SET_ROBUST_LIST: usize = 273;
const EPOLL_CREATE1: usize = 291;

const WAIT: usize = 0;
const WAKE: usize = 1;
const REQUEUE: usize = 3;
const CMP_REQUEUE: usize = 4;
const WAKE_OP: usize = 5;
const WAIT_BITSET: usize = 9;
const WAKE_BITSET: usize = 10;
const PRIVATE: usize = 128;
const REAL_TIME: usize = 256;
const MANY: usize = i32::MAX as usize;

fn at(word: &AtomicU32) -> usize {
    word.as_ptr() as usize
}

fn gettid() -> usize {
    call(GETTID, [0; 6]) as usize
}

fn getpid() -> usize {
    call(GETPID, [0; 6]) as usize
}

fn handle(signal: usize, handler: extern "C" fn(c_int), flags: c_int) {
    let action = Action { handler: handler as usize, mask: [0; 16], flags, restorer: 0 };
    // SAFETY: a valid action.
    assert_eq!(unsafe { sigaction(signal as c_int, &action, null_mut()) }, 0);
}

fn block(how: usize, signal: usize) {
    let set = 1u64 << (signal - 1);
    call(SIGPROCMASK, [how, &raw const set as usize, 0, 8, 0, 0]);
}

fn answers() {
    let word = AtomicU32::new(5);
    let (a, short) = (at(&word), [0u64, 1_000_000]);
    let short = short.as_ptr() as usize;
    let past = [0u64, 0];
    let past = past.as_ptr() as usize;
    show!("wake nobody", FUTEX, a, WAKE, 1);
    show!("odd address", FUTEX, a + 1, WAKE, 1);
    show!("odd address", FUTEX, a + 2, WAIT, 5);
    show!("bad address", FUTEX, 0, WAIT, 5);
    show!("no address", FUTEX, usize::MAX - 3, WAKE | PRIVATE, 1);
    show!("another value", FUTEX, a, WAIT, 4);
    show!("another value, with time", FUTEX, a, WAIT, 4, short);
    show!("time", FUTEX, a, WAIT | PRIVATE, 5, short);
    show!("time", FUTEX, a, WAIT_BITSET, 5, past, 0, usize::MAX);
    show!("time", FUTEX, a, WAIT_BITSET | REAL_TIME, 5, past, 0, 1);
    show!("bad time", FUTEX, a, WAIT, 5, 8);
    let bad = [0u64, 1_000_000_000];
    show!("bad time", FUTEX, a, WAIT, 5, bad.as_ptr() as usize);
    show!("no bits", FUTEX, a, WAIT_BITSET, 5, short, 0, 0);
    show!("no bits", FUTEX, a, WAKE_BITSET, 1, 0, 0, 0);
    show!("requeue nobody", FUTEX, a, REQUEUE, 1, 1, a);
    show!("requeue, another value", FUTEX, a, CMP_REQUEUE, 1, 1, a, 6);
    show!("requeue fewer than none", FUTEX, a, CMP_REQUEUE, 1, usize::MAX, a, 5);
    show!("wake fewer than none", FUTEX, a, CMP_REQUEUE, usize::MAX, 1, a, 5);
    show!("requeue to an odd address", FUTEX, a, CMP_REQUEUE, 1, 1, a + 1, 5);
    show!("unknown", FUTEX, a, 99);
    let second = AtomicU32::new(0);
    let b = at(&second);
    // Set, add, set bits, clear bits, exchange bits, and none; the operand as it is and as a number of a bit.
    for operation in 0..16 {
        second.store(0x35, SeqCst);
        let encoded = operation << 28 | 5 << 12;
        show!("change and wake", FUTEX, a, WAKE_OP, 1, 1, b, encoded);
        println!("  {:#x}", second.load(SeqCst));
    }
    second.store(7, SeqCst);
    show!("add less than nothing", FUTEX, a, WAKE_OP | PRIVATE, 1, 1, b, 1 << 28 | 0xFFE << 12);
    println!("  {}", second.load(SeqCst));
    for comparison in 6..16 {
        show!("no comparison", FUTEX, a, WAKE_OP, 1, 1, b, comparison << 24);
    }
    show!("change at an odd address", FUTEX, a, WAKE_OP, 1, 1, b + 1, 0);
    show!("change nothing that is there", FUTEX, a, WAKE_OP, 1, 1, 0, 0);
    show!("list of another size", SET_ROBUST_LIST, a, 23);
    show!("nobody", TGKILL, getpid(), 0x3FFF_FFF0, 0);
    show!("bad thread", TGKILL, getpid(), 0, 0);
    show!("bad signal", TGKILL, getpid(), gettid(), 65);
    show!("another program", TGKILL, 0x3FFF_FFF0, gettid(), 0);
    show!("ourselves", TGKILL, getpid(), gettid(), 0);
}

/// Threads that wait on `first`, moved to `second` one by one, so that their order there is known.
///
/// A thread that Linux wakes for another reason after it was moved waits again, but on `first`, and a
/// wake-up from what it did before can come that late. So this looks after a while whether one went
/// back, and then starts again with new threads.
fn queue(first: &'static AtomicU32, second: &AtomicU32, count: u32, woken: &mpsc::Sender<u32>) {
    loop {
        let again = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::new();
        for i in 0..count {
            let (woken, again) = (woken.clone(), again.clone());
            threads.push(thread::spawn(move || {
                let result = call(FUTEX, [at(first), WAIT_BITSET, 0, 0, 0, 1 << i]);
                if !again.load(SeqCst) {
                    woken.send(i * 100 + result.unsigned_abs() as u32).unwrap();
                }
            }));
            while call(FUTEX, [at(first), CMP_REQUEUE, 0, 1, at(second), 0]) == 0 {
                thread::yield_now();
            }
        }
        thread::sleep(Duration::from_millis(10));
        if call(FUTEX, [at(first), CMP_REQUEUE, 0, MANY, at(second), 0]) == 0 {
            return;
        }
        again.store(true, SeqCst);
        while !threads.iter().all(thread::JoinHandle::is_finished) {
            call(FUTEX, [at(first), WAKE, MANY, 0, 0, 0]);
            call(FUTEX, [at(second), WAKE, MANY, 0, 0, 0]);
            thread::yield_now();
        }
    }
}

fn queues() {
    static FIRST: AtomicU32 = AtomicU32::new(0);
    let second = AtomicU32::new(0);
    let (sender, woken) = mpsc::channel();
    queue(&FIRST, &second, 6, &sender);
    show!("nobody is left", FUTEX, at(&FIRST), WAKE, MANY);
    show!("those with bit 3", FUTEX, at(&second), WAKE_BITSET, MANY, 0, 0, 1 << 3);
    println!("  {}", woken.recv().unwrap());
    show!("nobody with it now", FUTEX, at(&second), WAKE_BITSET, MANY, 0, 0, 1 << 3);
    show!("the first", FUTEX, at(&second), WAKE, 1);
    println!("  {}", woken.recv().unwrap());
    // Wakes one and moves one.
    show!("move", FUTEX, at(&second), CMP_REQUEUE, 1, 1, at(&FIRST), 0);
    println!("  {}", woken.recv().unwrap());
    show!("move the old way", FUTEX, at(&second), REQUEUE, 1, 1, at(&FIRST));
    println!("  {}", woken.recv().unwrap());
    // Behind the one that was moved before.
    for _ in 0..2 {
        show!("the last ones", FUTEX, at(&FIRST), WAKE, 1);
        println!("  {}", woken.recv().unwrap());
    }
    // Whether the one that waits there is woken depends on what the number was.
    for comparison in 0..6 {
        for (other, number) in [(0xFFF, u32::MAX), (0xFFF, 0), (0, u32::MAX)] {
            queue(&FIRST, &second, 1, &sender);
            second.store(number, SeqCst);
            // The number stays as it is.
            let encoded = 2 << 28 | comparison << 24 | other;
            let result = call(FUTEX, [at(&FIRST), WAKE_OP, 1, 1, at(&second), encoded]);
            println!("compare {comparison} {other:#x} {number:#x}: {result}");
            second.store(0, SeqCst);
            if result == 0 {
                call(FUTEX, [at(&second), WAKE, 1, 0, 0, 0]);
            }
            println!("  {}", woken.recv().unwrap());
        }
    }
    queue(&FIRST, &second, 3, &sender);
    show!("all", FUTEX, at(&second), WAKE, MANY);
    let mut all: Vec<_> = woken.iter().take(3).collect();
    all.sort_unstable();
    println!("  {all:?}");
}

struct Loud(&'static str);

impl Drop for Loud {
    fn drop(&mut self) {
        DROPPED.fetch_add(self.0.len(), SeqCst);
    }
}

static DROPPED: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static OWN: Cell<u32> = const { Cell::new(1) };
    static LOUD: Loud = const { Loud("four") };
}

fn library() {
    let total = Mutex::new(0u64);
    let table = RwLock::new(vec![0u64; 16]);
    let barrier = Barrier::new(8);
    let leaders = AtomicU32::new(0);
    thread::scope(|scope| {
        for i in 0..8 {
            let (total, table, barrier, leaders) = (&total, &table, &barrier, &leaders);
            scope.spawn(move || {
                OWN.set(OWN.get() + i);
                for round in 0..200 {
                    *total.lock().unwrap() += 1;
                    if round % 20 == i % 20 {
                        table.write().unwrap()[i as usize] += 1;
                    }
                    assert!(table.read().unwrap()[i as usize] <= 10);
                    if round % 50 == 0 && barrier.wait().is_leader() {
                        leaders.fetch_add(1, SeqCst);
                    }
                }
                assert_eq!(OWN.get(), 1 + i);
            });
        }
    });
    println!("total {}, {:?}", total.into_inner().unwrap(), table.into_inner().unwrap());
    println!("leaders {}, own {}", leaders.into_inner(), OWN.get());
    let threads: Vec<_> = (0..8).map(|_| thread::spawn(|| LOUD.with(|_| ()))).collect();
    threads.into_iter().for_each(|thread| thread.join().unwrap());
    println!("dropped {}", DROPPED.load(SeqCst));

    // A bounded queue makes both sides wait.
    let (sender, receiver) = mpsc::sync_channel(2);
    let senders: Vec<_> = (0..4u64)
        .map(|i| {
            let sender = sender.clone();
            thread::Builder::new()
                .name(format!("sender {i}"))
                .stack_size(64 << 10)
                .spawn(move || {
                    (0..100).for_each(|n| sender.send(i * n).unwrap());
                    thread::current().name().map(String::from)
                })
                .unwrap()
        })
        .collect();
    drop(sender);
    println!("sum {}", receiver.iter().sum::<u64>());
    for sender in senders {
        println!("{:?}", sender.join().unwrap());
    }

    let pair = (Mutex::new(false), Condvar::new());
    let guard = pair.0.lock().unwrap();
    let (guard, waited) = pair.1.wait_timeout(guard, Duration::from_millis(5)).unwrap();
    println!("condition {}, too late {}", *guard, waited.timed_out());
    drop(guard);
    thread::scope(|scope| {
        scope.spawn(|| {
            *pair.0.lock().unwrap() = true;
            pair.1.notify_all();
        });
        let mut guard = pair.0.lock().unwrap();
        while !*guard {
            guard = pair.1.wait(guard).unwrap();
        }
        println!("condition {}", *guard);
    });
    // Its text goes to the standard error output with a number that changes.
    std::panic::set_hook(Box::new(|_| ()));
    println!("a panic stays in its thread: {}", thread::spawn(|| panic!("oh")).join().is_err());
    let _ = std::panic::take_hook();

    let begin = Instant::now();
    thread::scope(|scope| {
        for _ in 0..10 {
            scope.spawn(|| thread::sleep(Duration::from_millis(100)));
        }
    });
    let time = begin.elapsed().as_millis();
    println!("they sleep at the same time: {}", (100..900).contains(&time));
    println!("numbers: {}", thread::spawn(gettid).join().unwrap() != getpid() && gettid() == getpid());
}

fn pipes() {
    let (mut from, mut to) = std::io::pipe().unwrap();
    let data: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
    // One call each, for much more than there is room for.
    let (a, b) = data.split_at(300_001);
    let parts = [a.as_ptr() as usize, a.len(), 8, 0, b.as_ptr() as usize, b.len()];
    let fd = to.as_raw_fd() as usize;
    let writer = thread::spawn(move || {
        const WRITEV: usize = 20;
        let n = call(WRITEV, [fd, parts.as_ptr() as usize, 3, 0, 0, 0]);
        let mut file = std::fs::File::create("data").unwrap();
        file.write_all(&vec![7; 200_000]).unwrap();
        let file = std::fs::File::open("data").unwrap();
        // Can stop when the pipe is full.
        let mut left = 200_000;
        while left > 0 {
            let n = call(SENDFILE, [fd, file.as_raw_fd() as usize, 0, left, 0, 0]);
            assert!(n > 0, "{n}");
            left -= n as usize;
        }
        n
    });
    let mut all = vec![0; data.len()];
    from.read_exact(&mut all).unwrap();
    println!("all arrived: {}", all == data);
    let mut rest = vec![0; 200_000];
    from.read_exact(&mut rest).unwrap();
    println!("and the file: {}", rest.iter().all(|b| *b == 7));
    println!("{:?}", writer.join().unwrap());

    // One thread waits in `poll`, another one in `read`.
    let (mut other, mut to_other) = std::io::pipe().unwrap();
    thread::scope(|scope| {
        scope.spawn(|| {
            let mut wanted = [from.as_raw_fd() as u64 | 1 << 32];
            let n = call(POLL, [wanted.as_mut_ptr() as usize, 1, usize::MAX, 0, 0, 0]);
            println!("poll: {n}, {:x}", wanted[0] >> 48);
            to_other.write_all(b"!").unwrap();
        });
        thread::sleep(Duration::from_millis(5));
        to.write_all(b"?").unwrap();
        let mut byte = [0];
        other.read_exact(&mut byte).unwrap();
        println!("read: {byte:?}");
    });

    closed_meanwhile();

    // Locks belong to open files, so threads can wait for each other.
    let open = || std::fs::File::create("lock").unwrap();
    let (first, second) = (open(), open());
    let lock = |file: &std::fs::File, how: usize| call(FLOCK, [file.as_raw_fd() as usize, how, 0, 0, 0, 0]);
    println!("lock {}", lock(&first, 2));
    println!("again {}", lock(&second, 2 | 4));
    let free = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            println!("lock {}, was free {}", lock(&second, 2), free.load(SeqCst));
        });
        thread::sleep(Duration::from_millis(5));
        free.store(true, SeqCst);
        lock(&first, 8);
    });
}

/// A thread that makes a call which waits, once it does.
fn waits<R: Send + 'static>(call_it: impl FnOnce() -> R + Send + 'static) -> thread::JoinHandle<R> {
    let (send, number) = mpsc::channel();
    let waiting = thread::spawn(move || {
        send.send(call(GETTID, [0; 6])).unwrap();
        call_it()
    });
    let stat = format!("/proc/self/task/{}/stat", number.recv().unwrap());
    while !std::fs::read_to_string(&stat).unwrap().contains(") S ") {
        thread::sleep(Duration::from_millis(1));
    }
    waiting
}

/// What a `read` answers, and the first byte.
fn read<F: AsRawFd>(file: &F) -> impl FnOnce() -> (isize, u8) + use<F> {
    let fd = file.as_raw_fd() as usize;
    move || {
        let mut bytes = [0u8; 8];
        let n = call(READ, [fd, bytes.as_mut_ptr() as usize, 8, 0, 0, 0]);
        (n, bytes[0])
    }
}

/// A call that waits keeps its file when another thread closes it, also when the number is for another file then.
fn closed_meanwhile() {
    let (from, mut to) = std::io::pipe().unwrap();
    let waiting = waits(read(&from));
    drop(from);
    // Somebody still reads it.
    println!("write: {:?}", to.write(b"a").map_err(|e| e.kind()));
    println!("closed meanwhile: {:?}", waiting.join().unwrap());
    println!("write: {:?}", to.write(b"a").map_err(|e| e.kind()));

    let (from, mut to) = std::io::pipe().unwrap();
    let (other, mut to_other) = std::io::pipe().unwrap();
    to_other.write_all(b"b").unwrap();
    let waiting = waits(read(&from));
    call(DUP2, [other.as_raw_fd() as usize, from.as_raw_fd() as usize, 0, 0, 0, 0]);
    to.write_all(b"a").unwrap();
    println!("another file meanwhile: {:?}, then {:?}", waiting.join().unwrap(), read(&from)());

    let (first, mut second) = UnixStream::pair().unwrap();
    let waiting = waits(read(&first));
    drop(first);
    second.write_all(b"c").unwrap();
    println!("a socket: {:?}", waiting.join().unwrap());
    println!("its other end: {}", second.read(&mut [0]).unwrap());

    let name = SocketAddr::from_abstract_name(format!("threads {}", std::process::id())).unwrap();
    let listener = UnixListener::bind_addr(&name).unwrap();
    let fd = listener.as_raw_fd() as usize;
    let waiting = waits(move || call(ACCEPT, [fd, 0, 0, 0, 0, 0]));
    drop(listener);
    println!("connect: {}", UnixStream::connect_addr(&name).is_ok());
    println!("accept: {}", waiting.join().unwrap() > 0);
    println!("connect: {}", UnixStream::connect_addr(&name).is_ok());

    let epoll = call(EPOLL_CREATE1, [0; 6]) as usize;
    let waiting = waits(move || {
        let mut events = [0u32; 3];
        call(EPOLL_WAIT, [epoll, events.as_mut_ptr() as usize, 1, 60, 0, 0])
    });
    call(CLOSE, [epoll, 0, 0, 0, 0, 0]);
    println!("epoll: {}", waiting.join().unwrap());
}

static HANDLED: AtomicUsize = AtomicUsize::new(0);

extern "C" fn handler(_: c_int) {
    HANDLED.store(gettid(), SeqCst);
}

extern "C" fn nothing(_: c_int) {}

/// Send the signal until the thread says that its call is over: it may not have begun yet.
fn disturb(signal: usize, call: impl FnOnce() -> isize + Send + 'static) -> isize {
    let (sender, receiver) = mpsc::channel();
    let ended = std::sync::Arc::new(AtomicBool::new(false));
    let end = ended.clone();
    let thread = thread::spawn(move || {
        sender.send(gettid()).unwrap();
        let result = call();
        end.store(true, SeqCst);
        // Signals that come now end no call of the thread.
        block(0, signal);
        result
    });
    let tid = receiver.recv().unwrap();
    while !ended.load(SeqCst) {
        thread::sleep(Duration::from_millis(2));
        self::call(TGKILL, [getpid(), tid, signal, 0, 0, 0]);
    }
    thread.join().unwrap()
}

fn signals() {
    handle(SIGUSR1, handler, 0);
    handle(SIGUSR2, nothing, SA_RESTART);
    let (from, mut to) = std::io::pipe().unwrap();
    let fd = from.as_raw_fd() as usize;
    static WORD: AtomicU32 = AtomicU32::new(0);
    static BYTE: AtomicU32 = AtomicU32::new(0);
    println!("read {}", disturb(SIGUSR1, move || call(READ, [fd, at(&BYTE), 1, 0, 0, 0])));
    println!("futex {}", disturb(SIGUSR1, || call(FUTEX, [at(&WORD), WAIT, 0, 0, 0, 0])));
    let long = move || {
        let time = [50u64, 0];
        call(FUTEX, [at(&WORD), WAIT, 0, time.as_ptr() as usize, 0, 0])
    };
    println!("futex with time {}", disturb(SIGUSR1, long));
    println!("futex with time {}", disturb(SIGUSR2, long));
    println!(
        "sleep {}",
        disturb(SIGUSR2, || {
            let mut time = [50u64, 0];
            let result = call(NANOSLEEP, [time.as_ptr() as usize, time.as_mut_ptr() as usize, 0, 0, 0, 0]);
            assert!(time[0] < 50);
            result
        })
    );
    // These begin again, and end in another way.
    let (sender, receiver) = mpsc::channel();
    let reader = thread::spawn(move || {
        sender.send(gettid()).unwrap();
        let read = call(READ, [fd, at(&BYTE), 1, 0, 0, 0]);
        (read, call(FUTEX, [at(&WORD), WAIT, 0, 0, 0, 0]))
    });
    let tid = receiver.recv().unwrap();
    let send = |signal| call(TGKILL, [getpid(), tid, signal, 0, 0, 0]);
    for _ in 0..5 {
        thread::sleep(Duration::from_millis(1));
        send(SIGUSR2);
    }
    to.write_all(b"x").unwrap();
    for _ in 0..5 {
        thread::sleep(Duration::from_millis(1));
        send(SIGUSR2);
    }
    while call(FUTEX, [at(&WORD), WAKE, 1, 0, 0, 0]) == 0 {
        thread::yield_now();
    }
    println!("begun again {:?}", reader.join().unwrap());

    thread_signals();
}

/// A thread that does not call the system, and only this one gets the signal.
fn computing() {
    let (sender, receiver) = mpsc::channel();
    HANDLED.store(0, SeqCst);
    let busy = thread::spawn(move || {
        sender.send(gettid()).unwrap();
        while HANDLED.load(SeqCst) == 0 {
            std::hint::spin_loop();
        }
        HANDLED.load(SeqCst) == gettid()
    });
    let tid = receiver.recv().unwrap();
    println!("sent {}", call(TGKILL, [getpid(), tid, SIGUSR1, 0, 0, 0]));
    println!("handled there {}", busy.join().unwrap());

    // Many times, also when the signal comes while the thread changes the memory.
    static ROUND: AtomicUsize = AtomicUsize::new(0);
    static BUSY: AtomicUsize = AtomicUsize::new(0);
    const ROUNDS: usize = 300;
    let busy = thread::spawn(|| {
        BUSY.store(gettid(), SeqCst);
        for round in 1..=ROUNDS {
            HANDLED.store(0, SeqCst);
            ROUND.store(round, SeqCst);
            for _ in 0..round % 4 {
                drop(std::hint::black_box(vec![1u8; 1 << 20]));
            }
            while HANDLED.load(SeqCst) == 0 {
                std::hint::spin_loop();
            }
        }
    });
    for round in 1..=ROUNDS {
        while ROUND.load(SeqCst) != round {
            thread::yield_now();
        }
        call(TGKILL, [getpid(), BUSY.load(SeqCst), SIGUSR1, 0, 0, 0]);
    }
    println!("handled every time {}", busy.join().is_ok());
}

fn thread_signals() {
    // One for the whole program goes to the thread that does not block it.
    HANDLED.store(0, SeqCst);
    let ready = Barrier::new(2);
    block(0, SIGUSR1);
    thread::scope(|scope| {
        let other = scope.spawn(|| {
            block(1, SIGUSR1);
            ready.wait();
            while HANDLED.load(SeqCst) == 0 {
                thread::sleep(Duration::from_millis(1));
            }
            gettid()
        });
        ready.wait();
        println!("kill {}", call(KILL, [getpid(), SIGUSR1, 0, 0, 0, 0]));
        let tid = other.join().unwrap();
        println!("handled by the other {}", HANDLED.load(SeqCst) == tid);
    });
    // New threads have the mask of the one that starts them.
    let wait = || {
        let set = 1u64 << (SIGUSR1 - 1);
        call(SIGTIMEDWAIT, [&raw const set as usize, 0, 0, 8, 0, 0])
    };
    let waiter = thread::spawn(wait);
    call(KILL, [getpid(), SIGUSR1, 0, 0, 0, 0]);
    println!("waited for {}", waiter.join().unwrap());
    block(1, SIGUSR1);

    // Each has its own stack for handlers, and can run out of its own stack. The handler of the
    // standard library sees that; here only that it is there.
    let stacks: Vec<_> = (0..2)
        .map(|_| {
            thread::spawn(|| {
                let mut old = [0u64; 3];
                const SIGALTSTACK: usize = 131;
                call(SIGALTSTACK, [0, old.as_mut_ptr() as usize, 0, 0, 0, 0]);
                old[1]
            })
            .join()
            .unwrap()
        })
        .collect();
    println!("own stacks {stacks:?}");
}

/// `struct robust_list_head`, and one lock with its entry.
#[repr(C)]
struct Robust {
    first: usize,
    distance: usize,
    pending: usize,
    entry: usize,
    lock: AtomicU32,
    /// Only named as the one that was being taken.
    second_entry: usize,
    second: AtomicU32,
    /// Belongs to somebody else.
    third_entry: usize,
    third: AtomicU32,
}

fn robust() {
    let list: &'static mut Robust = Box::leak(Box::new(Robust {
        first: 0,
        distance: 8,
        pending: 0,
        entry: 0,
        lock: AtomicU32::new(0),
        second_entry: 0,
        second: AtomicU32::new(0),
        third_entry: 0,
        third: AtomicU32::new(1),
    }));
    let head = &raw const *list as usize;
    list.first = &raw const list.entry as usize;
    list.entry = &raw const list.third_entry as usize;
    list.third_entry = head;
    list.pending = &raw const list.second_entry as usize;
    let list: &'static Robust = list;
    let owner = thread::spawn(move || {
        // The C library's own list is not used by anybody here.
        show!("set", SET_ROBUST_LIST, head, 24);
        list.lock.store(gettid() as u32 | 1 << 31, SeqCst);
        list.second.store(gettid() as u32, SeqCst);
    });
    let waiter = thread::spawn(|| {
        // One look for both: the owner can end at any time, and wakes only who sleeps then.
        loop {
            let value = list.lock.load(SeqCst);
            if value & 1 << 30 != 0 {
                break;
            }
            call(FUTEX, [at(&list.lock), WAIT, value as usize, 0, 0, 0]);
        }
    });
    owner.join().unwrap();
    waiter.join().unwrap();
    println!("{:x} {:x} {:x}", list.lock.load(SeqCst), list.second.load(SeqCst), list.third.load(SeqCst));
}

/// Children of a program with other threads that run and wait.
fn children(own: &str) {
    // One gets only what its program has a descriptor for, not what a thread still waits with.
    let (from, mut to) = std::io::pipe().unwrap();
    let waiting = waits(read(&from));
    drop(from);
    let mut child = Command::new(own).arg("sleeps").stdin(Stdio::null()).spawn().unwrap();
    to.write_all(b"d").unwrap();
    println!("beside a child: {:?}", waiting.join().unwrap());
    println!("write: {:?}", to.write(b"a").map_err(|e| e.kind()));
    child.wait().unwrap();

    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(SeqCst) {
                std::hint::spin_loop();
            }
        });
        scope.spawn(|| {
            while !stop.load(SeqCst) {
                thread::sleep(Duration::from_millis(1));
            }
        });
        let texts: Vec<_> = (0..4)
            .map(|i| {
                scope.spawn(move || {
                    let mut all = String::new();
                    for n in 0..5 {
                        let mut child = Command::new(own)
                            .args(["echo", &format!("{i}{n}")])
                            .stdin(Stdio::null())
                            .stdout(Stdio::piped())
                            .spawn()
                            .unwrap();
                        child.stdout.take().unwrap().read_to_string(&mut all).unwrap();
                        assert!(child.wait().unwrap().success());
                    }
                    all.split_whitespace().collect::<Vec<_>>().join(" ")
                })
            })
            .collect();
        for text in texts {
            println!("{}", text.join().unwrap());
        }
        // Only the thread that asks goes along, and is the first one there.
        let status = scope.spawn(|| {
            let child = call(FORK, [0; 6]);
            if child == 0 {
                let alone = gettid() == getpid();
                call(EXIT, [40 + usize::from(alone), 0, 0, 0, 0, 0]);
            }
            let mut status = 0u32;
            call(WAIT4, [child as usize, &raw mut status as usize, 0, 0, 0, 0]);
            status
        });
        println!("{:x}", status.join().unwrap());
        stop.store(true, SeqCst);
    });
}

/// Signals to single threads of another program.
fn from_outside(own: &str) {
    let mut child =
        Command::new(own).arg("signalled").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut line = || lines.next().unwrap().unwrap();
    let numbers: Vec<usize> = line().split(' ').map(|n| n.parse().unwrap()).collect();
    let [pid, first, second, third] = numbers[..] else { panic!("{numbers:?}") };
    let send = |thread, signal| call(TGKILL, [pid, thread, signal, 0, 0, 0]);
    println!("there {} {}", send(second, 0), send(pid, 0));
    println!("of another program {}", call(TGKILL, [getpid(), second, 0, 0, 0, 0]));
    println!("bad signal {}", send(second, 65));
    println!("to the second {}", send(second, SIGUSR1));
    println!("{}", line());
    println!("to the third {}", call(TKILL, [third, SIGUSR1, 0, 0, 0, 0]));
    println!("{}", line());
    // They end after that.
    for ended in [second, third] {
        while send(ended, 0) == 0 {
            thread::sleep(Duration::from_millis(1));
        }
        println!("ended {} {}", send(ended, SIGUSR1), call(TKILL, [ended, 0, 0, 0, 0, 0]));
    }
    println!("to the program's {}", send(pid, SIGUSR1));
    println!("{}", line());
    println!("to all {} {}", send(first, SIGKILL), child.wait().unwrap());
}

/// The numbers of the threads in `signalled`, and whether each has got a signal.
static THREADS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
static SIGNALS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];

extern "C" fn who(_: c_int) {
    let own = THREADS.iter().position(|number| number.load(SeqCst) as usize == gettid());
    // No thread is printing when this comes.
    println!("thread {own:?}");
    SIGNALS[own.unwrap()].store(1, SeqCst);
}

/// The other side: threads that end when a signal has come to them.
fn signalled() {
    handle(SIGUSR1, who, 0);
    let ready: &'static Barrier = Box::leak(Box::new(Barrier::new(4)));
    let run = |i: usize| {
        THREADS[i].store(gettid() as u32, SeqCst);
        ready.wait();
        while SIGNALS[i].load(SeqCst) == 0 {
            call(FUTEX, [at(&SIGNALS[i]), WAIT, 0, 0, 0, 0]);
        }
    };
    for i in 1..4 {
        thread::spawn(move || run(i));
    }
    THREADS[0].store(gettid() as u32, SeqCst);
    ready.wait();
    let numbers = [0, 1, 2, 3].map(|i| THREADS[i].load(SeqCst).to_string());
    println!("{}", numbers.join(" "));
    loop {
        call(FUTEX, [at(&SIGNALS[0]), WAIT, SIGNALS[0].load(SeqCst) as usize, 0, 0, 0]);
    }
}

/// Threads that go on for ever, each in another way.
fn company() {
    static WORD: AtomicU32 = AtomicU32::new(0);
    let ready: &'static Barrier = Box::leak(Box::new(Barrier::new(4)));
    let ways: [fn(); 3] = [
        || (),
        || loop {
            call(FUTEX, [at(&WORD), WAIT, 0, 0, 0, 0]);
        },
        || loop {
            thread::sleep(Duration::from_millis(1));
        },
    ];
    for way in ways {
        thread::spawn(move || {
            ready.wait();
            way();
            loop {
                std::hint::spin_loop();
            }
        });
    }
    ready.wait();
}

fn waiting() {
    answers();
    queues();
    library();
    pipes();
    signals();
    robust();
}

/// As many threads as Toren allows, many times: each has to find the room that another one left.
fn again() {
    static TOTAL: AtomicUsize = AtomicUsize::new(0);
    for _ in 0..50 {
        let add = || {
            thread::yield_now();
            TOTAL.fetch_add(1, SeqCst);
        };
        // Joined one by one: a scope is over before its threads have ended.
        let threads: Vec<_> = (0..15).map(|_| thread::spawn(add)).collect();
        threads.into_iter().for_each(|thread| thread.join().unwrap());
    }
    println!("threads {}", TOTAL.load(SeqCst));
    // A new thread starts with the floating point settings of the one that made it, and changes only
    // its own: round down, then up.
    let set = |value: u32| {
        // SAFETY: the way to round is changed back before anything counts on it.
        unsafe { std::arch::asm!("ldmxcsr [{}]", in(reg) &value) };
    };
    let get = || {
        let mut value = 0u32;
        // SAFETY: room for the value.
        unsafe { std::arch::asm!("stmxcsr [{}]", in(reg) &mut value) };
        value & 0x6000
    };
    set(0x3F80);
    let other = thread::spawn(move || {
        let first = get();
        set(0x5F80);
        thread::yield_now();
        (first, get())
    });
    println!("rounding {:x?} {:x}", other.join().unwrap(), get());
    set(0x1F80);
    // The values in the registers are each thread's own too.
    let sums: Vec<_> = (1..=4u32)
        .map(|i| {
            thread::spawn(move || {
                let mut sum = 0.0;
                for n in 0..200_000u32 {
                    sum += f64::from(n % 7) / f64::from(i);
                    if n % 1000 == 0 {
                        thread::yield_now();
                    }
                }
                sum
            })
        })
        .collect();
    for sum in sums {
        println!("sum {}", sum.join().unwrap());
    }
}

/// More threads at once than most programs have, all waiting for the same thing. When the system gives no more,
/// the program hears it and goes on, and it can start new ones when the old ones are gone.
fn many() {
    for _ in 0..2 {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let sum = Arc::new(AtomicUsize::new(0));
        let mut threads = Vec::new();
        for i in 1..=200 {
            let (gate, sum) = (gate.clone(), sum.clone());
            let work = move || {
                let open = gate.1.wait_while(gate.0.lock().unwrap(), |open| !*open).unwrap();
                drop(open);
                sum.fetch_add(i, SeqCst);
            };
            match thread::Builder::new().stack_size(64 << 10).spawn(work) {
                Ok(thread) => threads.push(thread),
                Err(_) => break,
            }
        }
        let started = threads.len();
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
        threads.into_iter().for_each(|thread| thread.join().unwrap());
        println!("many threads: {} {}", started >= 120, sum.load(SeqCst) == started * (started + 1) / 2);
    }
}

/// What programs read about their threads. Browsers count them by the links of the folder.
fn in_proc() {
    use std::os::unix::fs::MetadataExt;
    let task = Path::new("/proc/self/task");
    let links = || std::fs::metadata(task).unwrap().nlink();
    let numbers = || -> Vec<i64> {
        let folders = std::fs::read_dir(task).unwrap();
        let mut numbers: Vec<_> = folders.map(|f| f.unwrap().file_name().into_string().unwrap().parse().unwrap()).collect();
        numbers.sort_unstable();
        numbers
    };
    let text = |of: i64, file: &str| std::fs::read_to_string(task.join(of.to_string()).join(file)).unwrap();
    let first = i64::from(std::process::id());
    println!("{} links, {} alone", links(), numbers() == [first]);
    let barrier = Barrier::new(2);
    let mut other = 0;
    thread::scope(|scope| {
        let (send, number) = std::sync::mpsc::channel();
        let barrier = &barrier;
        let named = thread::Builder::new().name("a helper".into());
        named
            .spawn_scoped(scope, move || {
                send.send(call(GETTID, [0; 6]) as i64).unwrap();
                barrier.wait();
            })
            .unwrap();
        other = number.recv().unwrap();
        println!("{} links, {} two", links(), numbers() == [first, other]);
        print!("{}", text(other, "comm"));
        println!("{}", text(other, "stat").starts_with(&format!("{other} (a helper) ")));
        let status = text(other, "status");
        println!("{} {}", status.contains(&format!("\nTgid:\t{first}\nNgid:\t0\nPid:\t{other}\n")), status.contains("\nThreads:\t2\n"));
        println!("{}", text(first, "comm") == std::fs::read_to_string("/proc/self/comm").unwrap());
        barrier.wait();
    });
    // It may take a moment to end.
    while links() != 3 {
        thread::yield_now();
    }
    for missing in [other.to_string(), format!("{other}/comm"), "0".into(), "x".into(), format!("0{first}")] {
        println!("{:?}", std::fs::metadata(task.join(missing)).unwrap_err().kind());
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        None => {
            in_proc();
            waiting();
            handle(SIGUSR1, handler, 0);
            computing();
            children(&args[0]);
            from_outside(&args[0]);
            many();
            static ONCE: OnceLock<usize> = OnceLock::new();
            println!("{}", ONCE.get_or_init(|| 3));
        }
        // What Toren can do: no children.
        Some("alone") => {
            in_proc();
            waiting();
            handle(SIGUSR1, handler, 0);
            computing();
            again();
            many();
        }
        Some("signalled") => signalled(),
        Some("echo") => println!("{}", args[2]),
        Some("sleeps") => thread::sleep(Duration::from_millis(100)),
        // The program goes on without its first thread, and ends with the last one.
        Some("first-ends") => {
            thread::spawn(|| {
                thread::sleep(Duration::from_millis(20));
                println!("still here");
                call(EXIT, [5, 0, 0, 0, 0, 0]);
            });
            call(EXIT, [6, 0, 0, 0, 0, 0]);
        }
        Some("exit") => {
            company();
            thread::spawn(|| call(EXIT_GROUP, [7, 0, 0, 0, 0, 0])).join().unwrap();
        }
        Some("main-returns") => company(),
        Some("crash") => {
            company();
            // SAFETY: it is not, that is the point.
            thread::spawn(|| unsafe { std::ptr::null_mut::<u32>().write_volatile(1) }).join().unwrap();
        }
        Some("overflow") => {
            fn deep(n: u64) -> u64 {
                let big = std::hint::black_box([n; 100]);
                if n == 0 { 0 } else { deep(n - 1) + big[(n % 100) as usize] }
            }
            // The library's message names the number of the thread. It ends the program with SIGABRT.
            call(CLOSE, [2, 0, 0, 0, 0, 0]);
            let _ = thread::Builder::new().name("deep".into()).spawn(|| deep(u64::MAX)).unwrap().join();
        }
        Some("exec") | Some("exec-first") => {
            company();
            let own = std::ffi::CString::new(args[0].as_str()).unwrap();
            let run = move || {
                let pid = std::ffi::CString::new(getpid().to_string()).unwrap();
                let argv = [own.as_ptr(), c"after-exec".as_ptr(), pid.as_ptr(), std::ptr::null()];
                let env = [std::ptr::null::<u8>()];
                call(EXECVE, [own.as_ptr() as usize, argv.as_ptr() as usize, env.as_ptr() as usize, 0, 0, 0]);
            };
            if args[1] == "exec" {
                thread::spawn(run).join().unwrap();
            } else {
                run();
            }
        }
        Some("after-exec") => {
            println!("the same number {}", args[2] == getpid().to_string());
            println!("the first thread {}", gettid() == getpid());
            println!("a new one {}", thread::spawn(|| gettid() != getpid()).join().unwrap());
        }
        Some(other) => panic!("{other}"),
    }
}
