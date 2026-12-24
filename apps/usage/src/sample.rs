// SPDX-License-Identifier: MIT OR Apache-2.0
//! From the kernel's totals (`sys_info`, docs/ABI.md "System information") to what was used in the last second.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use libtoren::sysinfo::Records;

/// Shares are in thousandths of the whole computer.
pub const WHOLE: u64 = 1000;

/// The kernel adds a tick to the thread that runs when the tick comes (100 a second).
const TICK_MS: u64 = 10;
const TICK_NS: u64 = TICK_MS * 1_000_000;

/// What a program is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Kernel,
    /// Started by the kernel, from Toren's own files.
    Toren,
    /// Started by another program, such as the shell. Its name is what that program said.
    Other,
    /// Its name is what the program itself says.
    Linux,
}

/// The kernel's name for every program that another program started, from the terminal for example. The name to show is
/// its label (ABI 0.74). Without one it is a row of its own, with its number.
const SPAWNED: &str = "spawned";

/// Every running copy of one program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    /// Empty for the kernel.
    pub name: String,
    /// Instead of a name: the process number, as `ps` shows it.
    pub number: Option<u64>,
    pub kind: Kind,
    pub copies: u64,
    pub threads: u64,
    /// Share of the processor.
    pub cpu: u64,
    /// Bytes.
    pub memory: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// Shares of the processor, and of each core.
    pub cpu: u64,
    pub cores: Vec<u64>,
    /// Bytes.
    pub used: u64,
    pub total: u64,
    /// Without the kernel's idle threads, which only stand for a core with nothing to do.
    pub threads: u64,
    /// The kernel is the first.
    pub programs: Vec<Program>,
}

impl Reading {
    /// Running processes; the kernel is none.
    pub fn processes(&self) -> u64 {
        let programs = self.programs.iter().filter(|p| p.kind != Kind::Kernel);
        programs.map(|program| program.copies).sum()
    }

    /// The share of the memory that `bytes` are.
    pub fn of_memory(&self, bytes: u64) -> u64 {
        share(bytes, self.total)
    }
}

/// `part` of `whole` in thousandths, at most all of it.
fn share(part: u64, whole: u64) -> u64 {
    let share = u128::from(part) * u128::from(WHOLE) / u128::from(whole.max(1));
    share.min(u128::from(WHOLE)) as u64
}

/// The processor time of every thread when it was last asked for.
#[derive(Default)]
pub struct Meter {
    /// Milliseconds by thread; the numbers of ended threads are not used again.
    before: BTreeMap<u64, u64>,
    ns: Option<u64>,
}

impl Meter {
    /// `memory` and `processes` are the answers of the two kinds, read at `ns`. The first reading has no processor
    /// use: the kernel counts from the start of each thread.
    pub fn read(&mut self, ns: u64, memory: &[u8], processes: &[u8]) -> Reading {
        let mut reading = Reading::default();
        let mut kernel_memory = 0;
        if let Some(sum) = Records::new(memory).find(|record| record.tag == 1) {
            reading.total = sum.u64(0);
            reading.used = reading.total.saturating_sub(sum.u64(8));
            kernel_memory = sum.u64(80);
        }

        // The kernel counts whole ticks. Rounded down to one, an idle core never seems to have done anything.
        let passed = self
            .ns
            .map(|before| ns.saturating_sub(before) / TICK_NS * TICK_MS);
        // Processor time by process, and what each core did not use.
        let mut spent: BTreeMap<u64, u64> = BTreeMap::new();
        let mut idle = Vec::new();
        let mut now = BTreeMap::new();
        let mut kernel_threads = 0;
        for thread in Records::new(processes).filter(|record| record.tag == 3) {
            let (id, process, ms) = (thread.u64(0), thread.u64(8), thread.u64(16));
            let last = self.before.get(&id).copied().unwrap_or(0);
            let delta = match passed {
                Some(_) => ms.saturating_sub(last),
                None => 0,
            };
            now.insert(id, ms);
            let core = thread.str(40, 32).strip_prefix("idle/");
            if process == 0
                && let Some(core) = core.and_then(|core| core.parse::<u64>().ok())
            {
                idle.push((core, delta));
                continue;
            }
            *spent.entry(process).or_default() += delta;
            reading.threads += 1;
            kernel_threads += u64::from(process == 0);
        }
        self.before = now;
        self.ns = Some(ns);

        idle.sort_unstable();
        let passed = passed.unwrap_or(0);
        let busy = |idle: u64| match passed {
            0 => 0,
            _ => WHOLE - share(idle, passed),
        };
        reading.cores = idle.iter().map(|(_, idle)| busy(*idle)).collect();
        let cores = idle.len().max(1) as u64;
        reading.cpu = reading.cores.iter().sum::<u64>() / cores;
        let whole = passed * cores;

        reading.programs.push(Program {
            name: String::new(),
            number: None,
            kind: Kind::Kernel,
            copies: 1,
            threads: kernel_threads,
            cpu: 0,
            memory: kernel_memory,
        });
        // Milliseconds until all copies are added.
        reading.programs[0].cpu = spent.get(&0).copied().unwrap_or(0);
        for process in Records::new(processes).filter(|record| record.tag == 2) {
            let (kind, name) = match (process.u32(20), process.str(24, 32)) {
                (1, _) => (Kind::Linux, process.str(56, 32)),
                (_, SPAWNED) => (Kind::Other, process.str(56, 32)),
                (_, name) => (Kind::Toren, name),
            };
            let number = name.is_empty().then_some(process.u64(0));
            let same = |p: &Program| p.kind == kind && p.name == name && p.number == number;
            let at = reading.programs.iter().position(same).unwrap_or_else(|| {
                reading.programs.push(Program {
                    name: name.into(),
                    number,
                    kind,
                    copies: 0,
                    threads: 0,
                    cpu: 0,
                    memory: 0,
                });
                reading.programs.len() - 1
            });
            let program = &mut reading.programs[at];
            program.copies += 1;
            program.threads += u64::from(process.u32(16));
            program.cpu += spent.get(&process.u64(0)).copied().unwrap_or(0);
            program.memory = program
                .memory
                .saturating_add(process.u64(8).saturating_mul(1024));
        }
        for program in &mut reading.programs {
            program.cpu = share(program.cpu, whole);
        }
        reading
    }
}
