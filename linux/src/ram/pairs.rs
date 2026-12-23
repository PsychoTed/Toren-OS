// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pseudoterminals in memory: what the screen sends becomes lines, signals and an echo here, and what the
//! program writes becomes what a screen shows (`termios(3)`).

use crate::{
    Detail, HostError, Info, PairChange, PairNumber, PairState, Side, Source, Target, Terminal,
};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

/// The most that waits for the program. Linux has the same, and programs know it (`termios(3)`).
const INPUT: usize = 4096;
/// The most that waits for the screen.
const OUTPUT: usize = 65536;
/// Room for what one byte of output can become: a tab as spaces.
const LONGEST: usize = 8;
const TAB: usize = 8;
const BELL: u8 = 7;
const ERASED: &[u8] = b"\x08 \x08";

#[derive(Default)]
struct Pair {
    terminal: Terminal,
    size: [u16; 4],
    locked: bool,
    screens: u32,
    programs: u32,
    /// A program has had it open.
    used: bool,
    /// Programs can read this, once it is a whole line where they want lines.
    input: VecDeque<u8>,
    /// How many bytes were read before `input`, and where lines end, counted in the same way.
    read: u64,
    ends: VecDeque<u64>,
    /// The next key stands for itself (Ctrl+V).
    literal: bool,
    output: VecDeque<u8>,
    /// Where the next byte appears on the line, and where the line that is typed began.
    column: usize,
    start: usize,
    /// Ctrl+S.
    stopped: bool,
    session: u32,
    foreground: u32,
    /// Changes of what each side can read and write.
    program_changes: [u64; 2],
    screen_changes: [u64; 2],
}

/// A key that is shown as `^X`.
fn is_control(byte: u8) -> bool {
    byte.is_ascii_control() && byte != b'\t'
}

impl Pair {
    fn new() -> Pair {
        Pair {
            locked: true,
            screens: 1,
            ..Pair::default()
        }
    }

    /// Nobody has the screen any more, and never will.
    fn is_hung_up(&self) -> bool {
        self.screens == 0
    }

    /// Where what the program can read now ends in `input`.
    fn whole(&self) -> usize {
        if self.terminal.lines() {
            self.ends.back().map_or(0, |end| (end - self.read) as usize)
        } else {
            self.input.len()
        }
    }

    /// The line that is typed.
    fn line(&self) -> impl DoubleEndedIterator<Item = u8> {
        self.input.range(self.whole()..).copied()
    }

    fn can_read(&self, side: Side) -> bool {
        match side {
            Side::Program if self.terminal.lines() => !self.ends.is_empty() || self.is_hung_up(),
            Side::Program => self.input.len() >= self.terminal.least().max(1) || self.is_hung_up(),
            Side::Screen => !self.output.is_empty() || self.program_is_gone(),
        }
    }

    fn can_write(&self, side: Side) -> bool {
        match side {
            Side::Program => {
                self.is_hung_up() || (!self.stopped && self.output.len() + LONGEST <= OUTPUT)
            }
            // A line that is too long is cut, or nobody could ever end it.
            Side::Screen => self.input.len() < INPUT - 1 || self.has_only_a_line(),
        }
    }

    fn has_only_a_line(&self) -> bool {
        self.terminal.lines() && self.ends.is_empty()
    }

    fn program_is_gone(&self) -> bool {
        self.used && self.programs == 0
    }

    fn changes(&mut self, side: Side) -> &mut [u64; 2] {
        match side {
            Side::Program => &mut self.program_changes,
            Side::Screen => &mut self.screen_changes,
        }
    }

    fn state(&mut self, side: Side) -> PairState {
        let [read_changes, write_changes] = *self.changes(side);
        PairState {
            bytes: match side {
                Side::Program => self.whole(),
                Side::Screen => self.output.len(),
            },
            readable: self.can_read(side),
            writable: self.can_write(side),
            hung_up: match side {
                Side::Program => self.is_hung_up(),
                Side::Screen => self.program_is_gone(),
            },
            read_changes,
            write_changes,
            terminal: self.terminal,
            size: self.size,
            locked: self.locked,
            session: self.session,
            foreground: self.foreground,
        }
    }

    /// What the program can read has changed, and so what the screen can write.
    fn input_changed(&mut self) {
        self.program_changes[0] += 1;
        self.screen_changes[1] += 1;
    }

    fn output_changed(&mut self) {
        self.screen_changes[0] += 1;
        self.program_changes[1] += 1;
    }

    /// Everything that a hangup or a change of the settings can end.
    fn all_changed(&mut self) {
        self.input_changed();
        self.output_changed();
    }

    fn end_line(&mut self) {
        self.ends.push_back(self.read + self.input.len() as u64);
        self.start = self.column;
    }

    fn drop_input(&mut self) {
        self.read += self.input.len() as u64;
        self.input.clear();
        self.ends.clear();
        self.start = self.column;
        self.input_changed();
    }

    fn drop_output(&mut self) {
        self.output.clear();
        self.output_changed();
    }

    fn put(&mut self, bytes: &[u8]) {
        for byte in bytes {
            match byte {
                b'\n' if self.terminal.output(raw::ONLRET) => self.column = 0,
                b'\r' => self.column = 0,
                0x08 => self.column = self.column.saturating_sub(1),
                b'\t' => self.column = (self.column / TAB + 1) * TAB,
                // Not the later bytes of a letter.
                byte if byte.is_ascii_control() || byte & 0xC0 == 0x80 => {}
                _ => self.column += 1,
            }
        }
        self.output.extend(bytes);
        self.output_changed();
    }

    /// One byte from the program, or of an echo. There is room.
    fn show(&mut self, byte: u8) {
        let has = |flag| self.terminal.output(flag);
        if !has(raw::OPOST) {
            return self.put(&[byte]);
        }
        match byte {
            b'\n' if has(raw::ONLCR) => {
                self.put(b"\r\n");
                self.column = 0;
            }
            b'\r' if has(raw::ONOCR) && self.column == 0 => {}
            b'\r' if has(raw::OCRNL) => self.put(b"\n"),
            b'\t' if has(raw::XTABS) => {
                let spaces = TAB - self.column % TAB;
                self.put([b' '; TAB].get(..spaces).unwrap_or_default());
            }
            _ => self.put(&[byte]),
        }
    }

    /// Echoes that nobody reads are lost.
    fn has_room(&self) -> bool {
        self.output.len() + LONGEST <= OUTPUT
    }

    fn echo(&mut self, byte: u8) {
        if !self.has_room() {
            return;
        }
        if is_control(byte) && self.terminal.local(raw::ECHOCTL) {
            self.put(&[b'^', byte ^ 0x40]);
        } else {
            self.show(byte);
        }
    }

    /// How far a byte moves on the screen when it is shown at this column.
    fn width(&self, byte: u8, column: usize) -> usize {
        match byte {
            b'\t' => TAB - column % TAB,
            _ if byte.is_ascii_control() => 2 * usize::from(self.terminal.local(raw::ECHOCTL)),
            _ if self.terminal.input(raw::IUTF8) && byte & 0xC0 == 0x80 => 0,
            _ => 1,
        }
    }

    /// Take the last letter of the line away, also from the screen.
    fn erase(&mut self) {
        let mut erased = None;
        while self.input.len() > self.whole() {
            erased = self.input.pop_back();
            let later = erased.is_some_and(|byte| byte & 0xC0 == 0x80);
            if !(later && self.terminal.input(raw::IUTF8)) {
                break;
            }
        }
        let (Some(erased), true) = (erased, self.terminal.local(raw::ECHO)) else {
            return;
        };
        let mut column = self.start;
        for byte in self.line() {
            column += self.width(byte, column);
        }
        let back: &[u8] = if erased == b'\t' { b"\x08" } else { ERASED };
        for _ in 0..self.width(erased, column) {
            if self.has_room() {
                self.put(back);
            }
        }
    }

    /// Ctrl+W: what is not a word, and the word before it.
    fn erase_word(&mut self) {
        let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80;
        let mut in_word = false;
        loop {
            let last = self.line().next_back();
            let Some(last) = last else {
                break;
            };
            if in_word && !is_word(last) {
                break;
            }
            in_word |= is_word(last);
            self.erase();
        }
    }

    fn erase_line(&mut self) {
        let has = |flag| self.terminal.local(flag);
        if has(raw::ECHO) && !(has(raw::ECHOK) && has(raw::ECHOKE) && has(raw::ECHOE)) {
            self.input.truncate(self.whole());
            if let Some(key) = self.terminal.key(raw::VKILL) {
                self.echo(key);
            }
            if self.terminal.local(raw::ECHOK) {
                self.show(b'\n');
            }
            return;
        }
        while self.input.len() > self.whole() {
            self.erase();
        }
    }

    fn store(&mut self, byte: u8) {
        // One place is kept for the end of the line.
        if self.input.len() < INPUT - 1 {
            self.input.push_back(byte);
        } else if self.terminal.input(raw::IMAXBEL) && self.has_room() {
            self.put(&[BELL]);
        }
    }

    /// One byte that was typed. Returns the signal that it stands for.
    fn key(&mut self, typed: u8) -> Option<u32> {
        let terminal = self.terminal;
        if core::mem::take(&mut self.literal) {
            if terminal.echo() {
                self.echo(typed);
            }
            self.store(typed);
            return None;
        }
        let typed = match terminal.input(raw::ISTRIP) {
            true => typed & 0x7F,
            false => typed,
        };
        let is = |key: u32| terminal.key(key) == Some(typed);
        if terminal.input(raw::IXON) {
            if is(raw::VSTART) || is(raw::VSTOP) {
                self.stop(!is(raw::VSTART));
                return None;
            }
            if terminal.input(raw::IXANY) {
                self.stop(false);
            }
        }
        let signals = [
            (raw::VINTR, raw::SIGINT),
            (raw::VQUIT, raw::SIGQUIT),
            (raw::VSUSP, raw::SIGTSTP),
        ];
        let signal = signals.into_iter().find(|(key, _)| is(*key));
        if let Some((_, signal)) = signal.filter(|_| terminal.signals()) {
            if !terminal.local(raw::NOFLSH) {
                self.drop_input();
                self.drop_output();
            }
            self.stop(false);
            self.echo_typed(typed);
            return Some(signal);
        }
        let typed = match typed {
            b'\r' if terminal.input(raw::IGNCR) => return None,
            b'\r' if terminal.input(raw::ICRNL) => b'\n',
            b'\n' if terminal.input(raw::INLCR) => b'\r',
            typed => typed,
        };
        if !(terminal.lines() && self.edit(typed)) {
            self.echo_typed(typed);
            self.store(typed);
        }
        None
    }

    fn echo_typed(&mut self, byte: u8) {
        if !self.terminal.echo() {
        } else if byte != b'\n' || !self.terminal.lines() {
            self.echo(byte);
        } else if self.has_room() {
            self.show(byte);
        }
    }

    /// The keys that change or end the line. False for all others.
    fn edit(&mut self, typed: u8) -> bool {
        let terminal = self.terminal;
        let is = |key: u32| terminal.key(key) == Some(typed);
        let is_more = |key: u32| terminal.local(raw::IEXTEN) && is(key);
        if is(raw::VERASE) && terminal.local(raw::ECHOE) {
            self.erase();
        } else if is(raw::VERASE) {
            // Without a way to take letters back, the key itself shows.
            if self.input.len() > self.whole() {
                self.input.pop_back();
                self.echo_typed(typed);
            }
        } else if is(raw::VKILL) {
            self.erase_line();
        } else if is_more(raw::VWERASE) {
            self.erase_word();
        } else if is_more(raw::VLNEXT) {
            self.literal = true;
            if terminal.echo() && terminal.local(raw::ECHOCTL) && self.has_room() {
                self.put(b"^\x08");
            }
        } else if is_more(raw::VREPRINT) && terminal.echo() {
            self.echo(typed);
            self.echo_typed(b'\n');
            self.start = self.column;
            let line: Vec<u8> = self.line().collect();
            line.into_iter().for_each(|byte| self.echo(byte));
        } else if is(raw::VEOF) {
            self.end_line();
        } else if typed == b'\n' || is(raw::VEOL) || is_more(raw::VEOL2) {
            self.echo_typed(typed);
            let line_feed = typed == b'\n' && terminal.local(raw::ECHONL);
            if line_feed && !terminal.echo() && self.has_room() {
                self.show(typed);
            }
            self.input.push_back(typed);
            self.end_line();
        } else {
            return false;
        }
        true
    }

    fn stop(&mut self, stopped: bool) {
        if self.stopped != stopped {
            self.stopped = stopped;
            self.output_changed();
        }
    }

    fn set_terminal(&mut self, terminal: Terminal) {
        if terminal.lines() != self.terminal.lines() {
            self.literal = false;
            self.ends.clear();
            // What was typed until now counts as a line.
            if terminal.lines() && !self.input.is_empty() {
                self.end_line();
            }
        }
        self.terminal = terminal;
        if !terminal.input(raw::IXON) {
            self.stop(false);
        }
        self.all_changed();
    }

    fn read_program(&mut self, buf: &mut [u8]) -> Option<usize> {
        if self.is_hung_up() {
            return Some(0);
        }
        let mut n = buf.len().min(self.input.len());
        if self.terminal.lines() {
            let end = (*self.ends.front()? - self.read) as usize;
            n = n.min(end);
            if n == end {
                self.ends.pop_front();
            }
        } else if n == 0 {
            return None;
        }
        self.read += n as u64;
        for (to, from) in buf.iter_mut().zip(self.input.drain(..n)) {
            *to = from;
        }
        self.input_changed();
        Some(n)
    }
}

/// All pseudoterminals, by their number: `/dev/pts/<number>`. It panics when the library breaks the
/// contract of [`Pipes`](crate::Pipes).
#[derive(Default)]
pub struct PairTable {
    pairs: BTreeMap<PairNumber, Pair>,
    signals: Vec<(Target, u32)>,
    /// The groups that were in front in sessions that lost their terminal: they hear of it when the
    /// first program of the session ends.
    left: BTreeMap<u32, u32>,
}

impl PairTable {
    fn pair(&mut self, pair: PairNumber) -> &mut Pair {
        self.pairs.get_mut(&pair).expect("a pair that is held")
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// The signals that the terminals sent since the last call. The host has to deliver them.
    pub fn signals(&mut self) -> Vec<(Target, Info)> {
        let signals = core::mem::take(&mut self.signals).into_iter();
        let info = |signal| Info {
            signal,
            code: raw::SI_KERNEL as i32,
            detail: Detail::None,
        };
        signals.map(|(to, signal)| (to, info(signal))).collect()
    }

    fn signal_foreground(&mut self, group: u32, signal: u32) {
        if group != 0 {
            self.signals.push((Target::Group(group), signal));
        }
    }

    /// The first program of this session has ended. Its terminal belongs to nobody then.
    pub fn session_ended(&mut self, session: u32) {
        let mut pairs = self.pairs.values_mut();
        if let Some(pair) = pairs.find(|pair| pair.session == session && session != 0) {
            pair.session = 0;
            let foreground = core::mem::take(&mut pair.foreground);
            self.left.insert(session, foreground);
        }
        let foreground = self.left.remove(&session).unwrap_or(0);
        self.signal_foreground(foreground, raw::SIGHUP);
        self.signal_foreground(foreground, raw::SIGCONT);
    }

    pub(super) fn is_ready(&mut self, source: Source) -> bool {
        match source {
            Source::PairReadable(pair, side) => self.pair(pair).can_read(side),
            Source::PairWritable(pair, side) => self.pair(pair).can_write(side),
            Source::PairChanged(pair, side, seen) => *self.pair(pair).changes(side) != seen,
            _ => unreachable!("not a pair"),
        }
    }

    pub(super) fn create(&mut self) -> PairNumber {
        let number = (0..)
            .zip(self.pairs.keys())
            .find(|(free, taken)| free != *taken)
            .map_or(self.pairs.len() as PairNumber, |(free, _)| free);
        self.pairs.insert(number, Pair::new());
        number
    }

    pub(super) fn open(&mut self, pair: PairNumber, unlock: bool) -> Result<(), HostError> {
        let pair = self.pairs.get_mut(&pair);
        let pair = pair.filter(|pair| !pair.is_hung_up());
        let pair = pair.ok_or(HostError::NotFound)?;
        if pair.locked && !unlock {
            return Err(HostError::Io);
        }
        pair.used = true;
        pair.programs += 1;
        pair.screen_changes[0] += 1;
        Ok(())
    }

    pub(super) fn has(&self, pair: PairNumber) -> bool {
        self.pairs.get(&pair).is_some_and(|pair| !pair.is_hung_up())
    }

    pub(super) fn hold(&mut self, pair: PairNumber, side: Side) {
        let pair = self.pair(pair);
        match side {
            Side::Screen => pair.screens += 1,
            Side::Program => pair.programs += 1,
        }
    }

    pub(super) fn release(&mut self, number: PairNumber, side: Side) {
        let pair = self.pair(number);
        match side {
            Side::Screen => pair.screens -= 1,
            Side::Program => pair.programs -= 1,
        }
        let (screens, programs) = (pair.screens, pair.programs);
        if side == Side::Screen && screens == 0 {
            pair.input.clear();
            pair.ends.clear();
            pair.all_changed();
            let session = core::mem::take(&mut pair.session);
            let foreground = core::mem::take(&mut pair.foreground);
            if session != 0 {
                self.left.insert(session, foreground);
                let leader = Target::Process(session);
                self.signals.push((leader, raw::SIGHUP));
                self.signals.push((leader, raw::SIGCONT));
            }
        } else if programs == 0 {
            pair.output_changed();
        }
        if screens + programs == 0 {
            self.pairs.remove(&number);
        }
    }

    pub(super) fn state(&mut self, pair: PairNumber, side: Side) -> PairState {
        self.pair(pair).state(side)
    }

    pub(super) fn of_session(&self, session: u32) -> Option<PairNumber> {
        let mut pairs = self.pairs.iter();
        let (number, _) = pairs.find(|(_, pair)| pair.session == session)?;
        Some(*number)
    }

    pub(super) fn read(
        &mut self,
        pair: PairNumber,
        side: Side,
        buf: &mut [u8],
    ) -> Result<Option<usize>, HostError> {
        let pair = self.pair(pair);
        if side == Side::Program {
            return Ok(pair.read_program(buf));
        }
        if pair.output.is_empty() {
            return match pair.program_is_gone() {
                true => Err(HostError::Io),
                false => Ok(None),
            };
        }
        let n = buf.len().min(pair.output.len());
        for (to, from) in buf.iter_mut().zip(pair.output.drain(..n)) {
            *to = from;
        }
        pair.output_changed();
        Ok(Some(n))
    }

    pub(super) fn write(
        &mut self,
        pair: PairNumber,
        side: Side,
        data: &[u8],
    ) -> Result<Option<usize>, HostError> {
        let pair = self.pair(pair);
        if side == Side::Program && pair.is_hung_up() {
            return Err(HostError::Io);
        }
        let mut signals = Vec::new();
        let mut n = 0;
        for byte in data {
            if !pair.can_write(side) {
                break;
            }
            match side {
                Side::Program => pair.show(*byte),
                Side::Screen => signals.extend(pair.key(*byte)),
            }
            n += 1;
        }
        if side == Side::Program {
            pair.start = pair.column;
        } else if n != 0 {
            pair.input_changed();
        }
        let foreground = pair.foreground;
        for signal in signals {
            self.signal_foreground(foreground, signal);
        }
        Ok((n != 0).then_some(n))
    }

    pub(super) fn change(&mut self, pair: PairNumber, change: PairChange) {
        let pair = self.pair(pair);
        match change {
            PairChange::Terminal(terminal) => pair.set_terminal(terminal),
            PairChange::Size(size) => {
                if core::mem::replace(&mut pair.size, size) != size {
                    let foreground = pair.foreground;
                    self.signal_foreground(foreground, raw::SIGWINCH);
                }
            }
            PairChange::Locked(locked) => pair.locked = locked,
            PairChange::Stopped(stopped) => pair.stop(stopped),
            PairChange::Owner {
                session,
                foreground,
            } => (pair.session, pair.foreground) = (session, foreground),
            PairChange::NoOwner => {
                let session = pair.session;
                self.session_ended(session);
            }
            PairChange::DropInput => pair.drop_input(),
            PairChange::DropOutput => pair.drop_output(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn numbers_are_used_again() {
        let mut table = PairTable::default();
        assert_eq!([table.create(), table.create(), table.create()], [0, 1, 2]);
        table.release(1, Side::Screen);
        assert_eq!([table.create(), table.create()], [1, 3]);
    }

    fn change() -> impl Strategy<Value = PairChange> {
        prop_oneof![
            any::<[u8; crate::terminal::SIZE]>()
                .prop_map(|bytes| PairChange::Terminal(Terminal::from_bytes(bytes))),
            Just(PairChange::Terminal(Terminal::default())),
            any::<[u16; 4]>().prop_map(PairChange::Size),
            any::<bool>().prop_map(PairChange::Stopped),
            Just(PairChange::DropInput),
            Just(PairChange::DropOutput),
            Just(PairChange::NoOwner),
        ]
    }

    #[derive(Clone, Debug)]
    enum Op {
        Write(Side, Vec<u8>),
        Read(Side, usize),
        Change(PairChange),
    }

    fn op() -> impl Strategy<Value = Op> {
        let side = prop_oneof![Just(Side::Screen), Just(Side::Program)];
        // Most of the special keys are among the first bytes.
        let byte = prop_oneof![0..32_u8, any::<u8>()];
        let data = prop_oneof![
            prop::collection::vec(byte, 1..40),
            any::<u8>().prop_map(|byte| vec![byte; 5000]),
        ];
        prop_oneof![
            (side.clone(), data).prop_map(|(side, data)| Op::Write(side, data)),
            (side, 0..6000_usize).prop_map(|(side, len)| Op::Read(side, len)),
            change().prop_map(Op::Change),
        ]
    }

    proptest! {
        /// Whatever both sides do, the pair stays small, and says correctly what can be done.
        #[test]
        fn states_are_true(ops in prop::collection::vec(op(), 1..60)) {
            let mut table = PairTable::default();
            let pair = table.create();
            table.open(pair, true).unwrap();
            for op in ops {
                match op {
                    Op::Write(side, data) => {
                        let can = table.state(pair, side).writable;
                        let written = table.write(pair, side, &data).unwrap();
                        prop_assert_eq!(written.is_some(), can);
                    }
                    Op::Read(side, len) => {
                        let state = table.state(pair, side);
                        let mut buf = vec![0; len.max(1)];
                        let read = table.read(pair, side, &mut buf).unwrap();
                        prop_assert!(!state.readable || read.is_some());
                        prop_assert!(read.unwrap_or(0) <= state.bytes);
                    }
                    Op::Change(change) => table.change(pair, change),
                }
                let own = table.pair(pair);
                prop_assert!(own.input.len() <= INPUT && own.output.len() <= OUTPUT);
                prop_assert!(own.whole() <= own.input.len());
            }
        }
    }
}
