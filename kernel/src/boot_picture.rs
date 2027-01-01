// SPDX-License-Identifier: MIT OR Apache-2.0

//! The picture on the screen while Toren starts with the desktop: the logo, how far the start has come, and the question for
//! the disk's password. The kernel draws none of it. The boot module `unlock` does (user/unlock/src/picture.rs), and the
//! kernel only keeps its own text off the screen, tells the program which step begins, and moves the keys to it.
//!
//! The text is kept (`console`), and Esc shows it, with Page Up and Page Down as always. It comes by itself when the picture's
//! program ends unasked, when a step takes very long, when the desktop does not start, and at a panic. `boot-text` on the
//! boot line leaves the picture out.
//!
//! The program runs twice. The first time there is no file service yet, so it only shows the bar. The second time it has the
//! way to unlock the disk as well, and it stays until the desktop takes the screen. Both draw the same picture, and the
//! screen keeps its pixels in between.

use crate::cap::{Object, flags, rights};
use crate::ipc::Notification;
use crate::mm::tryarc::TryArc;
use crate::process::{ExitStatus, Process};
use crate::programs::{DISPLAY_CAP, Grant, Target, find_any, start_module_with_boot_modules};
use crate::sync::Mutex;
use crate::terminal::{self, Terminal};
use crate::{console, display, println};
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};

/// What begins. The numbers are the program's (`texts::STEPS`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Kernel = 0,
    Input = 1,
    Disk = 2,
    Network = 3,
    Guests = 4,
    Desktop = 5,
}

/// In `boot-steps`, for the program: step 0 is bit 8. The keys have bit 0 (the program binds its console to it).
const FIRST_STEP: u32 = 8;
const SHOWN: u64 = 1 << 1;
const END: u64 = 1 << 2;
/// In `boot-asks`, from the program.
const ANSWERED: u64 = 1 << 0;
const SHOW_TEXT: u64 = 1 << 1;
const HIDE_TEXT: u64 = 1 << 2;
/// The program's exit code when it ends while the text is shown.
const TEXT_SHOWN: u32 = 3;
/// How long the program may take to end when it is told to.
const END_MS: u64 = 3_000;

static WANTED: AtomicBool = AtomicBool::new(false);
static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

#[derive(Clone)]
struct Running {
    program: Arc<Process>,
    steps: TryArc<Notification>,
    state: Arc<State>,
}

/// What the thread that serves the program has seen.
#[derive(Default)]
struct State {
    /// The disk is unlocked, or stays locked because the person wants that, or there is nothing to unlock.
    answered: AtomicBool,
    /// The program has ended and the thread touches neither the console nor the keys any more.
    over: AtomicBool,
}

/// Before the console draws anything.
pub fn want() {
    WANTED.store(true, Ordering::Relaxed);
}

/// Keep the text off the screen from the first line on.
pub fn hide_text() {
    if WANTED.load(Ordering::Relaxed) {
        console::pause();
    }
}

/// Programs can run: show the picture.
pub fn begin() {
    if WANTED.load(Ordering::Relaxed) {
        start(Step::Kernel, None, false);
    }
}

pub fn step(step: Step) {
    if let Some(running) = &*RUNNING.lock() {
        running.steps.raise(1 << (FIRST_STEP + step as u32));
    }
}

fn start(step: Step, unlock: Option<Grant>, text: bool) -> bool {
    let running = try_start(step, unlock, text);
    if running.is_none() {
        // Nobody has the screen: the text, as without a picture.
        WANTED.store(false, Ordering::Relaxed);
        println!("Boot: no boot picture");
        console::resume();
    }
    let started = running.is_some();
    *RUNNING.lock() = running;
    started
}

fn try_start(step: Step, unlock: Option<Grant>, text: bool) -> Option<Running> {
    let Target::Module(module) = find_any(crate::user_shell::UNLOCK)?;
    let keys = Terminal::create()?;
    let (steps, asks) = (Notification::create()?, Notification::create()?);
    let args = alloc::format!(
        "lang={} keymap={} step={} text={}",
        crate::user_shell::lang(), crate::arch::keymap().code(), step as u32, u8::from(text)
    );
    let state = Arc::new(State::default());
    let claim = display::claim_picture().ok()?;
    let started = claim.table.object(claim.screen, 0).ok().and_then(|screen| {
        let mut grants = alloc::vec::Vec::new();
        grants.try_reserve_exact(5).ok()?;
        grants.extend([
            Grant { name: DISPLAY_CAP, object: screen, rights: display::GRANT_RIGHTS, under: Some((claim.table, claim.screen)), flags: 0 },
            Grant { name: "console", object: Object::Console(keys.clone()), rights: rights::READ | rights::WRITE, under: None, flags: flags::TRANSFERABLE },
            Grant { name: "boot-steps", object: Object::Notification(steps.clone()), rights: rights::SEND | rights::RECEIVE, under: None, flags: 0 },
            Grant { name: "boot-asks", object: Object::Notification(asks.clone()), rights: rights::SEND, under: None, flags: 0 },
        ]);
        grants.extend(unlock);
        start_module_with_boot_modules(module, &args, &grants, &[]).ok()
    });
    let Some(program) = started else {
        display::abandon();
        return None;
    };
    let running = Running { program: program.clone(), steps: steps.clone(), state: state.clone() };
    if crate::sched::spawn("boot-picture", move || serve(&program, &keys, &steps, &asks, &state)).is_err() {
        running.program.kill();
        running.program.wait_for_exit();
        return None;
    }
    Some(running)
}

/// Move the keys to the program and do what it asks, until it has ended.
fn serve(program: &Process, keys: &Terminal, steps: &Notification, asks: &Notification, state: &State) {
    while program.status().is_none() {
        let asked = asks.take_bits();
        if asked & SHOW_TEXT != 0 {
            console::resume();
        }
        if asked & HIDE_TEXT != 0 {
            console::pause();
            steps.raise(SHOWN);
        }
        if asked & ANSWERED != 0 {
            state.answered.store(true, Ordering::Release);
        }
        while let Some(key) = crate::input::poll_console() {
            if let Some(key) = terminal::encode(key) {
                keys.push(key);
            }
        }
        crate::input::wait();
    }
    keys.unbind();
    program.wait_for_exit();
    state.over.store(true, Ordering::Release);
}

/// End the program and leave its picture on the screen. Whether it showed the text.
fn end() -> bool {
    let Some(running) = RUNNING.lock().take() else { return false };
    display::keep_picture(running.program.id);
    running.steps.raise(END);
    let started = crate::time::uptime_ms();
    while !running.state.over.load(Ordering::Acquire) {
        if crate::time::uptime_ms().saturating_sub(started) > END_MS {
            running.program.kill();
        }
        crate::sched::sleep_ms(1);
    }
    running.program.status() == Some(ExitStatus::Exited(TEXT_SHOWN))
}

/// The file service runs: ask for the password or the recovery key if the disk is locked, in the picture or else on the
/// console, and wait for the answer.
pub fn unlock_disk() {
    if !WANTED.load(Ordering::Relaxed) {
        return crate::user_shell::unlock_disk();
    }
    // An installer's start asks nothing about the disk that it finds.
    if crate::fs::install_boot() {
        return;
    }
    let Ok(grant) = crate::fs::unlock_grant() else { return };
    let text = end();
    if start(Step::Disk, Some(grant), text) {
        let state = RUNNING.lock().as_ref().map(|r| r.state.clone());
        while let Some(state) = &state {
            if state.answered.load(Ordering::Acquire) {
                return;
            }
            if state.over.load(Ordering::Acquire) {
                break;
            }
            crate::sched::sleep_ms(5);
        }
        let ended = RUNNING.lock().take();
        drop(ended);
        // Its last wish may have been the picture, which nobody draws now.
        console::resume();
        println!("Boot: the boot picture ended before the disk was unlocked");
    }
    crate::user_shell::unlock_disk();
}

/// The desktop takes the screen now.
pub fn finish() {
    step(Step::Desktop);
    end();
}

/// After the start of the desktop: if it has not taken the screen, the text says why.
pub fn show_text_without_desktop() {
    if WANTED.load(Ordering::Relaxed) && display::holder() == 0 {
        console::resume();
    }
}
