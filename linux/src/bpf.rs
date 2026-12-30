// SPDX-License-Identifier: MIT OR Apache-2.0

//! The small programs that decide about system calls (`seccomp(2)`), in the code of the BSD packet filter (`bpf(4)`).
//!
//! They come from the program that is to be held by them, so nothing about them is trusted: [`Filter::new`] checks all
//! that [`Filter::run`] relies on. Jumps only go forward, so each one ends.

use alloc::vec::Vec;
use linux_raw_sys::ptrace as raw;

/// The most instructions of one filter.
pub(crate) const MAX_LENGTH: usize = 4096;
/// `struct sock_filter`.
pub(crate) const INSTRUCTION: usize = 8;
/// The words of `struct seccomp_data`: the number of the call, the architecture, and the halves of the address after
/// the call and of the six arguments.
const DATA: usize = 16;
/// In bytes.
const DATA_SIZE: u32 = 64;
const _: () = assert!(DATA_SIZE as usize == DATA * 4);
const MEMORY: usize = 16;

/// `AUDIT_ARCH_X86_64` and `AUDIT_ARCH_I386`.
pub(crate) const X86_64: u32 = 0xC000_003E;
pub(crate) const I386: u32 = 0x4000_0003;

#[derive(Clone, Copy, Debug)]
enum Source {
    Number(u32),
    /// A word of what is known about the call.
    Call(usize),
    Memory(usize),
}

#[derive(Clone, Copy, Debug)]
enum Operand {
    Number(u32),
    X,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Operation {
    Add,
    Subtract,
    Multiply,
    Divide,
    Or,
    And,
    ShiftLeft,
    ShiftRight,
    ExclusiveOr,
}

#[derive(Clone, Copy, Debug)]
enum Test {
    Equal,
    Greater,
    GreaterOrEqual,
    AnyBit,
}

#[derive(Clone, Copy, Debug)]
enum Instruction {
    Load(Source),
    LoadX(Source),
    Store(usize),
    StoreX(usize),
    Calculate(Operation, Operand),
    Negate,
    Copy,
    CopyBack,
    /// To the instruction with this number.
    Jump(usize),
    Branch {
        test: Test,
        with: Operand,
        yes: usize,
        no: usize,
    },
    /// `None` for what is in `a`.
    Return(Option<u32>),
}

/// The registers and the memory, as far as they are known.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct State {
    a: Option<u32>,
    x: Option<u32>,
    memory: [Option<u32>; MEMORY],
}

/// Where a filter goes from one instruction.
enum Next {
    Here,
    /// To one of these.
    To(usize, usize),
    /// `None` if it is not known.
    End(Option<u32>),
}

/// What is known about a call.
pub(crate) type Call = [Option<u32>; DATA];

/// A call that a program makes now: its number, the address after it, and its arguments.
pub(crate) fn call(number: u32, architecture: u32, address: u64, arguments: [u64; 6]) -> Call {
    let mut call = any_call(number, architecture);
    let longs = core::iter::once(address).chain(arguments);
    let halves = longs.flat_map(|long| [long as u32, (long >> 32) as u32]);
    for (word, half) in call.iter_mut().skip(2).zip(halves) {
        *word = Some(half);
    }
    call
}

/// Any call with this number.
pub(crate) fn any_call(number: u32, architecture: u32) -> Call {
    let mut call = [None; DATA];
    let [first, second, ..] = &mut call;
    (*first, *second) = (Some(number), Some(architecture));
    call
}

impl Operation {
    /// `Err` ends the filter: nothing can be divided by zero.
    fn calculate(self, a: Option<u32>, b: Option<u32>) -> Result<Option<u32>, ()> {
        if self == Operation::Divide && b == Some(0) {
            return Err(());
        }
        let (Some(a), Some(b)) = (a, b) else {
            return Ok(None);
        };
        Ok(Some(match self {
            Operation::Add => a.wrapping_add(b),
            Operation::Subtract => a.wrapping_sub(b),
            Operation::Multiply => a.wrapping_mul(b),
            Operation::Divide => a.checked_div(b).ok_or(())?,
            Operation::Or => a | b,
            Operation::And => a & b,
            Operation::ExclusiveOr => a ^ b,
            // The processor looks at the lowest five bits.
            Operation::ShiftLeft => a.wrapping_shl(b),
            Operation::ShiftRight => a.wrapping_shr(b),
        }))
    }
}

impl Test {
    fn holds(self, a: u32, b: u32) -> bool {
        match self {
            Test::Equal => a == b,
            Test::Greater => a > b,
            Test::GreaterOrEqual => a >= b,
            Test::AnyBit => a & b != 0,
        }
    }
}

impl State {
    const START: State = State {
        a: Some(0),
        x: Some(0),
        memory: [Some(0); MEMORY],
    };

    fn read(&self, source: Source, call: &Call) -> Option<u32> {
        match source {
            Source::Number(number) => Some(number),
            Source::Call(word) => call.get(word).copied().flatten(),
            Source::Memory(place) => self.memory.get(place).copied().flatten(),
        }
    }

    fn operand(&self, operand: Operand) -> Option<u32> {
        match operand {
            Operand::Number(number) => Some(number),
            Operand::X => self.x,
        }
    }

    fn step(&mut self, instruction: Instruction, call: &Call) -> Next {
        match instruction {
            Instruction::Load(source) => self.a = self.read(source, call),
            Instruction::LoadX(source) => self.x = self.read(source, call),
            Instruction::Store(place) => self.store(place, self.a),
            Instruction::StoreX(place) => self.store(place, self.x),
            Instruction::Calculate(operation, operand) => {
                match operation.calculate(self.a, self.operand(operand)) {
                    Ok(a) => self.a = a,
                    Err(()) => return Next::End(Some(0)),
                }
            }
            Instruction::Negate => self.a = self.a.map(u32::wrapping_neg),
            Instruction::Copy => self.x = self.a,
            Instruction::CopyBack => self.a = self.x,
            Instruction::Jump(to) => return Next::To(to, to),
            Instruction::Branch {
                test,
                with,
                yes,
                no,
            } => {
                let known = self.a.zip(self.operand(with));
                return match known.map(|(a, b)| test.holds(a, b)) {
                    Some(true) => Next::To(yes, yes),
                    Some(false) => Next::To(no, no),
                    None => Next::To(yes, no),
                };
            }
            Instruction::Return(value) => return Next::End(value.or(self.a)),
        }
        Next::Here
    }

    fn store(&mut self, place: usize, value: Option<u32>) {
        if let Some(word) = self.memory.get_mut(place) {
            *word = value;
        }
    }

    /// What is true of both.
    fn join(&mut self, other: &State) {
        let both = |a: &mut Option<u32>, b: Option<u32>| {
            if *a != b {
                *a = None;
            }
        };
        both(&mut self.a, other.a);
        both(&mut self.x, other.x);
        for (a, b) in self.memory.iter_mut().zip(other.memory) {
            both(a, b);
        }
    }
}

/// A checked filter.
#[derive(Clone, Debug)]
pub(crate) struct Filter(Vec<Instruction>);

/// The parts of an instruction's code (`bpf(4)`).
mod code {
    pub const LD: u16 = 0;
    pub const LDX: u16 = 1;
    pub const ST: u16 = 2;
    pub const STX: u16 = 3;
    pub const ALU: u16 = 4;
    pub const JMP: u16 = 5;
    pub const RET: u16 = 6;
    pub const MISC: u16 = 7;

    pub const ABS: u16 = 0x20;
    pub const MEM: u16 = 0x60;
    pub const LEN: u16 = 0x80;

    pub const X: u16 = 0x08;
    pub const A: u16 = 0x10;
    pub const NEG: u16 = 0x80;

    pub const JA: u16 = 0x00;
    pub const JEQ: u16 = 0x10;
    pub const JGT: u16 = 0x20;
    pub const JGE: u16 = 0x30;
    pub const JSET: u16 = 0x40;

    pub const TXA: u16 = 0x80;
}

impl Filter {
    /// `None` for what Linux refuses too.
    pub fn new(bytes: &[u8]) -> Option<Filter> {
        let (raw, []) = bytes.as_chunks::<INSTRUCTION>() else {
            return None;
        };
        if raw.is_empty() || raw.len() > MAX_LENGTH {
            return None;
        }
        let instructions = raw.iter().enumerate();
        let instructions: Option<Vec<_>> = instructions
            .map(|(at, raw)| Instruction::new(raw, at, instructions_end(bytes)))
            .collect();
        let filter = Filter(instructions?);
        let ends = matches!(filter.0.last(), Some(Instruction::Return(_)));
        (ends && filter.reads_what_it_wrote()).then_some(filter)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// What the filter says about a call of which everything is known.
    pub fn run(&self, call: &Call) -> u32 {
        let mut state = State::START;
        let mut at = 0;
        while let Some(instruction) = self.0.get(at) {
            at = match state.step(*instruction, call) {
                Next::Here => at.saturating_add(1),
                Next::To(to, _) => to,
                Next::End(value) => return value.unwrap_or(raw::SECCOMP_RET_KILL_PROCESS),
            };
        }
        raw::SECCOMP_RET_KILL_PROCESS
    }

    /// Whether the filter can let such a call pass. It may say so of one that it never lets pass, but not the other way
    /// round.
    pub fn may_allow(&self, call: &Call) -> bool {
        // What is known where the filter can come to.
        let mut states = alloc::vec![None::<State>; self.0.len()];
        if let Some(first) = states.first_mut() {
            *first = Some(State::START);
        }
        for (at, instruction) in self.0.iter().enumerate() {
            let Some(mut state) = states.get(at).copied().flatten() else {
                continue;
            };
            let next = match state.step(*instruction, call) {
                Next::Here => [Some(at.saturating_add(1)), None],
                Next::To(yes, no) => [Some(yes), (no != yes).then_some(no)],
                Next::End(value) if value.is_none_or(lets_pass) => return true,
                Next::End(_) => [None, None],
            };
            for to in next.into_iter().flatten() {
                match states.get_mut(to) {
                    Some(Some(there)) => there.join(&state),
                    Some(there) => *there = Some(state),
                    None => {}
                }
            }
        }
        false
    }

    /// Whether every place in the memory has a value before it is read, on all ways to there.
    fn reads_what_it_wrote(&self) -> bool {
        // The places that have one, as a set. `None` where nothing leads to.
        let mut written = alloc::vec![None::<u32>; self.0.len()];
        if let Some(first) = written.first_mut() {
            *first = Some(0);
        }
        for (at, instruction) in self.0.iter().enumerate() {
            // Linux checks those too that nothing leads to.
            let mut here = written.get(at).copied().flatten().unwrap_or(u32::MAX);
            let place = |place: usize| 1u32.checked_shl(place as u32).unwrap_or(0);
            let after = Some(at.saturating_add(1));
            let next = match *instruction {
                Instruction::Load(Source::Memory(from))
                | Instruction::LoadX(Source::Memory(from))
                    if here & place(from) == 0 =>
                {
                    return false;
                }
                Instruction::Store(to) | Instruction::StoreX(to) => {
                    here |= place(to);
                    [after, None]
                }
                Instruction::Jump(to) => [Some(to), None],
                Instruction::Branch { yes, no, .. } => [Some(yes), Some(no)],
                Instruction::Return(_) => [None, None],
                _ => [after, None],
            };
            for to in next.into_iter().flatten() {
                if let Some(there) = written.get_mut(to) {
                    *there = Some(there.unwrap_or(u32::MAX) & here);
                }
            }
        }
        true
    }
}

fn instructions_end(bytes: &[u8]) -> usize {
    bytes.len() / INSTRUCTION
}

/// Whether the call is made with this answer.
pub(crate) fn lets_pass(answer: u32) -> bool {
    matches!(
        answer & raw::SECCOMP_RET_ACTION_FULL,
        raw::SECCOMP_RET_ALLOW | raw::SECCOMP_RET_LOG
    )
}

impl Instruction {
    /// The one with the number `at` in a filter of `count`. `None` for those that there are not, or not for system calls.
    fn new(raw: &[u8; INSTRUCTION], at: usize, count: usize) -> Option<Instruction> {
        let [c0, c1, if_true, if_false, k0, k1, k2, k3] = *raw;
        let number = u16::from_le_bytes([c0, c1]);
        let k = u32::from_le_bytes([k0, k1, k2, k3]);
        let place = || Some(k as usize).filter(|place| *place < MEMORY);
        let to = |distance: usize| {
            let to = at.checked_add(1)?.checked_add(distance)?;
            (to < count).then_some(to)
        };
        // The size of what is loaded is always a word, which is 0.
        let (class, rest) = (number & 7, number & !7);
        let operand = |is_x: bool| match is_x {
            true => Operand::X,
            false => Operand::Number(k),
        };
        Some(match (class, rest) {
            (code::LD, 0) => Instruction::Load(Source::Number(k)),
            (code::LD, code::ABS) => {
                let word = (k / 4) as usize;
                if !k.is_multiple_of(4) || word >= DATA {
                    return None;
                }
                Instruction::Load(Source::Call(word))
            }
            (code::LD, code::MEM) => Instruction::Load(Source::Memory(place()?)),
            // Of `struct seccomp_data`.
            (code::LD, code::LEN) => Instruction::Load(Source::Number(DATA_SIZE)),
            (code::LDX, 0) => Instruction::LoadX(Source::Number(k)),
            (code::LDX, code::MEM) => Instruction::LoadX(Source::Memory(place()?)),
            (code::LDX, code::LEN) => Instruction::LoadX(Source::Number(DATA_SIZE)),
            (code::ST, 0) => Instruction::Store(place()?),
            (code::STX, 0) => Instruction::StoreX(place()?),
            (code::ALU, code::NEG) => Instruction::Negate,
            (code::ALU, _) => {
                let operation = match rest & !code::X {
                    0x00 => Operation::Add,
                    0x10 => Operation::Subtract,
                    0x20 => Operation::Multiply,
                    0x30 => Operation::Divide,
                    0x40 => Operation::Or,
                    0x50 => Operation::And,
                    0x60 => Operation::ShiftLeft,
                    0x70 => Operation::ShiftRight,
                    0xA0 => Operation::ExclusiveOr,
                    _ => return None,
                };
                let operand = operand(rest & code::X != 0);
                match (operation, operand) {
                    (Operation::Divide, Operand::Number(0)) => return None,
                    (
                        Operation::ShiftLeft | Operation::ShiftRight,
                        Operand::Number(u32::BITS..),
                    ) => return None,
                    _ => {}
                }
                Instruction::Calculate(operation, operand)
            }
            (code::JMP, code::JA) => Instruction::Jump(to(k as usize)?),
            (code::JMP, _) => Instruction::Branch {
                test: match rest & !code::X {
                    code::JEQ => Test::Equal,
                    code::JGT => Test::Greater,
                    code::JGE => Test::GreaterOrEqual,
                    code::JSET => Test::AnyBit,
                    _ => return None,
                },
                with: operand(rest & code::X != 0),
                yes: to(if_true.into())?,
                no: to(if_false.into())?,
            },
            (code::RET, 0) => Instruction::Return(Some(k)),
            (code::RET, code::A) => Instruction::Return(None),
            (code::MISC, 0) => Instruction::Copy,
            (code::MISC, code::TXA) => Instruction::CopyBack,
            _ => return None,
        })
    }
}

/// For tests: what is easier to read than numbers.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub const LOAD: u16 = code::LD | code::ABS;
    pub const IF_EQUAL: u16 = code::JMP | code::JEQ;
    pub const RETURN: u16 = code::RET;

    pub fn bytes(code: &[(u16, u8, u8, u32)]) -> Vec<u8> {
        let one = |&(code, yes, no, k): &(u16, u8, u8, u32)| {
            let mut raw = Vec::from(code.to_le_bytes());
            raw.extend([yes, no]);
            raw.extend(k.to_le_bytes());
            raw
        };
        code.iter().flat_map(one).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use proptest::prelude::*;
    use raw::{SECCOMP_RET_ALLOW as ALLOW, SECCOMP_RET_ERRNO as ERROR};

    fn filter(code: &[(u16, u8, u8, u32)]) -> Option<Filter> {
        Filter::new(&bytes(code))
    }

    #[test]
    fn a_filter_for_two_calls() {
        let first = filter(&[
            (LOAD, 0, 0, 4),
            (IF_EQUAL, 0, 5, X86_64),
            (LOAD, 0, 0, 0),
            (IF_EQUAL, 4, 0, 7),
            (IF_EQUAL, 0, 2, 9),
            // The second argument of call 9.
            (LOAD, 0, 0, 24),
            (IF_EQUAL, 1, 0, 5),
            (RETURN, 0, 0, ERROR | 1),
            (RETURN, 0, 0, ALLOW),
        ])
        .unwrap();
        let run = |number, second| first.run(&call(number, X86_64, 0, [0, second, 0, 0, 0, 0]));
        assert_eq!((run(7, 0), run(8, 0)), (ALLOW, ERROR | 1));
        assert_eq!((run(9, 5), run(9, 6)), (ALLOW, ERROR | 1));
        let may = [7, 8, 9].map(|number| first.may_allow(&any_call(number, X86_64)));
        assert_eq!(may, [true, false, true]);
        assert!(!first.may_allow(&any_call(7, I386)));
    }

    #[test]
    fn what_linux_refuses() {
        let end = (RETURN, 0, 0, ALLOW);
        assert!(filter(&[]).is_none());
        assert!(filter(&[end]).is_some());
        assert!(Filter::new(&[0; 7]).is_none());
        for refused in [
            (LOAD, 0, 0, 2),
            (LOAD, 0, 0, 64),
            // Out of the filter.
            (IF_EQUAL, 1, 0, 0),
            (IF_EQUAL, 0, 1, 0),
            (code::JMP, 0, 0, u32::MAX),
            // Nothing is there yet, and there is no such place.
            (code::LD | code::MEM, 0, 0, 0),
            (code::ST, 0, 0, 16),
            // By zero, and by all bits.
            (code::ALU | 0x30, 0, 0, 0),
            (code::ALU | 0x60, 0, 0, 32),
            // Half a word, relative to X, and a remainder.
            (LOAD | 0x08, 0, 0, 0),
            (code::LD | 0x40, 0, 0, 0),
            (code::ALU | 0x90, 0, 0, 1),
        ] {
            assert!(filter(&[refused, end]).is_none(), "{refused:x?}");
        }
        // No end.
        assert!(filter(&[end, (LOAD, 0, 0, 0)]).is_none());
        let long = alloc::vec![end; MAX_LENGTH + 1];
        assert!(filter(&long).is_none());
        assert!(filter(&long[1..]).is_some());
    }

    #[test]
    fn division_by_a_zero_ends_it() {
        let divide = filter(&[(code::ALU | 0x30 | code::X, 0, 0, 0), (RETURN, 0, 0, ALLOW)]);
        assert_eq!(divide.unwrap().run(&any_call(0, X86_64)), 0);
    }

    proptest! {
        /// Whatever a filter does with the arguments: a call that passed is one of which `may_allow` said so.
        #[test]
        fn nothing_passes_unexpectedly(
            code in prop::collection::vec((any::<u16>(), 0u8..4, 0u8..4, 0u32..64), 1..24),
            number in 0u32..8,
            arguments in any::<[u64; 6]>(),
        ) {
            // Only instructions that there are, so that most of these are filters.
            let known = [0x20, 0, 1, 0x60, 0x61, 2, 3, 4, 0xC, 0x14, 0x24, 0x34, 0x3C, 0x44, 0x54, 0x64, 0x74, 0xA4,
                0x84, 5, 0x15, 0x1D, 0x25, 0x35, 0x45, 6, 0x16, 7, 0x87];
            let mut code: Vec<_> = code.into_iter().map(|(code, yes, no, k)| {
                let code = known[code as usize % known.len()];
                let k = match code {
                    LOAD => k / 4 * 4,
                    5 => k % 4,
                    6 if k % 2 == 0 => ALLOW,
                    _ => k % 16,
                };
                (code, yes, no, k)
            }).collect();
            code.push((RETURN, 0, 0, ERROR));
            if let Some(filter) = filter(&code) {
                let answer = filter.run(&call(number, X86_64, 1 << 40, arguments));
                if lets_pass(answer) {
                    prop_assert!(filter.may_allow(&any_call(number, X86_64)));
                }
            }
        }
    }
}
