// SPDX-License-Identifier: MIT OR Apache-2.0
//! `unlock`: asks for the password or the recovery key of an encrypted TFS pool at boot, on the
//! text console, before the shell or the desktop starts (docs/TFS.md, "Key slots"; 0.6
//! roadmap). The kernel starts it with `console` (READ, WRITE) and `tfs-unlock` (SEND to
//! `tfs-server`'s unlock endpoint) and waits until it ends. It asks `POOL_STATE` first and ends
//! at once when there is nothing to unlock.
//!
//! The secret goes to `tfs-server` in one `UNLOCK` request and is wiped here right after; this
//! program never stores it and never sees a key.
//!
//! In a start with the desktop it has the screen too (`display`) and draws the boot picture (`picture`): the logo, a bar with
//! what the kernel is doing (`boot-steps`), and the same question in a box. Everything that it asks and answers still goes to
//! the console as well, which Esc shows instead of the picture, and there it can be typed just as well. Exit codes: 0 unlocked or nothing to unlock,
//! 2 the person chose to continue without the files (Ctrl+C), 1 an error; with the picture 0, or 3 if the text is shown.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg_attr(not(target_os = "none"), allow(dead_code))] // only the host tests use it there
mod entry;
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod scene;
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod texts;

#[cfg(target_os = "none")]
#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // shared with the file service
mod protocol;

#[cfg(target_os = "none")]
mod picture;

#[cfg(target_os = "none")]
mod target {
    use crate::entry::{Action, Entry, Mode};
    use crate::protocol::{
        self, ERR_UNLOCK_COST, ERR_WRONG_SECRET, FAILURE, POOL_STATE, SECRET_PASSWORD,
        SECRET_RECOVERY, STATE_LOCKED, UNLOCK, error_text,
    };
    use libtoren::{
        Deadline, Endpoint, Handle, Message, Notification, clock_get, console_bind, console_read,
        console_write,
        startup::Startup,
        wire::{HEADER_SIZE, MAX_MESSAGE},
    };
    use zeroize::Zeroize;

    libtoren::entry_on_stack!(stack, enter);

    /// In the window for the program's own mappings, apart from the picture's (`picture.rs`).
    const STACK_AT: u64 = 0;
    const STACK_BYTES: u64 = 64 * 1024;

    /// The kernel's first stack has 16 KiB, which the requests and the picture would nearly fill. The page below this one is
    /// not mapped.
    extern "C" fn stack() -> u64 {
        let stack = libtoren::window(STACK_AT);
        // SAFETY: nothing else in this program uses this place in the window.
        if unsafe { libtoren::mem_map(stack, STACK_BYTES, 1) }.is_err() {
            let _ = libtoren::debug_write("unlock: FAIL no memory for the stack\n");
            libtoren::exit(1);
        }
        stack + STACK_BYTES
    }

    extern "C" fn enter(block: *const u8) -> ! {
        // SAFETY: the entry kept the kernel's pointer to the startup block.
        unsafe { libtoren::enter(block, run) }
    }

    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
        libtoren::panic_exit(info)
    }

    /// `tfs` is an `alloc` crate, but nothing this program uses from it allocates
    /// (`tfs::words::parse_recovery_words` works on fixed arrays). The allocator refuses
    /// everything, so an allocation would stop the program instead of growing a heap.
    struct NoHeap;

    // SAFETY: `alloc` never returns memory, so no block can be misused; `dealloc` is never
    // called with a pointer this allocator gave.
    unsafe impl core::alloc::GlobalAlloc for NoHeap {
        unsafe fn alloc(&self, _: core::alloc::Layout) -> *mut u8 {
            core::ptr::null_mut()
        }
        unsafe fn dealloc(&self, _: *mut u8, _: core::alloc::Layout) {}
    }

    #[global_allocator]
    static HEAP: NoHeap = NoHeap;

    /// The notification bit for console keys.
    pub const KEYS: u64 = 1;
    /// Argon2id below TFS's floor (64 MiB) cannot open a password slot.
    const ARGON2_FLOOR_KIB: u32 = 64 * 1024;
    /// How long one `UNLOCK` may take: Argon2id with 1 GiB takes seconds on real hardware and
    /// much longer in an emulator.
    const UNLOCK_TIMEOUT_NS: u64 = 600_000_000_000;

    pub struct Console(pub Handle);

    impl Console {
        pub fn say(&self, text: &str) {
            let _ = console_write(self.0, text);
        }
    }

    fn run(start: Startup<'_>) -> u32 {
        if start.capability("display").is_some() {
            return crate::picture::run(&start);
        }
        let (Some(console), Some(tfs)) =
            (start.capability("console"), start.capability("tfs-unlock"))
        else {
            let _ = libtoren::debug_write("unlock: FAIL missing console or tfs-unlock\n");
            return 1;
        };
        let mut login = match Login::new(Endpoint(tfs)) {
            Ok(Some(login)) => login,
            Ok(None) => return 0,
            Err(()) => return 1,
        };
        let Ok(wake) = Notification::create() else {
            return 1;
        };
        let notify = Notification(wake.handle());
        if console_bind(console, Some((notify, KEYS))).is_err() {
            return 1;
        }
        let out = Console(console);
        login.begin(&out);
        loop {
            let mut keys = [0u32; 32];
            let n = match console_read(console, &mut keys) {
                Ok(0) => {
                    let _ = notify.wait(Deadline::Never);
                    continue;
                }
                Ok(n) => n,
                Err(_) => return 1,
            };
            for &k in &keys[..n] {
                match login.key(k, &out, &mut |_| {}) {
                    Answer::Asking => {}
                    Answer::Unlocked => return 0,
                    Answer::Skipped => return 2,
                }
            }
            keys.zeroize();
        }
    }

    /// What a key led to.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Answer {
        Asking,
        Unlocked,
        /// Ctrl+C: on without the files.
        Skipped,
    }

    /// Why the last try failed.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Refusal {
        Wrong,
        LittleMemory,
        Count(usize),
        /// The word's place, from 1.
        Unknown(usize),
        NotAKey,
        Failed(u32),
    }

    /// The question for the password or the recovery key, with its text on the console.
    pub struct Login {
        tfs: Endpoint,
        budget: u32,
        pub entry: Entry,
        pub refusal: Option<Refusal>,
        buf: [u8; MAX_MESSAGE],
    }

    impl Login {
        /// `None` when there is nothing to unlock.
        pub fn new(tfs: Endpoint) -> Result<Option<Self>, ()> {
            let mut buf = [0u8; MAX_MESSAGE];
            let (state, budget) = match call(tfs, &mut buf, POOL_STATE, &[], 10_000_000_000) {
                Ok(r) if r.len() == 5 => (r[0], u32::from_le_bytes([r[1], r[2], r[3], r[4]])),
                _ => {
                    let _ = libtoren::debug_write("unlock: FAIL the file service did not answer\n");
                    return Err(());
                }
            };
            Ok((state == STATE_LOCKED).then(|| Self {
                tfs,
                budget,
                entry: Entry::new(),
                refusal: (budget < ARGON2_FLOOR_KIB).then_some(Refusal::LittleMemory),
                buf,
            }))
        }

        pub fn begin(&self, out: &Console) {
            out.say("\n");
            header(out, self.budget);
            prompt(out, self.entry.mode());
        }

        /// `checking` is called before a try, which can take seconds.
        pub fn key(&mut self, k: u32, out: &Console, checking: &mut dyn FnMut(&Entry)) -> Answer {
            let words_typed =
                self.entry.mode() == Mode::Recovery && !self.entry.text().is_empty();
            let action = self.entry.key(k);
            if words_typed && matches!(action, Action::Switched(_) | Action::Skip) {
                // As after a try: the echoed words go from the text, also while the picture hides it.
                out.say("\x1b[2J");
                header(out, self.budget);
            }
            if !matches!(action, Action::None) {
                self.refusal = None;
            }
            match action {
                Action::None => {}
                Action::Added(c) => match self.entry.mode() {
                    Mode::Password => out.say("*"),
                    Mode::Recovery => {
                        let mut b = [0u8; 4];
                        out.say(c.encode_utf8(&mut b));
                    }
                },
                Action::Removed => out.say("\x08 \x08"),
                Action::Switched(mode) => {
                    out.say("\n");
                    prompt(out, mode);
                }
                Action::Skip => {
                    self.entry.clear();
                    out.say("\n\x1b[33mContinuing without your files: they stay locked until the next start.\x1b[0m\n");
                    return Answer::Skipped;
                }
                Action::Submit => {
                    out.say("\n");
                    checking(&self.entry);
                    let words_shown = self.entry.mode() == Mode::Recovery;
                    let result = try_unlock(self.tfs, &mut self.buf, &mut self.entry, out);
                    if words_shown {
                        // The words were echoed: take them off the screen, whatever the
                        // result (the reason for a failure is said again below).
                        out.say("\x1b[2J");
                        header(out, self.budget);
                        if result.is_err() {
                            out.say("\x1b[91mThe recovery key did not unlock the disk.\x1b[0m\n");
                        }
                    }
                    self.refusal = result.err();
                    if result.is_ok() {
                        out.say("\x1b[92mUnlocked.\x1b[0m\n");
                        return Answer::Unlocked;
                    }
                    prompt(out, self.entry.mode());
                }
            }
            Answer::Asking
        }
    }

    fn header(out: &Console, budget: u32) {
        out.say("\x1b[97mThis computer's disk is encrypted.\x1b[0m\n");
        if budget < ARGON2_FLOOR_KIB {
            out.say(
                "\x1b[33mThis computer has too little free memory to check a password: \
                 use the recovery key (Tab).\x1b[0m\n",
            );
        }
        out.say("\x1b[2mTab: switch between password and recovery key. Ctrl+C: continue without your files.\x1b[0m\n");
    }

    fn prompt(out: &Console, mode: Mode) {
        out.say(match mode {
            Mode::Password => "Password: ",
            Mode::Recovery => "Recovery key (24 words, the first 4 letters of each are enough):\n",
        });
    }

    /// Send what was typed; say why it failed. The entry and the request buffer are wiped
    /// whatever happens.
    fn try_unlock(
        tfs: Endpoint,
        buf: &mut [u8; MAX_MESSAGE],
        entry: &mut Entry,
        out: &Console,
    ) -> Result<(), Refusal> {
        let refused = |code| match code {
            ERR_WRONG_SECRET => Refusal::Wrong,
            ERR_UNLOCK_COST => Refusal::LittleMemory,
            code => Refusal::Failed(code),
        };
        let result = match entry.mode() {
            Mode::Password => {
                out.say("Checking the password...\n");
                let parts = [&[SECRET_PASSWORD][..], entry.text()];
                call(tfs, buf, UNLOCK, &parts, UNLOCK_TIMEOUT_NS)
                    .map(drop)
                    .map_err(refused)
            }
            Mode::Recovery => {
                let words = core::str::from_utf8(entry.text()).unwrap_or("");
                match tfs::words::parse_recovery_words(words) {
                    Ok(mut key) => {
                        let parts = [&[SECRET_RECOVERY][..], &key];
                        let r = call(tfs, buf, UNLOCK, &parts, UNLOCK_TIMEOUT_NS)
                            .map(drop)
                            .map_err(refused);
                        key.zeroize();
                        r
                    }
                    Err(tfs::words::WordsError::WrongCount { count }) => Err(Refusal::Count(count)),
                    Err(tfs::words::WordsError::UnknownWord { index }) => {
                        Err(Refusal::Unknown(index + 1))
                    }
                    Err(_) => Err(Refusal::NotAKey),
                }
            }
        };
        entry.clear();
        buf.zeroize();
        let mut line = [0u8; 64];
        match result {
            Ok(()) => {}
            Err(Refusal::Wrong) => out.say("\x1b[91mWrong password or recovery key.\x1b[0m\n"),
            Err(Refusal::LittleMemory) => out.say("\x1b[91mThis computer cannot check this password now (too little free memory): use the recovery key (Tab).\x1b[0m\n"),
            Err(Refusal::Count(count)) => out.say(count_text(count, &mut line)),
            Err(Refusal::Unknown(place)) => out.say(unknown_text(place, &mut line)),
            Err(Refusal::NotAKey) => out.say("\x1b[91mThese words are not a recovery key (a word is wrong or two are swapped).\x1b[0m\n"),
            Err(Refusal::Failed(code)) => {
                out.say("\x1b[91mUnlocking failed: ");
                out.say(error_text(code));
                out.say("\x1b[0m\n");
            }
        }
        result
    }

    fn count_text(count: usize, line: &mut [u8; 64]) -> &str {
        format_into(
            line,
            format_args!("\x1b[91mThat was {count} words; the recovery key has 24.\x1b[0m\n"),
        )
    }

    fn unknown_text(place: usize, line: &mut [u8; 64]) -> &str {
        format_into(
            line,
            format_args!("\x1b[91mWord {place} is not in the word list.\x1b[0m\n"),
        )
    }

    pub fn format_into<'a, const N: usize>(
        line: &'a mut [u8; N],
        args: core::fmt::Arguments<'_>,
    ) -> &'a str {
        struct W<'b>(&'b mut [u8], usize);
        impl core::fmt::Write for W<'_> {
            fn write_str(&mut self, s: &str) -> core::fmt::Result {
                let end = self.1 + s.len();
                self.0
                    .get_mut(self.1..end)
                    .ok_or(core::fmt::Error)?
                    .copy_from_slice(s.as_bytes());
                self.1 = end;
                Ok(())
            }
        }
        let mut w = W(line, 0);
        let len = match core::fmt::write(&mut w, args) {
            Ok(()) => w.1,
            Err(_) => 0,
        };
        core::str::from_utf8(&line[..len]).unwrap_or("")
    }

    /// One request; `Err(code)` for a `FAILURE` reply, `Err(protocol::ERR_INTERNAL)` when the
    /// call itself failed. The reply payload is returned.
    fn call<'b>(
        ep: Endpoint,
        buf: &'b mut [u8; MAX_MESSAGE],
        op: u32,
        parts: &[&[u8]],
        timeout_ns: u64,
    ) -> Result<&'b [u8], u32> {
        let ipc = protocol::ERR_INTERNAL;
        let len: usize = parts.iter().map(|p| p.len()).sum();
        let size = protocol::encode(buf, op, len).map_err(|_| protocol::ERR_MALFORMED)?;
        let mut at = HEADER_SIZE;
        for p in parts {
            buf[at..at + p.len()].copy_from_slice(p);
            at += p.len();
        }
        let deadline = clock_get()
            .map_err(|_| ipc)?
            .saturating_add(timeout_ns)
            .min(u64::MAX - 1);
        let reply_len = {
            let mut message = Message::new(buf).map_err(|_| ipc)?;
            message.set_len(size).map_err(|_| ipc)?;
            ep.call(&mut message, Deadline::At(deadline))
                .map_err(|_| ipc)?;
            if message.caps().next().is_some() {
                return Err(ipc);
            }
            message.bytes().len()
        };
        let packet = protocol::decode(&buf[..reply_len]).map_err(|_| ipc)?;
        let payload_len = packet.payload.len();
        if packet.op == FAILURE {
            let code = packet.payload.get(..4).ok_or(ipc)?;
            return Err(u32::from_le_bytes([code[0], code[1], code[2], code[3]]));
        }
        if packet.op != op {
            return Err(ipc);
        }
        Ok(&buf[HEADER_SIZE..HEADER_SIZE + payload_len])
    }
}
