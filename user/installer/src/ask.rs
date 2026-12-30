// SPDX-License-Identifier: MIT OR Apache-2.0
//! The installer's questions on the console (docs/INSTALLER.md, "Encryption"): encrypted or
//! not, then for an encrypted disk show the recovery key, have some of its words typed back,
//! choose the password. Each step is its own
//! function and returns what it learned, so the order and the wording can change without
//! touching the disk writing (`write_all`) or the cryptography (`tfs`). The rules (which words,
//! what counts as weak) are in `secrets.rs`, where the host tests run them.

use crate::secrets::{
    self, CONFIRM_WORDS, Edit, Line, PasswordCheck, STRONG_CHARS, SUGGESTED_WORDS,
};
use alloc::vec::Vec;
use libtoren::{Deadline, Handle, Notification, console_bind, console_read, console_write};
use tfs::crypto::Entropy;
use zeroize::{Zeroize, Zeroizing};

/// The notification bit for console keys.
const KEYS: u64 = 1;

/// Why the questions ended without secrets.
pub enum Stop {
    /// Ctrl+C: the person changed their mind. Nothing was written.
    Cancelled,
    /// Something failed (the reason is for the screen).
    Failed(&'static str),
}

/// What the person chose: the recovery key and the password, wiped when dropped.
pub struct Secrets {
    pub recovery: Zeroizing<[u8; 32]>,
    pub password: Zeroizing<Vec<u8>>,
}

/// The console the kernel lent for the installer's run (the shell's, while it waits).
pub struct Console {
    handle: Handle,
    notify: Notification,
}

impl Console {
    pub fn open(handle: Handle) -> Result<Self, Stop> {
        let wake = Notification::create().map_err(|_| Stop::Failed("no notification"))?;
        let notify = Notification(wake.handle());
        // The kernel puts the shell's binding back when the installer has ended.
        console_bind(handle, Some((notify, KEYS)))
            .map_err(|_| Stop::Failed("the console cannot be read"))?;
        Ok(Self { handle, notify })
    }

    pub fn say(&self, text: &str) {
        let _ = console_write(self.handle, text);
    }

    /// Read one line into `line`, echoing characters as typed (`Some`: this character for each,
    /// `None`: the characters themselves). Ctrl+C cancels.
    pub fn read_line(&self, line: &mut Line, mask: Option<&str>) -> Result<(), Stop> {
        line.clear();
        loop {
            let mut keys = [0u32; 32];
            let n = match console_read(self.handle, &mut keys) {
                Ok(0) => {
                    let _ = self.notify.wait(Deadline::Never);
                    continue;
                }
                Ok(n) => n,
                Err(_) => return Err(Stop::Failed("the console cannot be read")),
            };
            let mut result = None;
            for &k in &keys[..n] {
                match line.key(k) {
                    Edit::None => {}
                    Edit::Added(c) => {
                        let mut b = [0u8; 4];
                        self.say(mask.unwrap_or_else(|| c.encode_utf8(&mut b)));
                        b.zeroize();
                    }
                    Edit::Removed => self.say("\x08 \x08"),
                    Edit::Done => {
                        self.say("\n");
                        result = Some(Ok(()));
                        break;
                    }
                    Edit::Cancel => {
                        self.say("\n");
                        line.clear();
                        result = Some(Err(Stop::Cancelled));
                        break;
                    }
                }
            }
            // Keys after Enter belong to the next question and are dropped: a person types
            // one answer at a time.
            keys.zeroize();
            if let Some(r) = result {
                return r;
            }
        }
    }

    fn clear_screen(&self) {
        self.say("\x1b[2J");
    }
}

/// How the new disk is set up.
pub enum Protection {
    /// Encrypted with these secrets (the default).
    Encrypted(Secrets),
    /// Not encrypted, chosen after a warning: for trying Toren out.
    Plain,
}

/// Every question in order: encrypted or not, then (encrypted) [`ask_secrets`].
pub fn ask_install(console: &Console, entropy: &mut dyn Entropy) -> Result<Protection, Stop> {
    if choose_encryption(console)? {
        Ok(Protection::Encrypted(ask_secrets(console, entropy)?))
    } else {
        Ok(Protection::Plain)
    }
}

/// The network card is less protected on this computer (ADR-0067): `all` if it reaches all memory. Use it (1, or just
/// Enter) or not (2).
pub fn use_network_card(console: &Console, all: bool) -> Result<bool, Stop> {
    console.say(
        "\n\x1b[97mThe network card is less protected on this computer\x1b[0m\n\
         Toren keeps the network card's driver apart from the rest of the system.\n",
    );
    console.say(if all {
        "To also keep the card out of the memory, the computer needs an IOMMU, and Toren finds \
         none that is on. If someone takes over the driver or the card, they could read and \
         change everything on this computer.\n\
         The computer may have one that is turned off. Look for VT-d, AMD-Vi or IOMMU in its \
         BIOS/UEFI settings.\n"
    } else {
        "But the card can reach another part of the computer, or send signals that nothing \
         checks. If someone takes over the driver or the card, they could disturb that part, and \
         for example see what you type. `hwinfo` says which.\n"
    });
    console.say(
        "\x20 1  Use the network card\n\
         \x20 2  Do not use it: no Wi-Fi or cable through it. A USB network adapter still works.\n",
    );
    let mut line = Line::new();
    loop {
        console.say("Type 1 or 2 (Enter: 1): ");
        console.read_line(&mut line, None)?;
        // The same answers as for the encryption.
        let choice = secrets::encryption_choice(line.text());
        line.clear();
        match choice {
            Some(used) => return Ok(used),
            None => console.say("\x1b[91mType 1 or 2.\x1b[0m\n"),
        }
    }
}

/// Beside what is on the disk (1, or just Enter), or the whole disk (2). `room` and `disk` are sizes for
/// the screen.
pub fn choose_place(console: &Console, room: &str, disk: &str) -> Result<bool, Stop> {
    let mut text = alloc::string::String::new();
    let _ = core::fmt::Write::write_fmt(
        &mut text,
        format_args!(
            "\n\x1b[97mWhere should Toren be?\x1b[0m\n\
             \x20 1  Beside what is on the disk (recommended): only free space is used, {room}. No \
             partition is changed.\n\
             \x20 2  The whole disk, {disk}: everything that is on it is \x1b[91merased\x1b[0m.\n"
        ),
    );
    console.say(&text);
    let mut line = Line::new();
    loop {
        console.say("Type 1 or 2 (Enter: 1): ");
        console.read_line(&mut line, None)?;
        // The same answers as for the encryption.
        let choice = secrets::encryption_choice(line.text());
        line.clear();
        match choice {
            Some(beside) => return Ok(beside),
            None => console.say("\x1b[91mType 1 or 2.\x1b[0m\n"),
        }
    }
}

/// How many GiB of the `max` that there are; `None` for all of it.
pub fn choose_size(console: &Console, max: u64) -> Result<Option<u64>, Stop> {
    let mut text = alloc::string::String::new();
    let _ = core::fmt::Write::write_fmt(
        &mut text,
        format_args!(
            "\n\x1b[97mHow much of the space should Toren have?\x1b[0m\n\
             There is room for {max} GiB. The rest stays free for other systems and partitions.\n\
             \x1b[33mToren's partition cannot be made larger or smaller later, so choose with \
             room to spare.\x1b[0m\n"
        ),
    );
    console.say(&text);
    let mut line = Line::new();
    loop {
        text.clear();
        let _ = core::fmt::Write::write_fmt(
            &mut text,
            format_args!("GiB, {} to {max} (Enter: all): ", secrets::MIN_GIB),
        );
        console.say(&text);
        console.read_line(&mut line, None)?;
        let choice = secrets::size_choice(line.text(), max);
        line.clear();
        match choice {
            Some(size) => return Ok(size),
            None => console.say("\x1b[91mType a whole number, or just Enter.\x1b[0m\n"),
        }
    }
}

/// Everything that was chosen, once more, and the code to begin.
pub fn confirm_plan(console: &Console, plan: &str, code: &str) -> Result<(), Stop> {
    console.say("\n\x1b[97mThis is what will happen\x1b[0m\n");
    console.say(plan);
    let mut line = Line::new();
    loop {
        console.say("Type the code ");
        console.say(code);
        console.say(" to begin (Ctrl+C: cancel, nothing is written): ");
        console.read_line(&mut line, None)?;
        let right = secrets::confirmed(line.text(), code);
        line.clear();
        if right {
            return Ok(());
        }
        console.say("\x1b[91mThat is not the code.\x1b[0m\n");
    }
}

/// Encrypted (1, or just Enter) or not (2).
fn choose_encryption(console: &Console) -> Result<bool, Stop> {
    console.say(
        "\n\x1b[97mHow should the disk be set up?\x1b[0m\n\
         \x20 1  Encrypted (recommended): your files open only with your password or a recovery \
         key of 24 words that you write on paper.\n\
         \x20 2  Not encrypted: quicker, for trying Toren out. Anyone who gets the disk can read \
         every file on it.\n",
    );
    let mut line = Line::new();
    loop {
        console.say("Type 1 or 2 (Enter: 1): ");
        console.read_line(&mut line, None)?;
        let choice = secrets::encryption_choice(line.text());
        line.clear();
        match choice {
            Some(true) => return Ok(true),
            Some(false) => {
                console.say(
                    "\x1b[33mThe disk will not be encrypted. To encrypt it later, install again \
                     (that erases the disk).\x1b[0m\n",
                );
                return Ok(false);
            }
            None => console.say("\x1b[91mType 1 or 2.\x1b[0m\n"),
        }
    }
}

/// The questions of an encrypted install, in order: the recovery key (shown until four of its words are typed back),
/// then the password. `entropy` must be a hardware source (the installer refuses to make keys
/// otherwise, decision G).
pub fn ask_secrets(console: &Console, entropy: &mut dyn Entropy) -> Result<Secrets, Stop> {
    let mut recovery = Zeroizing::new([0u8; 32]);
    *recovery = tfs::words::new_recovery_key(entropy)
        .map_err(|_| Stop::Failed("no random bytes for the recovery key"))?;
    loop {
        show_words(console, &recovery)?;
        let mut random = [0u8; CONFIRM_WORDS];
        entropy
            .fill(&mut random)
            .map_err(|_| Stop::Failed("no random bytes"))?;
        if confirm_words(console, &recovery, secrets::confirm_positions(random))? {
            break;
        }
        console.say(
            "\x1b[91mThat word does not match. The recovery key is shown again: check what you \
             wrote.\x1b[0m\nPress Enter.\n",
        );
        console.read_line(&mut Line::new(), Some(""))?;
    }
    let password = choose_password(console, entropy)?;
    Ok(Secrets { recovery, password })
}

/// Show the 24 words until Enter, then clear them off the screen.
fn show_words(console: &Console, key: &[u8; 32]) -> Result<(), Stop> {
    console.clear_screen();
    console.say("\x1b[97mYour recovery key\x1b[0m\n\n");
    let words = tfs::words::recovery_words(key);
    let mut row = alloc::string::String::new();
    // Four columns of six, numbered down each column, as the words are written on paper.
    for r in 0..6 {
        row.clear();
        for c in 0..4 {
            let i = c * 6 + r;
            let _ = core::fmt::Write::write_fmt(
                &mut row,
                format_args!("  {:>2} {:<10}", i + 1, words[i]),
            );
        }
        row.push('\n');
        console.say(&row);
    }
    row.zeroize();
    console.say(
        "\nWrite these 24 words on paper, in order. They open your files if you forget the \
         password, and nothing else can: Toren keeps no other copy and has no back door.\n\
         Anyone who has them can read this disk, so keep the paper somewhere safe, away from \
         the computer.\n\x1b[2mPress Enter when you have written them down. Ctrl+C: cancel \
         the install (nothing is written).\x1b[0m\n",
    );
    console.read_line(&mut Line::new(), Some(""))?;
    console.clear_screen();
    Ok(())
}

/// Ask for the words at `positions`; false at the first wrong one.
fn confirm_words(
    console: &Console,
    key: &[u8; 32],
    positions: [usize; CONFIRM_WORDS],
) -> Result<bool, Stop> {
    let words = tfs::words::recovery_words(key);
    console.say(
        "To check the paper, type these words of the recovery key (the first 4 letters are \
         enough).\n",
    );
    let mut line = Line::new();
    for p in positions {
        let mut prompt = alloc::string::String::new();
        let _ = core::fmt::Write::write_fmt(&mut prompt, format_args!("Word {}: ", p + 1));
        console.say(&prompt);
        console.read_line(&mut line, None)?;
        let ok = secrets::word_matches(words[p], line.text());
        line.clear();
        if !ok {
            return Ok(false);
        }
    }
    // The typed words were echoed: take them off the screen too.
    console.clear_screen();
    console.say("\x1b[92mThe recovery key is written down.\x1b[0m\n\n");
    Ok(true)
}

/// A password typed twice; short ones only after `weak`.
fn choose_password(
    console: &Console,
    entropy: &mut dyn Entropy,
) -> Result<Zeroizing<Vec<u8>>, Stop> {
    let mut suggestion = Zeroizing::new(
        tfs::words::suggest_passphrase(SUGGESTED_WORDS, entropy)
            .map_err(|_| Stop::Failed("no random bytes for the suggestion"))?,
    );
    console.say("Choose the password you will type at every start.\n");
    console.say("Suggestion (five random words, hard to guess and easy to remember):\n    ");
    console.say(&suggestion);
    console.say(
        "\n\x1b[2mThe suggestion uses only the letters a-z, which are in the same place on \
         every keyboard layout. A password with other characters must be typed with the \
         layout the computer has when it starts.\x1b[0m\n",
    );
    suggestion.zeroize();
    let mut first = Line::new();
    let mut second = Line::new();
    loop {
        console.say("New password: ");
        console.read_line(&mut first, Some("*"))?;
        console.say("Again: ");
        console.read_line(&mut second, Some("*"))?;
        let check = secrets::check_password(first.bytes(), second.bytes());
        second.clear();
        match check {
            PasswordCheck::Empty => console.say("\x1b[91mThe password cannot be empty.\x1b[0m\n"),
            PasswordCheck::Mismatch => {
                console.say("\x1b[91mThe two passwords differ. Type it again.\x1b[0m\n");
            }
            PasswordCheck::Weak => {
                let mut text = alloc::string::String::new();
                let _ = core::fmt::Write::write_fmt(
                    &mut text,
                    format_args!(
                        "\x1b[33mThis password is shorter than {STRONG_CHARS} characters: \
                         someone who gets the disk can find it by trying. Type weak to use it \
                         anyway, or press Enter to choose another: \x1b[0m"
                    ),
                );
                console.say(&text);
                let mut answer = Line::new();
                console.read_line(&mut answer, None)?;
                if answer.text().trim() == "weak" {
                    return Ok(take(&mut first));
                }
            }
            PasswordCheck::Ok => return Ok(take(&mut first)),
        }
        first.clear();
    }
}

/// The line's bytes in a buffer that is wiped when dropped; the line is wiped.
fn take(line: &mut Line) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(line.bytes().len()));
    out.extend_from_slice(line.bytes());
    line.clear();
    out
}
