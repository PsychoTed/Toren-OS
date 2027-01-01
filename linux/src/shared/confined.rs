// SPDX-License-Identifier: MIT OR Apache-2.0

//! Processes that have locked themselves in for good, as Chromium's do before they show a page (ADR-0063).
//!
//! Nothing in such a process is trusted, the library included. It can use what it holds, and what others send it. It
//! cannot find a file, connect to a name, or do anything to a program that it did not start itself.

use super::group::{BadRequest, Group, HasOpenFiles, Process};
use super::memory::{Memory, is_in_memory};
use super::wire::{Call, FileAccess, Wire};
use crate::files::{Hold, Object, Open};
use crate::ram::ProgramTable;
use crate::system_files::{self, is_system};
use crate::{HostError, Metadata, Node, Passed, Target, Terminal};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// What a confined process may do with the contents of the files that it holds. Those that are not here it only holds.
#[derive(Clone, Default)]
pub(super) struct Files(BTreeMap<Node, Access>);

#[derive(Clone, Copy, Default)]
struct Access {
    read: bool,
    write: bool,
}

impl Files {
    fn allow(&mut self, file: Node, read: bool, write: bool) {
        let access = self.0.entry(file).or_default();
        access.read |= read;
        access.write |= write;
    }

    fn access(&self, file: Node) -> Access {
        self.0.get(&file).copied().unwrap_or_default()
    }

    pub fn may_map(&self, file: Node, writable: bool) -> bool {
        let access = self.access(file);
        access.read && (access.write || !writable)
    }

    /// A new file, which the process has made.
    pub fn made(&mut self, file: Node) {
        self.allow(file, true, true);
    }

    /// It gets no more than the sender had it open for.
    pub fn received(&mut self, passed: &[Passed]) {
        for Passed(open) in passed {
            if let Object::File(file) = open.object {
                self.allow(file, open.readable(), open.writable());
            }
        }
    }

    /// What a process has that was never started, and that gives back what it holds.
    pub fn take_back(&mut self, files: Files) {
        for (file, Access { read, write }) in files.0 {
            self.allow(file, read, write);
        }
    }

    /// Whether the process may send this. Whoever gets it believes what it says about itself.
    fn may_send(&self, open: &Open) -> bool {
        match open.object {
            Object::File(file) => {
                let access = self.access(file);
                (access.read || !open.readable()) && (access.write || !open.writable())
            }
            // Other files can be found from it, also by numbers in it that nobody has checked.
            Object::Folder(_) => false,
            _ => true,
        }
    }

    /// Forget what the process does not hold any more.
    pub fn keep_held(&mut self, holds: &BTreeMap<Hold, u32>) {
        self.0
            .retain(|file, _| holds.contains_key(&Hold::Node(*file)));
    }
}

/// What to do with a call of a confined process.
enum Verdict {
    Answer,
    /// The answer is this error.
    Refuse,
    /// It has no answer, and nothing happens.
    Ignore,
}

fn only_if(allowed: bool) -> Verdict {
    if allowed {
        Verdict::Answer
    } else {
        Verdict::Refuse
    }
}

/// `Err` for what no library asks for, as in [`Group::call`].
///
/// This has no `_`: whoever adds a call has to decide here.
fn judge(
    own: &Process,
    files: &Files,
    programs: &ProgramTable,
    pid: u32,
    call: &Call<'_>,
) -> Result<Verdict, BadRequest> {
    let holds = |file: Node| own.has(Hold::Node(file)).is_ok();
    let reads = |file: Node| only_if(holds(file) && files.access(file).read);
    let writes = |file: Node| only_if(holds(file) && files.access(file).write);
    let is_own = |other: u32| programs.descends(other, pid);
    let is_about_own =
        |node: Node| is_system(node) && !system_files::is_about_others(programs, pid, node);
    Ok(match call {
        // `/proc` tells it about itself.
        Call::Lookup { folder: node, .. }
        | Call::List { folder: node }
        | Call::ReadLink { link: node }
        | Call::Metadata { node }
        | Call::Hold(Hold::Node(node))
            if is_about_own(*node) =>
        {
            Verdict::Answer
        }

        // Finding files, and everything about names.
        Call::Lookup { .. }
        | Call::List { .. }
        | Call::ReadLink { .. }
        | Call::Create { .. }
        | Call::CreateLink { .. }
        | Call::AddName { .. }
        | Call::Remove { .. }
        | Call::Rename { .. }
        // For all files.
        | Call::Sync
        // Names of sockets, the window server, the bus and the sound server.
        | Call::Bind { .. }
        | Call::Connect { .. }
        // Pseudoterminals, but for those that it holds.
        | Call::CreatePair
        | Call::OpenPair { .. }
        // What others do with files.
        | Call::CreateWatcher
        // The graphics card, but for one that it holds.
        | Call::OpenCard
        | Call::Watch { .. }
        // Out of its own programs, or into another's group.
        | Call::SetGroup { .. } => Verdict::Refuse,
        // The terminal of all programs, events for those that watch files, and who gets a terminal's signals.
        Call::SetTerminal { .. } | Call::Happened(_) | Call::ChangePair { .. } => Verdict::Ignore,

        // Files that it has. An open file can be used with any, so each is looked at.
        Call::Metadata { node } => only_if(holds(*node)),
        Call::ReadFile { file, .. } | Call::ReadNext { file, .. } => reads(*file),
        Call::WriteFile { file, .. }
        | Call::WriteNext { file, .. }
        | Call::Append { file, .. }
        | Call::SetSize { file, .. }
        | Call::AddSeals { file, .. } => writes(*file),
        Call::SetPermissions { node, .. } | Call::SetModified { node, .. } => writes(*node),
        Call::Seals { file } | Call::Lock { file, .. } => only_if(holds(*file)),
        Call::Unlock { file, .. } if !holds(*file) => Verdict::Ignore,
        Call::FindLock { file, .. } if !holds(*file) => return Err(BadRequest),
        Call::Hold(Hold::Node(node)) if !holds(*node) => return Err(BadRequest),
        Call::WritePipe { passed, .. } => only_if(passed.iter().all(|p| files.may_send(&p.0))),
        Call::Listener { listener } => {
            own.has(Hold::Listener(*listener))?;
            Verdict::Answer
        }

        // A graphics card that it had open when it locked itself in, as the part of a browser that draws.
        Call::Capset { card }
        | Call::CreateBlob { card, .. }
        | Call::Blob { card, .. }
        | Call::CloseBlob { card, .. }
        | Call::Submit { card, .. } => only_if(own.has(Hold::Card(*card)).is_ok()),
        // The card can write to it.
        Call::ImportBlob { card, file } => only_if(
            own.has(Hold::Card(*card)).is_ok() && holds(*file) && files.may_map(*file, true),
        ),

        // Only itself and what it has started.
        Call::Send { target, .. } | Call::Session { of: target } => {
            only_if(match target {
                Target::Process(program) | Target::Thread { program, .. } => is_own(*program),
                Target::Group(_) | Target::Others => false,
            })
        }
        Call::Group { pid } => only_if(is_own(*pid)),
        Call::Ask { of, .. } => only_if(is_own(*of)),

        // These have other answers than errors.
        Call::Known { .. }
        | Call::HasPair { .. }
        | Call::PairOf { .. }
        | Call::Terminal
        | Call::Space
        | Call::Lost
        // Its own things, or what it holds, which is checked where they are answered.
        | Call::Root
        | Call::Hold(_)
        | Call::Release(_)
        | Call::Open { .. }
        | Call::OpenState { .. }
        | Call::SetOpenState { .. }
        | Call::MoveOn { .. }
        | Call::MoveBack { .. }
        | Call::Unlock { .. }
        | Call::FindLock { .. }
        | Call::CreatePipe { .. }
        | Call::PipeState { .. }
        | Call::Look(..)
        | Call::News
        | Call::ReadPipe { .. }
        | Call::Took { .. }
        | Call::Peek { .. }
        | Call::Shut { .. }
        | Call::NameWriters { .. }
        | Call::CreateCounter { .. }
        | Call::Counter { .. }
        | Call::Add { .. }
        | Call::Take { .. }
        | Call::SetTimer { .. }
        | Call::TakeRings { .. }
        | Call::Listen { .. }
        | Call::StopListening { .. }
        | Call::Accept { .. }
        | Call::Pair { .. }
        | Call::ReadPair { .. }
        | Call::WritePair { .. }
        | Call::NewSession
        | Call::EndWithParent { .. }
        | Call::Unwatch { .. }
        | Call::Watcher { .. }
        | Call::ReadEvents { .. }
        | Call::Parent
        | Call::Introduce { .. }
        | Call::NextLetter
        | Call::LetIn { .. }
        | Call::TakeAnswer { .. }
        | Call::Answer { .. }
        | Call::Reap { .. }
        | Call::Stop { .. }
        | Call::Borrow { .. }
        | Call::End { .. }
        | Call::Fork { .. }
        | Call::UndoFork { .. }
        | Call::MoveOut { .. }
        | Call::NewNumbers
        | Call::ThreadsEnded { .. }
        | Call::AreReady { .. }
        | Call::WakeMe
        | Call::CreateMemory { .. }
        | Call::Confine { .. }
        | Call::SharersAreConfined => Verdict::Answer,
    })
}

impl<F: HasOpenFiles, M: Memory> Group<F, M> {
    /// Answer the calls of a confined process that it may not make, and those with another answer for it. Returns
    /// the ones that are answered as for everybody.
    pub(super) fn answer_confined<'a>(
        &mut self,
        process: u32,
        pid: u32,
        call: Call<'a>,
        out: &mut Vec<u8>,
    ) -> Result<Option<Call<'a>>, BadRequest> {
        let own = self.processes.entry(process).or_default();
        // The memory of a card that it has.
        if let Call::Hold(Hold::Node(node)) = call
            && let Some(files) = &mut own.confined
            && own
                .holds
                .keys()
                .any(|hold| matches!(hold, Hold::Card(card) if self.cards.has_memory(*card, node)))
        {
            files.made(node);
            return Ok(Some(call));
        }
        let Some(files) = &own.confined else {
            return Ok(Some(call));
        };
        match judge(own, files, &self.programs, pid, &call)? {
            Verdict::Answer => {}
            Verdict::Refuse => {
                // All of these are answered with a `Result`, and its error does not depend on the type.
                Err::<(), _>(HostError::Denied).put(out);
                return Ok(None);
            }
            Verdict::Ignore => return Ok(None),
        }
        match call {
            Call::Known { pid: of } if !self.programs.descends(of, pid) => false.put(out),
            // Those that watch the file are not told: it can be any.
            Call::Open { flags, file: _ } => return Ok(Some(Call::Open { flags, file: None })),
            // It does not see that there are others.
            Call::Lookup { folder, name } => {
                let programs = &self.programs;
                let found = system_files::lookup(programs, pid, folder, name);
                if !found.is_ok_and(|node| system_files::is_about_others(programs, pid, node)) {
                    return Ok(Some(call));
                }
                Err::<(Node, Metadata), _>(HostError::NotFound).put(out);
            }
            Call::List { folder } => {
                let programs = &self.programs;
                let mut list = system_files::list(programs, folder);
                if let Ok(entries) = &mut list {
                    entries.retain(|e| !system_files::is_about_others(programs, pid, e.node));
                }
                list.put(out);
            }
            Call::HasPair { .. } => false.put(out),
            Call::PairOf { .. } => None::<u32>.put(out),
            Call::Terminal => Terminal::default().put(out),
            Call::Space => (0u64, 0u64).put(out),
            // They can be another program's.
            Call::Lost => {
                self.release_lost();
                Vec::<Passed>::new().put(out);
            }
            call => return Ok(Some(call)),
        }
        Ok(None)
    }

    /// If the process is confined: the host's files that it holds, and whether it may read and write each. Files that
    /// are only memory are not among them, nor those that it only holds.
    pub fn confined_files(&self, process: u32) -> Option<BTreeMap<Node, (bool, bool)>> {
        let own = self.processes.get(&process)?;
        let files = own.confined.as_ref()?.0.iter();
        let files = files.map(|(file, access)| (*file, (access.read, access.write)));
        let of_host = |file: Node| !is_in_memory(file) && !is_system(file);
        let usable = files.filter(|(file, (read, write))| {
            (*read || *write) && of_host(*file) && own.has(Hold::Node(*file)).is_ok()
        });
        Some(usable.collect())
    }

    /// From now on the process is confined, and so is every process that it starts. It has `files` for what is said
    /// there. If it was confined before, it keeps only what it had already.
    pub(super) fn confine(
        &mut self,
        process: u32,
        files: Vec<FileAccess>,
    ) -> Result<(), BadRequest> {
        let own = self.processes.entry(process).or_default();
        let mut now = Files::default();
        for FileAccess { file, read, write } in files {
            own.has(Hold::Node(file))?;
            let before = own.confined.as_ref().map(|files| files.access(file));
            let before = before.unwrap_or(Access {
                read: true,
                write: true,
            });
            now.allow(file, read && before.read, write && before.write);
        }
        own.confined = Some(now);
        Ok(())
    }
}
