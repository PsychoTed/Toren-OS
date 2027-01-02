// SPDX-License-Identifier: MIT OR Apache-2.0

use super::group::Group;
use super::memory::tests::{Bytes, ROOM, RingWords};
use super::ring::{WORDS, Words};
use super::wire::{AnswerEnd, Call, FileAccess, Wire};
use super::{BadRequest, Channel, Direct, FromProgram, HasOpenFiles, Member, SentFile, is_system};
use crate::files::{Hold, Object, Open};
use crate::ram::{OpenFiles, Tree};
use crate::*;
use core::sync::atomic::AtomicU64;
use linux_raw_sys::general as raw;
use proptest::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;

const PID: u32 = 7;

impl HasOpenFiles for Tree {
    fn open_files(&mut self) -> &mut OpenFiles {
        &mut self.opens
    }
}

/// A process of a group that is in the same program.
#[derive(Clone)]
struct Near(Rc<RefCell<Group<Tree, Bytes>>>, u32);

impl Channel for Near {
    fn call(&mut self, request: &[u8], answer: &mut Vec<u8>) {
        *answer = self.0.borrow_mut().call(self.1, request).unwrap();
    }

    type Direct = NearRing;

    fn join(&mut self, pipe: Pipe) -> Option<NearRing> {
        let mut group = self.0.borrow_mut();
        let (words, other) = group.join(self.1, pipe).ok()?;
        Some(NearRing(words.clone(), other))
    }
}

thread_local! {
    /// The processes that others have woken without the group.
    static WOKEN: RefCell<BTreeSet<u32>> = const { RefCell::new(BTreeSet::new()) };
}

/// The memory of a pipe, and the process at the other end.
struct NearRing(RingWords, Option<u32>);

impl Words for NearRing {
    fn words(&self) -> &[AtomicU64; WORDS] {
        self.0.words()
    }
}

impl Direct for NearRing {
    fn wake(&self) {
        WOKEN.with_borrow_mut(|woken| woken.extend(self.1));
    }

    fn leave(self) {}
}

fn group() -> Near {
    let group = Group::new(Tree::default(), PID, 1000);
    Near(Rc::new(RefCell::new(group)), 0)
}

/// One program takes all the shared memory that it can get. It is refused at some point, and the others go on.
#[test]
fn a_greedy_program() {
    let near = group();
    near.0.borrow_mut().set_capabilities(100);
    let mut parent = Member::new(near.clone(), PID);
    let (pid, process) = parent
        .fork(Vec::new(), Namespaces::default(), false)
        .unwrap();
    let mut child = Member::new(Near(near.0.clone(), process), pid);
    let take_all = |member: &mut Member<Near>| {
        let take = || {
            let file = member.create_memory(0, 0, 0).unwrap();
            member.write_file(file, 0, b"x").map(|_| file)
        };
        let mut got = Vec::new();
        let refused =
            core::iter::repeat_with(take).find_map(|file| file.map(|file| got.push(file)).err());
        assert_eq!(refused, Some(HostError::NoMemory));
        got
    };
    // 40 pieces next to the two processes and the room for more of them.
    let greedy = take_all(&mut child);
    assert_eq!(greedy.len(), 30);
    // What it holds, it can use.
    assert_eq!(child.write_file(greedy[0], 1, b"y"), Ok(1));
    let map = |process, file| {
        let mut group = near.0.borrow_mut();
        group
            .map_memory(process, file, 0, 1, true)
            .map(|_| ())
            .err()
    };
    let file = parent.create_memory(0, 0, 0).unwrap();
    assert_eq!(map(0, file), None);
    let too_much = child.create_memory(0, 0, 0).unwrap();
    assert_eq!(map(process, too_much), Some(HostError::NoMemory));
    assert!(near.0.borrow_mut().create_window_file(b"keys\0").is_ok());
    // When both have what they can get, there is still room for new processes, but not without end.
    take_all(&mut parent);
    let started = core::iter::repeat_with(|| parent.fork(Vec::new(), Namespaces::default(), false))
        .take_while(Result::is_ok);
    assert_eq!(started.count(), 10);
    assert_eq!(
        parent.fork(Vec::new(), Namespaces::default(), false),
        Err(HostError::NoMemory)
    );
    // What the greedy one had is free when it ends.
    near.0.borrow_mut().process_ended(process);
    assert!(
        parent
            .fork(Vec::new(), Namespaces::default(), false)
            .is_ok()
    );
    assert!(!take_all(&mut parent).is_empty());
}

/// A child that is taken back leaves nothing, whatever it and the program that it started have done.
#[test]
fn a_child_that_is_taken_back() {
    let near = group();
    let mut parent = Member::new(near.clone(), PID);
    let (pid, process) = parent
        .fork(Vec::new(), Namespaces::default(), false)
        .unwrap();
    let mut child = Member::new(Near(near.0.clone(), process), pid);
    let lock = |start| Lock {
        owner: LockOwner::Program,
        write: true,
        start,
        end: start + 1,
    };
    assert_eq!(child.lock(2, lock(0)), Ok(true));
    child.borrow(false).unwrap();
    assert_eq!(child.lock(2, lock(1)), Ok(true));
    child.flush();
    parent.undo_fork(pid);
    parent.flush();
    assert_eq!(near.0.borrow().places(), 1);
    assert!(near.0.borrow_mut().files().opens.is_empty());
}

fn request(pid: u32, call: &Call<'_>) -> Vec<u8> {
    let mut request = Vec::new();
    pid.put(&mut request);
    call.put(&mut request);
    request
}

/// Everything that the dead process held goes back, also what was on its way through its sockets, and its
/// parent hears of it.
#[test]
fn a_process_that_dies() {
    let near = group();
    let mut parent = Member::new(near.clone(), PID);
    let root = parent.root();
    let file = Files::create(&mut parent, root, b"file", Kind::File, 0o644).unwrap();
    let pipe = Pipes::create(&mut parent, Flow::Bytes).unwrap();
    // Like the library before `fork`, for one end of the pipe.
    let holds = vec![Hold::End(pipe, End::Write)];
    Pipes::hold(&mut parent, pipe, End::Write);
    let (pid, process) = parent.fork(holds, Namespaces::default(), false).unwrap();
    Pipes::release(&mut parent, pipe, End::Write);

    let mut child = Member::new(Near(near.0.clone(), process), pid);
    let (way, held) = (
        Pipes::create(&mut child, Flow::Bytes).unwrap(),
        child.open(0, None),
    );
    Files::hold(&mut child, file);
    let open = Open {
        object: Object::File(file),
        flags: 0,
        shared: held,
        listing: None,
        path: Vec::new(),
    };
    assert_eq!(child.write(way, b"x", &mut vec![Passed(open)]), Ok(Some(1)));
    Files::hold(&mut child, file);
    let grandchild = child.borrow(false).unwrap();
    Files::remove(&mut child, root, b"file").unwrap();
    let whole = Lock {
        owner: LockOwner::Program,
        write: true,
        start: 0,
        end: 1 << 63,
    };
    assert_eq!(child.lock(root, whole), Ok(true));
    assert!(!parent.is_ready(Source::PipeReadable(pipe)));
    assert!(near.0.borrow().sleeps(0) && !near.0.borrow().sleeps(process));

    near.0.borrow_mut().process_ended(process);
    assert_eq!(near.0.borrow_mut().woken(), [0]);
    assert_eq!(near.0.borrow_mut().signalled(), [0]);
    parent.woken();
    assert!(parent.is_ready(Source::PipeReadable(pipe)));
    assert!(parent.is_ready(Source::Unlocked(root, whole)));
    let killed = Status::Killed(9);
    assert_eq!(
        parent.reap(Children::Any, raw::WEXITED),
        Ok(Some((pid, News::Ended(killed))))
    );
    assert_eq!(parent.group(grandchild), Err(HostError::NotFound));
    Pipes::release(&mut parent, pipe, End::Read);
    parent.end(Status::Exit(0));
    let mut group = near.0.borrow_mut();
    assert_eq!((group.holds(0), group.files().held()), (0, 0));
    assert!(group.files().opens.is_empty() && !group.files().exists(file));
}

/// Counts the questions.
struct Counts(Near, Rc<Cell<usize>>);

impl Channel for Counts {
    fn call(&mut self, request: &[u8], answer: &mut Vec<u8>) {
        self.1.set(self.1.get() + 1);
        self.0.call(request, answer);
    }

    type Direct = NearRing;

    fn join(&mut self, pipe: Pipe) -> Option<NearRing> {
        self.0.join(pipe)
    }
}

/// The group is asked about something to wait for again only when something has changed, and about all of it at once.
#[test]
fn questions() {
    let near = group();
    let asked = Rc::new(Cell::new(0));
    let mut parent = Member::new(Counts(near.clone(), asked.clone()), PID);
    let [a, b] = [(); 2].map(|()| Pipes::create(&mut parent, Flow::Bytes).unwrap());
    let holds = vec![Hold::End(a, End::Write)];
    Pipes::hold(&mut parent, a, End::Write);
    let (pid, process) = parent.fork(holds, Namespaces::default(), false).unwrap();
    let mut child = Member::new(Near(near.0.clone(), process), pid);
    let sources = [
        Source::PipeReadable(a),
        Source::PipeReadable(b),
        Source::PipeWritable(b),
    ];
    let look = |parent: &mut Member<Counts>| {
        asked.set(0);
        parent.look(&sources);
        let ready = sources.map(|source| parent.is_ready(source));
        assert!(!parent.has_news());
        (ready, asked.get())
    };
    // Threads that wait for nothing that the group has: the host must not look again.
    child.look(&[]);
    assert_eq!(child.are_ready(&[]), []);
    assert!(!child.has_news());
    assert_eq!(look(&mut parent), ([false, false, true], 1));
    assert_eq!(look(&mut parent), ([false, false, true], 0));
    // Asking for something else changes nothing.
    parent.state(a);
    assert_eq!(look(&mut parent), ([false, false, true], 0));
    // What it does itself counts, with and without an answer.
    assert_eq!(parent.write(b, b"x", &mut Vec::new()), Ok(Some(1)));
    assert!(near.0.borrow_mut().woken().is_empty());
    assert_eq!(look(&mut parent), ([false, true, true], 0));
    Pipes::release(&mut parent, a, End::Write);
    assert_eq!(look(&mut parent), ([false, true, true], 1));
    // Another process does something: it is heard with the next answer, or when the group wakes this one.
    assert_eq!(child.write(a, b"y", &mut Vec::new()), Ok(Some(1)));
    parent.state(b);
    assert!(parent.has_news());
    assert_eq!(look(&mut parent), ([true, true, true], 0));
    assert!(near.0.borrow_mut().woken().is_empty());
    // It heard with the last answer how the pipe is now, so once more.
    assert_eq!(child.write(a, b"y", &mut Vec::new()), Ok(Some(1)));
    assert_eq!(near.0.borrow_mut().woken(), [0]);
    parent.woken();
    parent.look(&sources);
    // Not if everything that this one asked about is as it was.
    let c = Pipes::create(&mut child, Flow::Bytes).unwrap();
    assert_eq!(child.write(c, b"y", &mut Vec::new()), Ok(Some(1)));
    assert!(near.0.borrow_mut().woken().is_empty());
    assert_eq!(look(&mut parent), ([true, true, true], 0));
    let seen = parent.state(a).reader_changes;
    let changed = Source::PipeChanged(a, End::Read, seen);
    assert!(!parent.is_ready(changed));
    assert_eq!(child.write(a, b"y", &mut Vec::new()), Ok(Some(1)));
    assert_eq!(near.0.borrow_mut().woken(), [0]);
    assert!(near.0.borrow_mut().woken().is_empty());
    parent.woken();
    assert!(parent.is_ready(changed));
    assert_eq!(look(&mut parent), ([true, true, true], 0));
    // One that was ready is not any more, for whoever reads and for others, whom that does not wake.
    assert!(matches!(parent.read(a, &mut [0; 9]), Ok(Some(read)) if read.bytes == 3));
    assert_eq!(look(&mut parent), ([false, true, true], 0));
    // Who found nothing to read, or saw the count, has nothing to ask before it waits.
    assert!(matches!(parent.read(a, &mut [0; 9]), Ok(None)));
    let seen = Pipes::look(&mut parent, &[(a, End::Read)], &[], &[]).pipes[0].reader_changes;
    let changed = Source::PipeChanged(a, End::Read, seen);
    asked.set(0);
    parent.look(&[Source::PipeReadable(a), changed]);
    assert!(!parent.has_news() && !parent.is_ready(Source::PipeReadable(a)));
    assert!(!parent.is_ready(changed) && near.0.borrow().sleeps(0));
    assert_eq!(asked.get(), 0);
    assert_eq!(child.write(a, b"y", &mut Vec::new()), Ok(Some(1)));
    parent.look(&[sources[0], Source::PipeWritable(a)]);
    assert!(!parent.has_news() && parent.is_ready(sources[0]));
    // More than fit in one question.
    let many: Vec<Source> = (0..2500)
        .map(|seen| Source::PipeChanged(a, End::Read, seen))
        .collect();
    let now = parent.state(a).reader_changes as usize;
    parent.look(&many);
    asked.set(0);
    assert!(!parent.has_news() && !parent.is_ready(many[now]) && parent.is_ready(many[now + 1]));
    assert_eq!(asked.get(), 0);
}

/// Whoever waits for an empty pipe has to know whether it may.
#[test]
fn flags_without_a_question() {
    let near = group();
    let asked = Rc::new(Cell::new(0));
    let mut parent = Member::new(Counts(near.clone(), asked.clone()), PID);
    let open = parent.open(raw::O_RDWR, None);
    (0..2).for_each(|_| parent.hold_open(open));
    let holds = vec![Hold::Open(open)];
    let (pid, process) = parent.fork(holds, Namespaces::default(), false).unwrap();
    let mut child = Member::new(Near(near.0.clone(), process), pid);
    let questions = |parent: &mut Member<Counts>| {
        asked.set(0);
        (parent.open_flags(open), asked.get())
    };
    assert_eq!(questions(&mut parent), (raw::O_RDWR, 1));
    assert_eq!(questions(&mut parent), (raw::O_RDWR, 0));
    let mut set = |parent: &mut Member<Counts>, position, flags| {
        child.set_open_state(open, OpenState { position, flags });
        child.flush();
        for _ in near.0.borrow_mut().woken() {
            parent.woken();
        }
    };
    // Others read and write there.
    set(&mut parent, 5, raw::O_RDWR);
    assert_eq!(questions(&mut parent), (raw::O_RDWR, 0));
    assert_eq!(parent.open_state(open).position, 5);
    let flags = raw::O_RDWR | raw::O_NONBLOCK;
    set(&mut parent, 5, flags);
    assert_eq!(questions(&mut parent), (flags, 1));
    set(&mut parent, 5, raw::O_RDWR);
    assert_eq!(questions(&mut parent), (raw::O_RDWR, 1));
    let state = OpenState { position: 5, flags };
    parent.set_open_state(open, state);
    assert_eq!(parent.open_flags(open), flags);
    // Who lets go of it hears nothing about it.
    parent.release_open(open);
    parent.flush();
    set(&mut parent, 5, raw::O_RDWR);
    assert_eq!(parent.open_flags(open), raw::O_RDWR);
    parent.release_open(open);
    parent.flush();
    set(&mut parent, 5, flags);
    parent.look(&[]);
    assert!(!parent.has_news());
}

/// A server with one thread, which looks at everything that it waits for before it sleeps.
#[test]
fn many_that_are_quiet() {
    let asked = Rc::new(Cell::new(0));
    let mut server = Member::new(Counts(group(), asked.clone()), PID);
    let mut pipe = || Pipes::create(&mut server, Flow::Bytes).unwrap();
    let quiet: Vec<Source> = (0..200).map(|_| Source::PipeReadable(pipe())).collect();
    let mut turn = || {
        asked.set(0);
        server.look(&[]);
        assert!(!server.are_ready(&quiet).contains(&true));
        asked.get()
    };
    (0..9).for_each(|_| _ = turn());
    assert_eq!((0..200).map(|_| turn()).sum::<usize>(), 0);
}

/// As a server that waits with `epoll` for many pipes: what it needs to know comes with what it does.
#[test]
fn states_without_a_question() {
    let near = group();
    let asked = Rc::new(Cell::new(0));
    let mut server = Member::new(Counts(near.clone(), asked.clone()), PID);
    let pipe = Pipes::create(&mut server, Flow::Bytes).unwrap();
    let (pid, process) = server
        .fork(
            vec![Hold::End(pipe, End::Write)],
            Namespaces::default(),
            false,
        )
        .unwrap();
    let mut client = Member::new(Near(near.0.clone(), process), pid);
    near.0.borrow_mut().never_busy(pipe);
    let ends = [(pipe, End::Read)];
    let look = |server: &mut Member<Counts>| {
        asked.set(0);
        let state = Pipes::look(server, &ends, &[], &[]).pipes.remove(0);
        assert_eq!(state, server.state(pipe));
        (state.next, asked.get() - 1)
    };
    let changes = |server: &mut Member<Counts>| {
        let state = Pipes::look(server, &ends, &[], &[]).pipes.remove(0);
        Source::PipeChanged(pipe, End::Read, state.reader_changes)
    };
    let mut buf = [0; 9];
    let mut questions = 0;
    for _ in 0..40 {
        let quiet = changes(&mut server);
        assert!(!server.is_ready(quiet) && near.0.borrow().sleeps(0));
        assert_eq!(client.write(pipe, b"xy", &mut Vec::new()), Ok(Some(2)));
        assert_eq!(near.0.borrow_mut().woken(), [0]);
        server.woken();
        assert!(server.is_ready(quiet));
        let (next, more) = look(&mut server);
        assert_eq!(next, Some(2));
        questions += more;
        assert!(matches!(server.read(pipe, &mut buf[..1]), Ok(Some(_))));
        let (next, more) = look(&mut server);
        assert_eq!(next, Some(1));
        questions += more;
        assert!(matches!(server.read(pipe, &mut buf), Ok(Some(_))));
        // Something else in between.
        server.terminal();
        let (next, more) = look(&mut server);
        assert_eq!(next, None);
        questions += more;
    }
    // Of 120.
    assert!((1..15).contains(&questions), "{questions}");
    // It does not look any more, and is left alone after a while.
    let mut woken = 0;
    for _ in 0..40 {
        client.write(pipe, b"x", &mut Vec::new()).unwrap();
        woken += near.0.borrow_mut().woken().len();
        server.woken();
        server.are_ready(&[]);
    }
    assert!(woken < 20, "{woken}");
    // The end of the last writer is heard too.
    changes(&mut server);
    while !matches!(server.read(pipe, &mut buf), Ok(None)) {}
    let quiet = changes(&mut server);
    Pipes::release(&mut client, pipe, End::Write);
    client.flush();
    server.woken();
    assert!(server.is_ready(quiet));
    let state = Pipes::look(&mut server, &ends, &[], &[]).pipes.remove(0);
    assert!(!state.writers && server.state(pipe) == state);
}

/// `wait4` answers when the program ends, and its process is gone a moment later. In between it no longer shares the folder.
#[test]
fn a_helper_that_has_ended_shares_no_folder() {
    let near = group();
    let mut parent = Member::new(near.clone(), PID);
    let (pid, process) = parent
        .fork(Vec::new(), Namespaces::default(), true)
        .unwrap();
    let mut helper = Member::new(Near(near.0.clone(), process), pid);
    assert!(!parent.sharers_are_confined());
    helper.end(Status::Exit(0));
    assert!(parent.sharers_are_confined());
    near.0.borrow_mut().process_ended(process);
    assert!(parent.sharers_are_confined());
}

/// What comes with an answer is read without a question, and so is a pipe with nothing in it.
#[test]
fn reads_without_a_question() {
    let near = group();
    let asked = Rc::new(Cell::new(0));
    let mut server = Member::new(Counts(near.clone(), asked.clone()), PID);
    let to = Pipes::create(&mut server, Flow::Bytes).unwrap();
    let back = Pipes::create(&mut server, Flow::Bytes).unwrap();
    let holds = vec![Hold::End(to, End::Write), Hold::End(back, End::Read)];
    let (pid, process) = server.fork(holds, Namespaces::default(), false).unwrap();
    let questions = Rc::new(Cell::new(0));
    let there = Near(near.0.clone(), process);
    let mut client = Member::new(Counts(there, questions.clone()), pid);
    let wake = |server: &mut Member<Counts>, client: &mut Member<Counts>| {
        for woken in near.0.borrow_mut().woken() {
            if woken == 0 {
                &mut *server
            } else {
                &mut *client
            }
            .woken();
        }
    };
    let read = |member: &mut Member<Counts>, pipe, len| {
        let mut buf = [0; 9];
        let read = member.read(pipe, &mut buf[..len]).unwrap();
        read.map(|read| buf[..read.bytes].to_vec())
    };
    let nothing = &mut Vec::new();
    for round in 0..8 {
        // The server looks at the pipe and waits, as with epoll.
        let state = Pipes::look(&mut server, &[(to, End::Read)], &[], &[]).pipes[0];
        let quiet = Source::PipeChanged(to, End::Read, state.reader_changes);
        server.look(&[quiet]);
        assert!(!server.has_news());
        wake(&mut server, &mut client);
        asked.set(0);
        questions.set(0);
        assert_eq!(client.write(to, b"request", nothing), Ok(Some(7)));
        assert_eq!(read(&mut client, back, 9), None);
        client.look(&[Source::PipeReadable(back)]);
        wake(&mut server, &mut client);
        server.look(&[quiet]);
        assert_eq!(server.are_ready(&[quiet]), [true]);
        let state = Pipes::look(&mut server, &[(to, End::Read)], &[], &[]).pipes[0];
        assert_eq!(state.next, Some(7));
        // In parts, and then there is no more.
        assert_eq!(read(&mut server, to, 3), Some(b"req".to_vec()));
        assert_eq!(read(&mut server, to, 9), Some(b"uest".to_vec()));
        assert_eq!(read(&mut server, to, 9), None);
        server.flush_visible();
        assert_eq!(asked.get(), 1);
        assert_eq!(server.write(back, b"reply", nothing), Ok(Some(5)));
        wake(&mut server, &mut client);
        assert_eq!(read(&mut client, back, 9), Some(b"reply".to_vec()));
        assert_eq!(asked.get(), 2);
        // The first time it did not know yet.
        assert!(questions.get() == 2 || round == 0, "{}", questions.get());
        assert_eq!(near.0.borrow_mut().files().held(), 0);
    }
    // What was not read yet is there for a child too, and nothing twice.
    client.write(to, b"abcd", nothing).unwrap();
    wake(&mut server, &mut client);
    server.look(&[]);
    assert_eq!(read(&mut server, to, 1), Some(b"a".to_vec()));
    Pipes::hold(&mut server, to, End::Read);
    let holds = vec![Hold::End(to, End::Read)];
    let (pid, process) = server.fork(holds, Namespaces::default(), false).unwrap();
    let mut child = Member::new(Counts(Near(near.0.clone(), process), asked), pid);
    assert_eq!(read(&mut child, to, 2), Some(b"bc".to_vec()));
    assert_eq!(read(&mut server, to, 9), Some(b"d".to_vec()));
    // Before it sleeps, it says what it took.
    child.end(Status::Exit(0));
    client.write(to, b"more", nothing).unwrap();
    wake(&mut server, &mut client);
    Pipes::look(&mut server, &[(to, End::Read)], &[], &[]);
    server.look(&[]);
    assert_eq!(read(&mut server, to, 9), Some(b"more".to_vec()));
    server.flush();
    assert_eq!(client.state(to).bytes, 0);
}

/// A process that reads what another one writes, both without anything else to do.
fn reader_and_writer(near: &Near) -> (Member<Near>, Member<Near>, Pipe) {
    let mut reader = Member::new(near.clone(), PID);
    let pipe = Pipes::create(&mut reader, Flow::Bytes).unwrap();
    let holds = vec![Hold::End(pipe, End::Write)];
    let (pid, process) = reader.fork(holds, Namespaces::default(), false).unwrap();
    let writer = Member::new(Near(near.0.clone(), process), pid);
    (reader, writer, pipe)
}

/// After a while a program and its server ask the group nothing when they talk, and wake each other.
#[test]
fn talking_without_the_group() {
    let near = group();
    let asked = Rc::new(Cell::new(0));
    let mut server = Member::new(Counts(near.clone(), asked.clone()), PID);
    let to = Pipes::create(&mut server, Flow::Bytes).unwrap();
    let back = Pipes::create(&mut server, Flow::Bytes).unwrap();
    let door = server.bind(Address::Name(b"x".to_vec()), Flow::Bytes);
    let door = door.unwrap();
    let holds = vec![Hold::End(to, End::Write), Hold::End(back, End::Read)];
    let (pid, process) = server.fork(holds, Namespaces::default(), false).unwrap();
    let there = Near(near.0.clone(), process);
    let mut client = Member::new(Counts(there, asked.clone()), pid);
    let news = |member: &mut Member<Counts>, number| {
        if near.0.borrow_mut().woken().contains(&number) {
            member.woken();
        }
        WOKEN.with_borrow_mut(|woken| woken.remove(&number))
    };
    let mut buf = [0; 9];
    for round in 0..50 {
        asked.set(0);
        let seen = Pipes::look(&mut server, &[(to, End::Read)], &[], &[door]);
        let quiet = [
            Source::PipeChanged(to, End::Read, seen.pipes[0].reader_changes),
            Source::ListenerChanged(door, seen.listeners[0].changes),
        ];
        server.look(&quiet);
        assert_eq!(server.are_ready(&quiet), [false; 2]);
        assert_eq!(client.write(to, b"request", &mut Vec::new()), Ok(Some(7)));
        assert!(matches!(client.read(back, &mut buf), Ok(None)));
        client.look(&[Source::PipeReadable(back)]);
        let is_ready = client.is_ready(Source::PipeReadable(back));
        assert!(!is_ready);
        let woken = news(&mut server, 0);
        server.look(&quiet);
        assert_eq!(server.are_ready(&quiet), [true, false]);
        let read = server.read(to, &mut buf).unwrap().unwrap();
        assert_eq!(&buf[..read.bytes], b"request");
        assert_eq!(server.write(back, b"reply", &mut Vec::new()), Ok(Some(5)));
        let heard = news(&mut client, process);
        let read = client.read(back, &mut buf).unwrap().unwrap();
        assert_eq!(&buf[..read.bytes], b"reply");
        if round > 36 {
            assert!(woken && heard);
            assert_eq!(asked.get(), 0, "in round {round}");
        }
    }
    // Then one of them dies.
    client.write(to, b"last", &mut Vec::new()).unwrap();
    near.0.borrow_mut().process_ended(process);
    assert!(near.0.borrow_mut().woken().contains(&0));
    assert!(near.0.borrow().direct_is_empty());
    server.woken();
    let read = server.read(to, &mut buf).unwrap().unwrap();
    assert_eq!((&buf[..read.bytes], read.end), (&b"last"[..], false));
    let read = server.read(to, &mut buf).unwrap().unwrap();
    assert!(read.bytes == 0 && read.end);
    assert_eq!(
        server.write(back, b"x", &mut Vec::new()),
        Err(HostError::Broken)
    );
}

/// A program sends the end that writes to a server and keeps it too, as each thread of a Windows program in Wine does.
#[test]
fn the_reader_kept_the_other_end() {
    let near = group();
    let (mut reader, mut writer, pipe) = reader_and_writer(&near);
    Pipes::hold(&mut reader, pipe, End::Write);
    reader.flush();
    near.0.borrow_mut().make_busy(pipe);
    let write = |member: &mut Member<Near>, data: &[u8]| {
        assert_eq!(
            member.write(pipe, data, &mut Vec::new()),
            Ok(Some(data.len()))
        );
    };
    write(&mut writer, b"a");
    reader.state(pipe);
    assert!(near.0.borrow().is_direct(pipe));
    write(&mut writer, b"b");
    assert!(near.0.borrow().is_direct(pipe));
    // Two at once would write over each other there.
    write(&mut reader, b"c");
    assert!(!near.0.borrow().is_direct(pipe));
    write(&mut writer, b"d");
    let mut buf = [0; 9];
    let read = reader.read(pipe, &mut buf).unwrap().unwrap();
    assert_eq!(&buf[..read.bytes], b"abcd");
    // The one that wrote is not the only one for the reader's own write.
    near.0.borrow_mut().make_busy(pipe);
    write(&mut reader, b"e");
    assert!(near.0.borrow().direct_is_empty());
    // Nor with a third one.
    let holds = vec![Hold::End(pipe, End::Write)];
    Pipes::hold(&mut reader, pipe, End::Write);
    let (pid, process) = reader.fork(holds, Namespaces::default(), false).unwrap();
    let mut third = Member::new(Near(near.0.clone(), process), pid);
    near.0.borrow_mut().make_busy(pipe);
    write(&mut writer, b"f");
    assert!(near.0.borrow().direct_is_empty());
    write(&mut third, b"g");
}

/// A program whose threads wake each other through a pipe. After a while the group is not asked for that, and a child that gets
/// the ends finds all of it.
#[test]
fn talking_to_itself() {
    let near = group();
    let asked = Rc::new(Cell::new(0));
    let mut member = Member::new(Counts(near.clone(), asked.clone()), PID);
    let pipe = Pipes::create(&mut member, Flow::Bytes).unwrap();
    let mut buf = [0; 9];
    for round in 0..50 {
        asked.set(0);
        let seen = Pipes::look(&mut member, &[(pipe, End::Read)], &[], &[]).pipes[0];
        let quiet = Source::PipeChanged(pipe, End::Read, seen.reader_changes);
        // One thread sleeps, and another one writes. Then the host looks for the first.
        member.look(&[quiet]);
        assert!(!member.is_ready(quiet));
        assert!(matches!(member.read(pipe, &mut buf), Ok(None)));
        assert_eq!(member.write(pipe, b"wake", &mut Vec::new()), Ok(Some(4)));
        assert!(!member.has_news() || round < 40);
        member.look(&[quiet]);
        assert!(member.is_ready(quiet));
        let read = member.read(pipe, &mut buf).unwrap().unwrap();
        assert_eq!(&buf[..read.bytes], b"wake");
        if round > 36 {
            assert_eq!(asked.get(), 0, "in round {round}");
            assert!(near.0.borrow().is_direct(pipe));
            // It need not wake itself.
            assert!(WOKEN.with_borrow(|woken| !woken.contains(&0)));
        }
    }
    member.write(pipe, b"left", &mut Vec::new()).unwrap();
    let holds = vec![Hold::End(pipe, End::Read)];
    let (pid, process) = member.fork(holds, Namespaces::default(), false).unwrap();
    assert!(near.0.borrow().direct_is_empty());
    let mut child = Member::new(Near(near.0.clone(), process), pid);
    let read = child.read(pipe, &mut buf).unwrap().unwrap();
    assert_eq!(&buf[..read.bytes], b"left");
}

/// A confined process gets memory for a pipe that it has to itself, and for no other.
#[test]
fn a_confined_process_shares_memory_with_nobody() {
    let near = group();
    let mut member = Member::new(near.clone(), PID);
    member.confine(Vec::new());
    let pipe = Pipes::create(&mut member, Flow::Bytes).unwrap();
    let mut buf = [0; 9];
    let mut talk = |writer: &mut Member<Near>, other: Option<&mut Member<Near>>| {
        for _ in 0..50 {
            near.0.borrow_mut().make_busy(pipe);
            assert_eq!(writer.write(pipe, b"wake", &mut Vec::new()), Ok(Some(4)));
            writer.flush();
        }
        let reader = other.unwrap_or(writer);
        reader.woken();
        while matches!(reader.read(pipe, &mut buf), Ok(Some(_))) {}
        reader.flush();
    };
    talk(&mut member, None);
    assert!(near.0.borrow().is_direct(pipe));
    // Its copy is confined too, and has the other end.
    let holds = vec![Hold::End(pipe, End::Read)];
    let (pid, process) = member.fork(holds, Namespaces::default(), false).unwrap();
    let mut child = Member::new(Near(near.0.clone(), process), pid);
    assert!(near.0.borrow().direct_is_empty());
    for _ in 0..3 {
        talk(&mut member, Some(&mut child));
        assert!(near.0.borrow().direct_is_empty());
    }
    // A third one has the end that it writes to, too.
    Pipes::hold(&mut member, pipe, End::Write);
    let holds = vec![Hold::End(pipe, End::Write)];
    let (pid, process) = member.fork(holds, Namespaces::default(), false).unwrap();
    let mut third = Member::new(Near(near.0.clone(), process), pid);
    talk(&mut third, Some(&mut child));
    assert!(near.0.borrow().direct_is_empty());
}

proptest! {
    /// The same process writes and reads, in memory of its own, through the group, and on the way between. Nothing is lost, and
    /// after every call it knows whether a thread that sleeps can go on.
    #[test]
    fn a_pipe_inside_one_process(steps in proptest::collection::vec((0..12u8, 1..200usize), 0..150)) {
        let near = group();
        let mut member = Member::new(near.clone(), PID);
        let pipe = Pipes::create(&mut member, Flow::Bytes).unwrap();
        let mut there: VecDeque<u8> = VecDeque::new();
        let mut next = 0u8;
        for (what, len) in steps {
            let len = if len > 190 { len * 97 } else { len };
            let seen = Pipes::look(&mut member, &[(pipe, End::Read)], &[], &[]).pipes[0];
            let changed = Source::PipeChanged(pipe, End::Read, seen.reader_changes);
            let sources = [changed, Source::PipeReadable(pipe), Source::PipeWritable(pipe)];
            member.look(&sources);
            let mut wrote = false;
            match what {
                0..5 => {
                    let data: Vec<u8> = (0..len).map(|i| next.wrapping_add(i as u8)).collect();
                    if let Some(n) = member.write(pipe, &data, &mut Vec::new()).unwrap() {
                        next = next.wrapping_add(n as u8);
                        there.extend(&data[..n]);
                        wrote = true;
                    }
                }
                5..9 => {
                    let mut buf = vec![0; len];
                    let n = member.read(pipe, &mut buf).unwrap().map_or(0, |read| read.bytes);
                    prop_assert_eq!(n == 0, there.is_empty());
                    let expected: Vec<u8> = there.drain(..n).collect();
                    prop_assert_eq!(&buf[..n], &expected[..]);
                }
                9 | 10 => near.0.borrow_mut().make_busy(pipe),
                _ => {
                    let end = if len % 2 == 0 { End::Read } else { End::Write };
                    Pipes::hold(&mut member, pipe, end);
                    Pipes::release(&mut member, pipe, end);
                }
            }
            if near.0.borrow_mut().woken().contains(&0) {
                member.woken();
            }
            member.look(&sources);
            let expected = [wrote, !there.is_empty(), there.len() + 4096 <= 65536];
            let ready = member.are_ready(&sources);
            // Only a write changes the pipe for the end that reads. Looking again without a reason is allowed.
            prop_assert!(ready[0] || !expected[0]);
            prop_assert_eq!(&ready[1..], &expected[1..]);
        }
        near.0.borrow_mut().process_ended(0);
        prop_assert!(near.0.borrow().pipes_are_empty() && near.0.borrow().direct_is_empty());
    }
}

/// Firefox sends an open file among a hundred other messages, and that ends the memory each time.
#[test]
fn memory_that_was_used_much_is_there_again_soon() {
    let near = group();
    let (mut reader, mut writer, pipe) = reader_and_writer(&near);
    let mut buf = [0; 1000];
    let mut messages = |count: usize, until_direct: bool| {
        for n in 0..count {
            if until_direct && near.0.borrow().is_direct(pipe) {
                return n;
            }
            writer.write(pipe, &[7; 1000], &mut Vec::new()).unwrap();
            reader.state(pipe);
            assert_eq!(reader.read(pipe, &mut buf).unwrap().unwrap().bytes, 1000);
        }
        count
    };
    for _ in 0..5 {
        assert!(messages(1000, true) < 40);
        messages(20, false);
        near.0.borrow_mut().close_direct(pipe);
    }
    // Little went through it, so it takes longer each time.
    let mut last = 0;
    for _ in 0..4 {
        let n = messages(10_000, true);
        assert!(n > 2 * last && n < 10_000);
        last = n;
        near.0.borrow_mut().close_direct(pipe);
    }
}

/// Whoever writes nonsense in the memory of a pipe has nonsense in the pipe, and nothing else happens.
#[test]
fn nonsense_in_the_memory() {
    for (word, value) in [0, 1, 2, 8, 9, 16, 17]
        .into_iter()
        .flat_map(|word| [0, 1, 1 << 40, u64::MAX, 1 << 63, u64::MAX >> 1].map(|v| (word, v)))
    {
        let near = group();
        let (mut reader, mut writer, pipe) = reader_and_writer(&near);
        near.0.borrow_mut().make_busy(pipe);
        writer.write(pipe, b"abc", &mut Vec::new()).unwrap();
        reader.state(pipe);
        assert!(near.0.borrow().is_direct(pipe));
        let (words, other) = {
            let mut group = near.0.borrow_mut();
            let (words, other) = group.join(0, pipe).unwrap();
            (words.clone(), other)
        };
        assert_eq!(other, Some(1));
        words.0[word].store(value, core::sync::atomic::Ordering::SeqCst);
        let mut buf = vec![0; 99_999];
        for member in [&mut reader, &mut writer] {
            member.look(&[Source::PipeReadable(pipe), Source::PipeWritable(pipe)]);
            member.are_ready(&[Source::PipeReadable(pipe), Source::PipeWritable(pipe)]);
            assert!(member.state(pipe).bytes <= 65536);
        }
        let _ = writer.write(pipe, b"abc", &mut Vec::new());
        let _ = reader.read(pipe, &mut buf);
        writer.end(Status::Exit(0));
        near.0.borrow_mut().process_ended(1);
        reader.woken();
        while reader.read(pipe, &mut buf).unwrap().unwrap().bytes > 0 {}
        assert!(near.0.borrow().direct_is_empty());
    }
}

/// DOS-334: what a reader got ahead and took needs no room, although the group hears of that only later.
#[test]
fn room_for_what_was_taken() {
    let near = group();
    let (mut reader, mut writer, pipe) = reader_and_writer(&near);
    near.0.borrow_mut().never_busy(pipe);
    let mut write = |len| writer.write(pipe, &vec![7; len], &mut Vec::new()).unwrap();
    let mut buf = [0; 70_000];
    // The reader waits, so the next bytes come ahead.
    assert!(reader.read(pipe, &mut buf).unwrap().is_none());
    reader.look(&[Source::PipeReadable(pipe)]);
    reader.flush();
    assert_eq!(write(100), Some(100));
    assert_eq!(near.0.borrow_mut().woken(), [0]);
    reader.woken();
    assert!(reader.is_ready(Source::PipeReadable(pipe)));
    assert_eq!(
        reader.read(pipe, &mut buf[..47]).unwrap().unwrap().bytes,
        47
    );
    reader.flush_visible();
    // Without a word from the reader: all that Linux has room for.
    assert_eq!(write(65536 - 53), Some(65536 - 53));
    // There is an end to it: the 53 bytes that it has not taken yet need no room either.
    while write(1).is_some() {}
    assert_eq!(reader.state(pipe).bytes, 65536 + 53);
    // The room does not grow with that.
    for left in [65536, 53] {
        assert_eq!(reader.read(pipe, &mut buf).unwrap().unwrap().bytes, left);
    }
    assert_eq!(write(70_000), Some(65536));
}

/// A program looks at a pipe where nothing ever comes, together with one that is used all the time. Only what happens there needs questions.
#[test]
fn looking_at_a_quiet_pipe_again_needs_no_question() {
    let near = group();
    let asked = Rc::new(Cell::new(0));
    let mut reader = Member::new(Counts(near.clone(), asked.clone()), PID);
    let [quiet, busy] = [0; 2].map(|_| Pipes::create(&mut reader, Flow::Bytes).unwrap());
    let holds = [quiet, busy].map(|pipe| Hold::End(pipe, End::Write));
    let (pid, process) = reader
        .fork(holds.into(), Namespaces::default(), false)
        .unwrap();
    let mut writer = Member::new(Near(near.0.clone(), process), pid);
    near.0.borrow_mut().never_busy(quiet);
    near.0.borrow_mut().never_busy(busy);
    let ends = [(quiet, End::Read), (busy, End::Read)];
    let mut buf = [0; 100];
    for round in 0..20 {
        writer.write(busy, b"abc", &mut Vec::new()).unwrap();
        writer.flush();
        if near.0.borrow_mut().woken().contains(&0) {
            reader.woken();
        }
        // What came is heard of with the first question.
        let seen = Pipes::look(&mut reader, &ends, &[], &[]);
        assert_eq!(seen.pipes[0].next, None);
        assert_eq!(seen.pipes[1].bytes, 3);
        assert_eq!(reader.read(busy, &mut buf).unwrap().unwrap().bytes, 3);
        reader.flush_visible();
        asked.set(0);
        for _ in 0..5 {
            let seen = Pipes::look(&mut reader, &ends, &[], &[]);
            assert_eq!([seen.pipes[0].next, seen.pipes[1].next], [None; 2]);
            reader.flush_visible();
        }
        assert!(
            asked.get() <= usize::from(round == 0),
            "{round}: {}",
            asked.get()
        );
    }
    // It hears of the first thing that comes there, and of the end.
    writer.write(quiet, b"abc", &mut Vec::new()).unwrap();
    writer.flush();
    assert_eq!(near.0.borrow_mut().woken(), [0]);
    reader.woken();
    assert_eq!(Pipes::look(&mut reader, &ends, &[], &[]).pipes[0].bytes, 3);
    reader.read(quiet, &mut buf).unwrap();
    Pipes::look(&mut reader, &ends, &[], &[]);
    reader.flush();
    Pipes::release(&mut writer, quiet, End::Write);
    writer.flush();
    assert_eq!(near.0.borrow_mut().woken(), [0]);
    reader.woken();
    assert!(!Pipes::look(&mut reader, &ends, &[], &[]).pipes[0].writers);
}

/// Nobody waits for a file to be closed, unless it was locked or others have it too.
#[test]
fn closing_a_file_needs_no_question() {
    let near = group();
    let asked = Rc::new(Cell::new(0));
    let mut member = Member::new(Counts(near.clone(), asked.clone()), PID);
    let root = member.root();
    let file = Files::create(&mut member, root, b"file", Kind::File, 0o600).unwrap();
    let all = |owner| Lock {
        owner,
        write: true,
        start: 0,
        end: u64::MAX,
    };
    let open = |member: &mut Member<_>| {
        Files::hold(&mut *member, file);
        let open = member.open(0, None);
        member.flush_visible();
        asked.set(0);
        open
    };
    let close = |member: &mut Member<_>, open| {
        member
            .unlock(file, LockOwner::Program, 0, u64::MAX)
            .unwrap();
        member.release_open(open);
        Files::release(&mut *member, file);
        member.flush_visible();
        asked.get()
    };
    let first = open(&mut member);
    // It is mapped, and stays so when it is closed.
    Files::hold(&mut member, file);
    member.flush_visible();
    assert_eq!(close(&mut member, first), 0);
    Files::release(&mut member, file);
    member.flush_visible();
    assert_eq!(asked.get(), 0);
    member.flush();
    assert_eq!(asked.get(), 1);

    // There is an end to what waits.
    for _ in 0..200 {
        let next = open(&mut member);
        close(&mut member, next);
    }
    Files::hold(&mut member, file);
    for _ in 0..500 {
        Files::hold(&mut member, file);
        Files::release(&mut member, file);
        member.flush_visible();
    }
    assert!((1..50).contains(&asked.get()), "{}", asked.get());
    Files::release(&mut member, file);

    // Others have it.
    let shared = open(&mut member);
    member.hold_open(shared);
    let holds = vec![Hold::Open(shared)];
    let (pid, process) = member.fork(holds, Namespaces::default(), false).unwrap();
    asked.set(0);
    assert_eq!(close(&mut member, shared), 1);

    // Somebody can wait for the lock. Once it was locked, always.
    let whole = open(&mut member);
    assert_eq!(member.lock(file, all(LockOwner::Whole(whole))), Ok(true));
    asked.set(0);
    assert_eq!(close(&mut member, whole), 1);
    let again = open(&mut member);
    assert_eq!(close(&mut member, again), 1);
    let mut child = Member::new(Near(near.0.clone(), process), pid);
    assert_eq!(child.lock(file, all(LockOwner::Program)), Ok(true));
}

/// Who reads 4 KiB at a time asks once for what it reads in eight calls, and a short read still says that there is no more.
#[test]
fn what_is_read_in_small_pieces_comes_ahead() {
    let near = group();
    let asked = Rc::new(Cell::new(0));
    let mut reader = Member::new(Counts(near.clone(), asked.clone()), PID);
    let pipe = Pipes::create(&mut reader, Flow::Bytes).unwrap();
    let holds = vec![Hold::End(pipe, End::Write)];
    let (pid, process) = reader.fork(holds, Namespaces::default(), false).unwrap();
    let mut writer = Member::new(Near(near.0.clone(), process), pid);
    near.0.borrow_mut().never_busy(pipe);
    let data: Vec<u8> = (0..60_000u32).map(|i| (i % 251) as u8).collect();
    assert_eq!(writer.write(pipe, &data, &mut Vec::new()), Ok(Some(60_000)));
    asked.set(0);
    let (mut read, mut buf) = (Vec::new(), [0; 4096]);
    loop {
        let n = reader.read(pipe, &mut buf).unwrap().unwrap().bytes;
        read.extend_from_slice(&buf[..n]);
        reader.flush_visible();
        if n < buf.len() {
            break;
        }
    }
    assert!(read == data);
    assert!(asked.get() <= 3, "{}", asked.get());
    assert!(reader.read(pipe, &mut buf).unwrap().is_none());
    // With a file among the bytes, those before it come ahead, and it comes with its own.
    let other = Pipes::create(&mut writer, Flow::Bytes).unwrap();
    let object = Object::Pipe(other, End::Write);
    writer.write(pipe, &data[..9000], &mut Vec::new()).unwrap();
    let shared = writer.open(0, None);
    let mut passed = vec![Passed(Open {
        object,
        flags: 0,
        shared,
        listing: None,
        path: Vec::new(),
    })];
    writer.write(pipe, &data[..5000], &mut passed).unwrap();
    writer.flush();
    assert!(near.0.borrow_mut().woken().contains(&0));
    reader.woken();
    asked.set(0);
    for (len, files) in [(4096, 0), (4096, 0), (4096, 1), (1712, 0)] {
        let got = reader.read(pipe, &mut buf).unwrap().unwrap();
        assert_eq!((got.bytes, got.passed.len()), (len, files));
    }
    assert!(asked.get() <= 3, "{}", asked.get());
    // Who waits for room hears of it as soon as the reader has the first bytes.
    while writer
        .write(pipe, &data[..4096], &mut Vec::new())
        .unwrap()
        .is_some()
    {}
    writer.look(&[Source::PipeWritable(pipe)]);
    writer.flush();
    assert!(!writer.is_ready(Source::PipeWritable(pipe)));
    near.0.borrow_mut().woken();
    reader.woken();
    assert_eq!(reader.read(pipe, &mut buf).unwrap().unwrap().bytes, 4096);
    assert!(near.0.borrow_mut().woken().contains(&process));
    while reader.read(pipe, &mut buf).unwrap().is_some() {}
    reader.flush();
    near.0.borrow_mut().woken();
    writer.woken();
    // Read, and closed before anybody was told.
    writer.write(pipe, b"more", &mut Vec::new()).unwrap();
    writer.flush();
    reader.woken();
    assert_eq!(reader.read(pipe, &mut buf[..2]).unwrap().unwrap().bytes, 2);
    Pipes::release(&mut reader, pipe, End::Read);
    reader.flush();
    near.0.borrow_mut().woken();
}

proptest! {
    /// One process writes and one reads, in the memory that they share, out of it, and on the way between. Nothing is lost,
    /// and nobody sleeps who could go on.
    #[test]
    fn a_pipe_in_shared_memory(
        steps in proptest::collection::vec((0..16u8, 1..200usize), 0..150),
        both in any::<bool>(),
    ) {
        let near = group();
        WOKEN.with_borrow_mut(BTreeSet::clear);
        let (mut reader, mut writer, pipe) = reader_and_writer(&near);
        if both {
            // It has the other end too, as Wine's programs do, and writes seldom.
            Pipes::hold(&mut reader, pipe, End::Write);
            reader.flush();
        }
        let mut there: VecDeque<u8> = VecDeque::new();
        let mut next = 0u8;
        // What each of them sleeps for, if it does.
        let mut asleep: [Option<Source>; 2] = [None; 2];
        for (what, len) in steps {
            let mut wrote = false;
            let len = if len > 190 { len * 97 } else { len };
            match what {
                14 | 15 if !both || what == 15 && len % 4 != 0 => {}
                0..4 | 14 | 15 => {
                    let (who, member) = if what < 4 { (1, &mut writer) } else { (0, &mut reader) };
                    asleep[who] = None;
                    let data: Vec<u8> = (0..len).map(|i| next.wrapping_add(i as u8)).collect();
                    match member.write(pipe, &data, &mut Vec::new()).unwrap() {
                        Some(n) => {
                            next = next.wrapping_add(n as u8);
                            there.extend(&data[..n]);
                            wrote = true;
                        }
                        None => prop_assert!(there.len() + len > 65536),
                    }
                }
                4..7 => {
                    asleep[0] = None;
                    let mut buf = vec![0; len];
                    let n = reader.read(pipe, &mut buf).unwrap().map_or(0, |read| read.bytes);
                    prop_assert_eq!(n == 0, there.is_empty());
                    let expected: Vec<u8> = there.drain(..n).collect();
                    prop_assert_eq!(&buf[..n], &expected[..]);
                }
                7..11 => {
                    let (who, end) = if what < 9 { (0, End::Read) } else { (1, End::Write) };
                    let member = if who == 0 { &mut reader } else { &mut writer };
                    let state = Pipes::look(member, &[(pipe, end)], &[], &[]).pipes[0];
                    let source = match what {
                        7 => Source::PipeReadable(pipe),
                        10 => Source::PipeWritable(pipe),
                        _ => Source::PipeChanged(pipe, end, state.changes(end)),
                    };
                    member.look(&[source]);
                    let ready = member.is_ready(source);
                    match source {
                        Source::PipeReadable(_) => prop_assert_eq!(ready, !there.is_empty()),
                        // What the reader got ahead needs no room, whether it took that already or not.
                        Source::PipeWritable(_) => {
                            prop_assert!(ready || there.len() + 4096 > 65536);
                            prop_assert!(!ready || there.len() + 4096 <= 65536 + (32 << 10));
                        }
                        _ => prop_assert!(!ready),
                    }
                    member.flush();
                    asleep[who] = (!ready).then_some(source);
                    continue;
                }
                11 => near.0.borrow_mut().make_busy(pipe),
                12 => {
                    let member = if len % 2 == 0 { &mut reader } else { &mut writer };
                    let end = if len % 2 == 0 { End::Read } else { End::Write };
                    Pipes::hold(member, pipe, end);
                    Pipes::release(member, pipe, end);
                }
                _ => {
                    let mut buf = [0; 5];
                    let n = reader.peek(pipe, &mut buf);
                    prop_assert_eq!(n, there.len().min(5));
                    prop_assert!(there.iter().zip(&buf[..n]).all(|(a, b)| a == b));
                    prop_assert_eq!(reader.state(pipe).bytes, there.len());
                }
            }
            // As the host does before the program goes on, and when it is woken.
            let acted = match what {
                12 => len % 2,
                13 => 0,
                _ => 2,
            };
            for (who, member) in [&mut reader, &mut writer].into_iter().enumerate() {
                match asleep[who] {
                    None => member.flush_visible(),
                    // Another thread of it did this, and looks for the one that sleeps.
                    Some(source) if acted == who => {
                        member.look(&[source]);
                        if member.is_ready(source) {
                            asleep[who] = None;
                        }
                        member.flush();
                    }
                    Some(_) => {}
                }
            }
            let by_group = near.0.borrow_mut().woken();
            let directly = WOKEN.with_borrow_mut(core::mem::take);
            for (who, member) in [&mut reader, &mut writer].into_iter().enumerate() {
                let is_woken = by_group.contains(&(who as u32));
                if is_woken {
                    member.woken();
                }
                let Some(source) = asleep[who] else {
                    continue;
                };
                if is_woken || directly.contains(&(who as u32)) {
                    member.look(&[source]);
                    if member.is_ready(source) {
                        asleep[who] = None;
                    }
                } else {
                    // It sleeps on, so nothing may have happened that it waits for.
                    let ready = match source {
                        Source::PipeReadable(_) => !there.is_empty(),
                        Source::PipeWritable(_) => there.len() + 4096 <= 65536,
                        _ => wrote && who == 0,
                    };
                    prop_assert!(!ready, "{who} sleeps for {source:?}");
                }
            }
        }
        near.0.borrow_mut().process_ended(1);
        reader.woken();
        if both {
            Pipes::release(&mut reader, pipe, End::Write);
        }
        let (mut buf, mut rest) = (vec![0; 70_000], Vec::new());
        // One read gives 64 KiB at most.
        loop {
            let n = reader.read(pipe, &mut buf).unwrap().unwrap().bytes;
            rest.extend_from_slice(&buf[..n]);
            if n == 0 {
                break;
            }
        }
        prop_assert!(rest == there.into_iter().collect::<Vec<_>>());
        near.0.borrow_mut().process_ended(0);
        prop_assert!(near.0.borrow().pipes_are_empty() && near.0.borrow().direct_is_empty());
    }
}

proptest! {
    /// Several processes read and write one pipe, wait, and give its ends to each other. What is read is what a pipe
    /// in one place would give, whether it came ahead or not.
    #[test]
    fn a_pipe_is_one_pipe(steps in proptest::collection::vec((0..3usize, 0..11u8, 1..6usize), 0..80)) {
        let near = group();
        let mut first = Member::new(near.clone(), PID);
        let pipe = Pipes::create(&mut first, Flow::Bytes).unwrap();
        let mut members = vec![first];
        for _ in 0..2 {
            let ends = [End::Read, End::Write];
            ends.iter().for_each(|end| Pipes::hold(&mut members[0], pipe, *end));
            let holds = ends.map(|end| Hold::End(pipe, end)).to_vec();
            let (pid, process) = members[0].fork(holds, Namespaces::default(), false).unwrap();
            members.push(Member::new(Near(near.0.clone(), process), pid));
        }
        let (mut reads, mut writes) = ([true; 3], [true; 3]);
        // The changes that each writer knows of, and whether it has read since.
        let mut then: [Option<(Source, bool)>; 3] = [None; 3];
        let mut there: VecDeque<u8> = VecDeque::new();
        let mut next = 0u8;
        for (who, what, len) in steps {
            for woken in near.0.borrow_mut().woken() {
                if let Some(member) = members.get_mut(woken as usize) {
                    member.woken();
                }
            }
            let member = &mut members[who];
            match what {
                0..2 if writes[who] => {
                    let data: Vec<u8> = (0..len).map(|i| next.wrapping_add(i as u8)).collect();
                    next = next.wrapping_add(len as u8);
                    prop_assert_eq!(member.write(pipe, &data, &mut Vec::new()), Ok(Some(len)));
                    there.extend(data);
                }
                2..5 if reads[who] => {
                    let mut buf = [0; 9];
                    let read = member.read(pipe, &mut buf[..len]).unwrap();
                    // One read can give less than there is, but never nothing.
                    let n = read.map_or(0, |read| read.bytes);
                    prop_assert_eq!(n == 0, there.is_empty());
                    let expected: Vec<u8> = there.drain(..n).collect();
                    prop_assert_eq!(&buf[..n], &expected[..]);
                    if let Some((_, changed)) = then[who].as_mut() {
                        *changed |= n != 0;
                    }
                }
                9 if writes[who] => {
                    if let Some((quiet, changed)) = then[who].take() {
                        member.look(&[quiet]);
                        let ready = member.are_ready(&[quiet]);
                        // What another process took, it says before it sleeps or with its next question.
                        prop_assert!(!changed || ready == [true]);
                    }
                    let state = Pipes::look(member, &[(pipe, End::Write)], &[], &[]).pipes[0];
                    let quiet = Source::PipeChanged(pipe, End::Write, state.writer_changes);
                    member.look(&[quiet]);
                    then[who] = Some((quiet, false));
                }
                10 if writes[who] && writes.iter().filter(|writes| **writes).count() > 1 => {
                    Pipes::release(member, pipe, End::Write);
                    member.flush_visible();
                    (writes[who], then[who]) = (false, None);
                }
                5..7 if reads[who] => {
                    let state = Pipes::look(member, &[(pipe, End::Read)], &[], &[]).pipes[0];
                    prop_assert_eq!(state.bytes, there.len());
                    let quiet = Source::PipeChanged(pipe, End::Read, state.reader_changes);
                    member.look(&[quiet, Source::PipeReadable(pipe)]);
                    if what == 6 {
                        prop_assert_eq!(
                            member.are_ready(&[quiet, Source::PipeReadable(pipe)]),
                            [false, !there.is_empty()]
                        );
                    }
                }
                7 if reads[who] && reads.iter().filter(|reads| **reads).count() > 1 => {
                    Pipes::release(member, pipe, End::Read);
                    member.flush_visible();
                    reads[who] = false;
                }
                // The other one gets the end from this one, as over a socket.
                8 if reads[who] && !reads[(who + 1) % 3] => {
                    let shared = member.open(0, None);
                    let object = Object::Pipe(pipe, End::Read);
                    let socket = Pipes::create(member, Flow::Bytes).unwrap();
                    let open = Open { object, flags: 0, shared, listing: None, path: Vec::new() };
                    member.write(socket, b"x", &mut vec![Passed(open)]).unwrap();
                    reads[who] = false;
                    Pipes::hold(member, socket, End::Read);
                    let holds = vec![Hold::End(socket, End::Read)];
                    let (pid, process) = member.fork(holds, Namespaces::default(), false).unwrap();
                    let mut new = Member::new(Near(near.0.clone(), process), pid);
                    let passed = new.read(socket, &mut [0]).unwrap().unwrap().passed;
                    prop_assert_eq!(passed.len(), 1);
                    // It reads all that is there, and goes.
                    let mut buf = [0; 900];
                    let n = new.read(pipe, &mut buf).unwrap().map_or(0, |read| read.bytes);
                    let expected: Vec<u8> = there.drain(..n).collect();
                    prop_assert_eq!(&buf[..n], &expected[..]);
                    prop_assert!(there.is_empty());
                    new.end(Status::Exit(0));
                    near.0.borrow_mut().process_ended(process);
                }
                _ => {}
            }
            if reads == [false; 3] {
                break;
            }
        }
    }
}

/// A process that looks at the socket that it writes to, again and again, asks only when something has changed.
#[test]
fn the_state_of_what_one_writes_to() {
    let near = group();
    let asked = Rc::new(Cell::new(0));
    let mut writer = Member::new(Counts(near.clone(), asked.clone()), PID);
    let pipe = Pipes::create(&mut writer, Flow::Bytes).unwrap();
    let holds = vec![Hold::End(pipe, End::Read)];
    let (pid, process) = writer.fork(holds, Namespaces::default(), false).unwrap();
    let mut reader = Member::new(Near(near.0.clone(), process), pid);
    near.0.borrow_mut().never_busy(pipe);
    let look = |writer: &mut Member<Counts>| writer.look_at(pipe, End::Write);
    look(&mut writer);
    asked.set(0);
    for _ in 0..40 {
        let before = look(&mut writer);
        assert_eq!(writer.write(pipe, b"xy", &mut Vec::new()), Ok(Some(2)));
        let after = look(&mut writer);
        assert_eq!(after.room, before.room - 2);
        assert_eq!(after, look(&mut writer));
        assert!(!writer.is_ready(Source::PipeChanged(pipe, End::Write, after.writer_changes)));
        // It knew that there was no more to read.
        if near.0.borrow_mut().woken().contains(&process) {
            reader.woken();
        }
        assert!(reader.read(pipe, &mut [0; 9]).unwrap().is_some());
        reader.flush();
        assert_eq!(near.0.borrow_mut().woken(), [0]);
        writer.woken();
        assert_eq!(look(&mut writer).room, before.room);
    }
    // The writes, one after each time that it was woken, and a few more, of 160 looks.
    assert!((80..95).contains(&asked.get()), "{}", asked.get());
    // The end of the last reader is heard too.
    reader.end(Status::Exit(0));
    near.0.borrow_mut().process_ended(process);
    assert_eq!(near.0.borrow_mut().woken(), [0]);
    writer.woken();
    assert!(!look(&mut writer).readers);
}

proptest! {
    /// Several processes write to one pipe or socket and give the end to each other. Whatever each of them knows without
    /// asking is what a question would tell.
    #[test]
    fn a_writer_knows_what_a_question_tells(
        flow in 0..3usize,
        steps in proptest::collection::vec((0..3usize, 0..12u8, 1..40_000usize), 0..80),
    ) {
        let near = group();
        let mut first = Member::new(near.clone(), PID);
        let flow = [Flow::Bytes, Flow::Messages, Flow::Datagrams][flow];
        let pipe = Pipes::create(&mut first, flow).unwrap();
        near.0.borrow_mut().never_busy(pipe);
        let mut members = vec![first];
        for _ in 0..2 {
            Pipes::hold(&mut members[0], pipe, End::Read);
            let holds = vec![Hold::End(pipe, End::Read)];
            let (pid, process) = members[0].fork(holds, Namespaces::default(), false).unwrap();
            members.push(Member::new(Near(near.0.clone(), process), pid));
        }
        let mut writes = [true, false, false];
        for (who, what, len) in steps {
            let member = &mut members[who];
            match what {
                0..3 if writes[who] => drop(member.write(pipe, &vec![7; len], &mut Vec::new())),
                3..6 => drop(member.read(pipe, &mut vec![0; len]).unwrap()),
                // The next one gets the end too, as over a socket.
                6 | 7 if writes[who] && !writes[(who + 1) % 3] => {
                    let to = (who + 1) % 3;
                    let shared = member.open(0, None);
                    let object = Object::Pipe(pipe, End::Write);
                    let socket = Pipes::create(member, Flow::Bytes).unwrap();
                    let open = Open { object, flags: 0, shared, listing: None, path: Vec::new() };
                    if what == 6 {
                        Pipes::hold(member, pipe, End::Write);
                    } else {
                        writes[who] = false;
                    }
                    member.write(socket, b"x", &mut vec![Passed(open)]).unwrap();
                    Pipes::hold(member, socket, End::Read);
                    Pipes::hold(member, pipe, End::Read);
                    let holds = [socket, pipe].map(|pipe| Hold::End(pipe, End::Read)).to_vec();
                    let (pid, process) = member.fork(holds, Namespaces::default(), false).unwrap();
                    let mut new = Member::new(Near(near.0.clone(), process), pid);
                    let passed = new.read(socket, &mut [0]).unwrap().unwrap().passed;
                    prop_assert_eq!(passed.len(), 1);
                    // It takes the place of the one that was there.
                    let mut old = std::mem::replace(&mut members[to], new);
                    old.flush();
                    writes[to] = true;
                }
                8 if writes[who] && writes.iter().filter(|writes| **writes).count() > 1 => {
                    Pipes::release(member, pipe, End::Write);
                    writes[who] = false;
                }
                9 if len < 2_000 && writes[who] => Pipes::shut(member, pipe, End::Write),
                _ => {}
            }
            for member in &mut members {
                member.flush_visible();
            }
            for woken in near.0.borrow_mut().woken() {
                let mut members = members.iter_mut();
                if let Some(member) = members.find(|m| m.channel().1 == woken) {
                    member.woken();
                }
            }
            for (member, writes) in members.iter_mut().zip(writes) {
                if writes {
                    let known = member.look_at(pipe, End::Write);
                    let mut now = near.0.borrow_mut().state(pipe);
                    // What went ahead to a reader leaves room, and nobody is told.
                    prop_assert!(known.room <= now.room && now.room - known.room <= 32 << 10);
                    now.room = known.room;
                    prop_assert_eq!(known, now);
                }
            }
        }
    }
}

/// A child that borrowed the process and got its own leaves nothing of what it was told to the parent.
#[test]
fn what_a_borrower_was_told() {
    let near = group();
    let mut parent = Member::new(near.clone(), PID);
    let pid = parent.borrow(false).unwrap();
    let children = Source::Child(Children::Any, raw::WEXITED);
    // It has none, and need not wait.
    assert!(parent.is_ready(children));
    let process = parent.move_out(Vec::new()).unwrap();
    parent.give_back(None);
    let mut child = Member::new(Near(near.0.clone(), process), pid);
    parent.flush();
    assert!(!parent.is_ready(children));
    child.end(Status::Exit(3));
    assert_eq!(near.0.borrow_mut().woken(), [0]);
    parent.woken();
    assert!(parent.is_ready(children));
}

#[test]
fn a_child_that_is_not_started() {
    let near = group();
    let mut parent = Member::new(near.clone(), PID);
    let open = parent.open(0, None);
    parent.hold_open(open);
    let (child, process) = parent
        .fork(vec![Hold::Open(open)], Namespaces::default(), false)
        .unwrap();
    assert_eq!(
        (near.0.borrow().holds(0), near.0.borrow().holds(process)),
        (1, 1)
    );
    parent.undo_fork(child);
    parent.release_open(open);
    parent.release_open(open);
    assert_eq!(
        parent.reap(Children::Any, raw::WEXITED),
        Err(HostError::NotFound)
    );
    assert_eq!(near.0.borrow().holds(0), 0);
}

/// A position is with the process until somebody else has the open file too.
#[test]
fn positions() {
    let near = group();
    let mut parent = Member::new(near.clone(), PID);
    let root = parent.root();
    let file = Files::create(&mut parent, root, b"a", Kind::File, 0o644).unwrap();
    let [kept, sent] = [parent.open(0, None), parent.open(0, None)];
    assert_eq!(parent.write_next(kept, file, b"abcdef"), Ok(6));
    let mut buf = [0; 4];
    assert_eq!(parent.read_next(sent, file, &mut buf[..2]), Ok(2));
    let shared = |open| near.0.borrow_mut().files().open_state(open).position;
    assert_eq!((shared(kept), shared(sent)), (0, 0));

    let pipe = Pipes::create(&mut parent, Flow::Bytes).unwrap();
    Files::hold(&mut parent, file);
    parent.hold_open(sent);
    let message = Open {
        object: Object::File(file),
        flags: 0,
        shared: sent,
        listing: None,
        path: Vec::new(),
    };
    let written = parent.write(pipe, b"x", &mut vec![Passed(message)]);
    assert_eq!(written, Ok(Some(1)));
    assert_eq!((shared(kept), shared(sent)), (0, 2));

    parent.hold_open(kept);
    let (pid, process) = parent
        .fork(vec![Hold::Open(kept)], Namespaces::default(), false)
        .unwrap();
    assert_eq!(shared(kept), 6);
    let mut child = Member::new(Near(near.0.clone(), process), pid);
    assert_eq!(child.write_next(kept, file, b"gh"), Ok(2));
    assert_eq!(parent.open_state(kept).position, 8);
    let state = OpenState {
        position: 5,
        flags: 0,
    };
    parent.set_open_state(kept, state);
    parent.flush();
    assert_eq!(child.read_next(kept, file, &mut buf), Ok(3));
    assert_eq!(&buf[..3], b"fgh");

    // Who reads the file itself moves the position first, up to the end and not back from beyond it.
    parent.set_open_state(kept, state);
    parent.flush();
    assert_eq!(child.move_on(kept, 2, 8), (5, 2));
    assert_eq!(parent.move_on(kept, 9, 8), (7, 1));
    assert_eq!(child.move_on(kept, 9, 8), (8, 0));
    assert_eq!(parent.move_on(kept, 9, 3), (8, 0));
    assert_eq!(child.open_state(kept).position, 8);

    // A call of several steps takes its part, and gives back what it did not need if nobody has gone on from there.
    let len = super::group::MAX_PIECE as u64 + 1;
    assert_eq!(child.take(kept, len - 1, u64::MAX), None);
    assert_eq!(child.take(kept, len, u64::MAX), Some((8, 8 + len)));
    assert_eq!(parent.take(kept, len, len + 20), Some((8 + len, len + 20)));
    child.give_back_position(kept, 8 + len, 9);
    child.flush();
    assert_eq!(parent.open_state(kept).position, len + 20);
    parent.give_back_position(kept, len + 20, len + 10);
    parent.flush();
    assert_eq!(child.open_state(kept).position, len + 10);
}

/// The last one who has an open file keeps the position itself again, until it gives the file away.
#[test]
fn a_position_comes_back() {
    let near = group();
    let asked = Rc::new(Cell::new(0));
    let mut parent = Member::new(Counts(near.clone(), asked.clone()), PID);
    let open = parent.open(raw::O_RDWR, None);
    let fork = |parent: &mut Member<Counts>| {
        parent.hold_open(open);
        let holds = vec![Hold::Open(open)];
        let (pid, process) = parent.fork(holds, Namespaces::default(), false).unwrap();
        Member::new(Near(near.0.clone(), process), pid)
    };
    let mut child = fork(&mut parent);
    let at = |position| OpenState {
        position,
        flags: raw::O_RDWR,
    };
    parent.set_open_state(open, at(3));
    parent.flush();
    // Two hold it, one of them twice.
    child.hold_open(open);
    assert_eq!(child.open_state(open), at(3));
    assert_eq!(child.own_position(open), None);
    parent.release_open(open);
    parent.flush();
    assert_eq!(child.move_on(open, 4, 6), (3, 3));
    assert_eq!(child.own_position(open), Some(&mut 6));
    child.release_open(open);
    child.set_open_state(open, at(1));
    assert_eq!(child.open_state(open), at(1));

    // The same, asked for otherwise, and given away once more.
    let mut parent = Member::new(Counts(near.clone(), asked.clone()), PID);
    let open = parent.open(raw::O_RDWR, None);
    let fork = |parent: &mut Member<Counts>| {
        parent.hold_open(open);
        let holds = vec![Hold::Open(open)];
        let (pid, process) = parent.fork(holds, Namespaces::default(), false).unwrap();
        Member::new(Near(near.0.clone(), process), pid)
    };
    let mut child = fork(&mut parent);
    child.release_open(open);
    child.flush();
    assert_eq!(parent.open_state(open), at(0));
    asked.set(0);
    for position in 0..9 {
        parent.set_open_state(open, at(position));
        assert_eq!(parent.open_state(open), at(position));
        assert_eq!(parent.open_flags(open), raw::O_RDWR);
    }
    assert_eq!(asked.get(), 0);
    let mut child = fork(&mut parent);
    assert_eq!(child.open_state(open), at(8));
    child.set_open_state(open, at(2));
    child.flush();
    assert_eq!(parent.open_state(open), at(2));
}

/// Abstract names of sockets belong to a namespace for the network, which copies share.
#[test]
fn names_in_another_network() {
    let near = group();
    let mut parent = Member::new(near.clone(), PID);
    let network = Namespaces {
        network: true,
        ..Namespaces::default()
    };
    let fork = |of: &mut Member<Near>, new| {
        let (pid, process) = of.fork(Vec::new(), new, false).unwrap();
        Member::new(Near(near.0.clone(), process), pid)
    };
    let mut inside = fork(&mut parent, network);
    let mut copy = fork(&mut inside, Namespaces::default());
    let mut other = fork(&mut inside, network);
    let name = || Address::Name(b"x".into());
    for member in [&mut parent, &mut inside, &mut other] {
        assert!(member.bind(name(), Flow::Bytes).is_ok());
    }
    assert_eq!(copy.bind(name(), Flow::Bytes), Err(HostError::Exists));
    // Not even with the name that the group makes of it.
    let long = Address::Name(vec![0; 109]);
    let call = Call::Bind {
        address: long,
        flow: Flow::Bytes,
    };
    let answer = near.0.borrow_mut().call(0, &request(PID, &call));
    assert_eq!(answer, Err(BadRequest));
}

/// One process cannot touch what another one has, or act as another program.
#[test]
fn what_belongs_to_others() {
    let near = group();
    let mut parent = Member::new(near.clone(), PID);
    let pipe = Pipes::create(&mut parent, Flow::Bytes).unwrap();
    let open = parent.open(0, None);
    let listener = parent
        .bind(Address::Name(b"x".into()), Flow::Bytes)
        .unwrap();
    let (pid, process) = parent
        .fork(Vec::new(), Namespaces::default(), false)
        .unwrap();
    let peer = Peer::default();
    for call in [
        Call::Hold(Hold::End(pipe, End::Read)),
        Call::Release(Hold::Open(open)),
        Call::ReadPipe { pipe, len: 1 },
        Call::PipeState { pipe },
        Call::Look(vec![(pipe, End::Read)], vec![], vec![]),
        Call::Look(vec![], vec![1], vec![]),
        Call::OpenState { open },
        Call::Listen {
            listener,
            backlog: 1,
            peer,
        },
        Call::AreReady {
            sources: vec![Source::PipeReadable(pipe)],
        },
        Call::Fork {
            holds: vec![Hold::Open(open)],
            first: false,
            network: false,
            folder: false,
        },
        Call::UndoFork { child: pid },
    ] {
        let answer = near.0.borrow_mut().call(process, &request(pid, &call));
        assert_eq!(answer, Err(BadRequest), "{call:?}");
    }
    let as_parent = near
        .0
        .borrow_mut()
        .call(process, &request(PID, &Call::Parent));
    assert_eq!(as_parent, Err(BadRequest));
}

/// Each of the host's servers hears only of its own programs, and knows who they are.
#[test]
fn servers() {
    let near = group();
    let mut program = Member::new(near.clone(), PID);
    for server in [Server::Windows, Server::Bus] {
        near.0.borrow_mut().serve(server).unwrap();
    }
    let from = Peer {
        program: PID,
        ..Peer::default()
    };
    let connected = program.connect(&Address::Server(Server::Bus), Flow::Bytes, from);
    assert!(matches!(connected, Ok(Connect::Done(_))) && program.has_servers());
    let group = &mut near.0.borrow_mut();
    assert!(!group.has_news(Server::Windows) && group.has_news(Server::Bus));
    assert!(group.accept_for(Server::Windows).is_none());
    let served = group.accept_for(Server::Bus).unwrap();
    assert_eq!(served.program(), PID);
    group.disconnect(served);
    assert!(!group.has_news(Server::Bus));
}

/// The window server is the host's: a program connects to it, passes a file in memory, and is woken by it.
#[test]
fn windows() {
    let near = group();
    let mut program = Member::new(near.clone(), PID);
    let connect = |program: &mut Member<Near>| {
        program.connect(
            &Address::Server(Server::Windows),
            Flow::Bytes,
            Peer::default(),
        )
    };
    assert_eq!(connect(&mut program), Err(HostError::NotFound));
    near.0.borrow_mut().serve(Server::Windows).unwrap();
    assert!(!near.0.borrow_mut().has_news(Server::Windows));
    let bind = Call::Bind {
        address: Address::Server(Server::Windows),
        flow: Flow::Bytes,
    };
    let answer = near.0.borrow_mut().call(0, &request(PID, &bind));
    assert_eq!(answer, Err(BadRequest));

    let Ok(Connect::Done(connection)) = connect(&mut program) else {
        panic!("not connected");
    };
    assert!(near.0.borrow_mut().has_news(Server::Windows));
    let server = near.0.borrow_mut().accept_for(Server::Windows).unwrap();
    assert!(near.0.borrow_mut().accept_for(Server::Windows).is_none());
    let root = program.root();
    let on_disk = Files::create(&mut program, root, b"file", Kind::File, 0o644).unwrap();
    Files::hold(&mut program, on_disk);
    let file = program.create_memory(0o600, 0, 0).unwrap();
    program.set_size(file, 5000).unwrap();
    let mut passed = [on_disk, file]
        .map(|node| {
            Passed(Open {
                object: Object::File(node),
                flags: 0,
                shared: program.open(0, None),
                listing: None,
                path: Vec::new(),
            })
        })
        .to_vec();
    assert_eq!(
        program.write(connection.send, b"hello", &mut passed),
        Ok(Some(5))
    );
    program.flush();
    {
        let mut group = near.0.borrow_mut();
        assert!(group.has_news(Server::Windows) && !group.has_news(Server::Windows));
        let mut buf = [0; 100];
        let mut noted = Vec::new();
        let received = group.receive_noting(&server, &mut buf, |file| noted.push(file));
        let FromProgram::Data(5, files) = received else {
            panic!("{received:?}");
        };
        assert_eq!(noted, [Some(on_disk), None]);
        assert!(matches!(files[..], [None, Some(SentFile::Memory(own))] if own == file));
        let nothing = group.receive_from(&server, &mut buf);
        assert!(matches!(nothing, FromProgram::Nothing));
        // Without memory, but it looks at the size first.
        ROOM.set(0);
        let too_long = group
            .map_sent_file(&SentFile::Memory(file), 0, 5001)
            .map(|_| ());
        assert_eq!(too_long, Err(HostError::TooLarge));
        let mapped = group
            .map_sent_file(&SentFile::Memory(file), 0, 5000)
            .map(|_| ());
        assert_eq!(mapped, Err(HostError::NoMemory));
        for file in files.into_iter().flatten() {
            group.release_sent_file(file);
        }
        assert!(group.memories_are_empty());
    }
    assert!(!program.is_ready(Source::PipeReadable(connection.receive)));
    assert_eq!(near.0.borrow_mut().send_to(&server, b"answer", &[]), Ok(6));
    assert_eq!(near.0.borrow_mut().woken(), [0]);
    program.woken();
    assert!(program.is_ready(Source::PipeReadable(connection.receive)));
    // A text that the program can only read.
    let no_text = near.0.borrow_mut().create_window_file(b"keys\0");
    assert_eq!(no_text.err(), Some(HostError::NoMemory));
    ROOM.set(1 << 20);
    let own_text = near.0.borrow_mut().create_window_file(b"keys\0").unwrap();
    let SentFile::Memory(text) = own_text else {
        panic!("{own_text:?}");
    };
    {
        let mut group = near.0.borrow_mut();
        assert_eq!(group.send_to(&server, b"k", &[&own_text]), Ok(1));
        group.release_sent_file(own_text);
    }
    let mut buf = [0; 9];
    // What it heard of came with that answer.
    let read = program.read(connection.receive, &mut buf).unwrap().unwrap();
    assert_eq!((&buf[..read.bytes], read.passed.len()), (&b"answer"[..], 0));
    assert_eq!(near.0.borrow_mut().woken(), [0]);
    program.woken();
    let read = program.read(connection.receive, &mut buf).unwrap().unwrap();
    assert_eq!(&buf[..read.bytes], b"k");
    let [Passed(open)] = &read.passed[..] else {
        panic!("{read:?}");
    };
    assert_eq!((&open.object, open.flags), (&Object::File(text), 0));
    assert_eq!(program.read_file(text, 0, &mut buf), Ok(5));
    assert_eq!(&buf[..5], b"keys\0");
    assert!(program.write_file(text, 0, b"x").is_err());
    program.release_open(open.shared);
    Files::release(&mut program, text);
    program.flush();
    // The writing end of a pipe goes to a program and back, and the reading end does not.
    let pipe = Pipes::create(&mut program, Flow::Bytes).unwrap();
    let mut passed = [End::Read, End::Write]
        .map(|end| {
            Pipes::hold(&mut program, pipe, end);
            Passed(Open {
                object: Object::Pipe(pipe, end),
                flags: 0,
                shared: program.open(0, None),
                listing: None,
                path: Vec::new(),
            })
        })
        .to_vec();
    let written = program.write(connection.send, b"p", &mut passed);
    assert_eq!(written, Ok(Some(1)));
    Pipes::release(&mut program, pipe, End::Write);
    program.flush();
    {
        let mut group = near.0.borrow_mut();
        let received = group.receive_from(&server, &mut [0; 9]);
        let FromProgram::Data(1, mut files) = received else {
            panic!("{received:?}");
        };
        let writer = files.pop().unwrap().unwrap();
        assert!(files[0].is_none());
        assert_eq!(group.send_to(&server, b"w", &[&writer]), Ok(1));
        group.release_sent_file(writer);
    }
    // The host tells the process so before the program goes on.
    assert_eq!(near.0.borrow_mut().woken(), [0]);
    program.woken();
    let read = program.read(connection.receive, &mut buf).unwrap().unwrap();
    let [Passed(open)] = &read.passed[..] else {
        panic!("{read:?}");
    };
    assert_eq!(open.object, Object::Pipe(pipe, End::Write));
    assert_eq!(program.write(pipe, b"copied", &mut Vec::new()), Ok(Some(6)));
    // Now nobody can write any more.
    program.release_open(open.shared);
    Pipes::release(&mut program, pipe, End::Write);
    program.flush();
    assert_eq!(program.read(pipe, &mut buf).unwrap().unwrap().bytes, 6);
    assert_eq!(program.read(pipe, &mut buf).unwrap().unwrap().bytes, 0);
    Pipes::release(&mut program, pipe, End::Read);
    program.flush();
    // That it reads what there was room for is no news.
    assert_eq!(near.0.borrow_mut().send_to(&server, b"y", &[]), Ok(1));
    near.0.borrow_mut().has_news(Server::Windows);
    program.woken();
    let read = program.read(connection.receive, &mut buf).unwrap();
    assert_eq!(read.unwrap().bytes, 1);
    program.flush();
    assert!(!near.0.borrow_mut().has_news(Server::Windows));
    // Without room.
    let full = near
        .0
        .borrow_mut()
        .send_to(&server, &[1; 70000], &[])
        .unwrap();
    assert_eq!(near.0.borrow_mut().send_to(&server, b"x", &[]), Ok(0));
    let text = near.0.borrow_mut().create_window_file(b"x\0").unwrap();
    assert_eq!(near.0.borrow_mut().send_to(&server, b"x", &[&text]), Ok(0));
    near.0.borrow_mut().release_sent_file(text);
    assert!(near.0.borrow_mut().memories_are_empty());
    near.0.borrow_mut().has_news(Server::Windows);
    assert_eq!(near.0.borrow_mut().woken(), [0]);
    program.woken();
    let read = program
        .read(connection.receive, &mut [0; 70000])
        .unwrap()
        .unwrap();
    assert_eq!(read.bytes, full);
    assert!(near.0.borrow_mut().has_news(Server::Windows));

    Pipes::release(&mut program, connection.send, End::Write);
    Pipes::release(&mut program, connection.receive, End::Read);
    program.flush();
    let mut group = near.0.borrow_mut();
    let end = group.receive_from(&server, &mut [0; 9]);
    assert!(matches!(end, FromProgram::End));
    assert_eq!(group.send_to(&server, b"x", &[]), Err(HostError::Broken));
    group.disconnect(server);
    assert_eq!(group.holds(0), 0);
}

fn hold() -> impl Strategy<Value = Hold> {
    prop_oneof![
        Just(Hold::Node(1)),
        // The first file in memory.
        Just(Hold::Node(1 << 63)),
        // `/proc`, and the first program there.
        Just(Hold::Node(1 << 62)),
        Just(Hold::Node(1 << 62 | u64::from(PID) << 8 | 16)),
        (1..4u64).prop_map(Hold::Open),
        (1..6u64, end()).prop_map(|(pipe, end)| Hold::End(pipe, end)),
        (1..6u64).prop_map(Hold::Listener),
        (1..6u64).prop_map(Hold::Counter),
        (1..3u64).prop_map(Hold::Watcher),
    ]
}

/// A process and a program in it, most often the first.
fn program() -> impl Strategy<Value = (u32, u32)> {
    prop_oneof![3 => Just((0, PID)), 1 => (0..4u32, PID..PID + 6)]
}

fn flow() -> impl Strategy<Value = Flow> {
    prop_oneof![
        Just(Flow::Bytes),
        Just(Flow::Messages),
        Just(Flow::Datagrams)
    ]
}

fn end() -> impl Strategy<Value = End> {
    prop_oneof![Just(End::Read), Just(End::Write)]
}

fn opened() -> impl Strategy<Value = Opened> {
    (1..4u64, 1..4u64, any::<bool>()).prop_map(|(node, folder, writable)| Opened {
        node,
        place: Some((folder, b"a".into())),
        is_folder: false,
        writable,
    })
}

fn event() -> impl Strategy<Value = FileEvent<'static>> {
    let place = (1..4u64, prop_oneof![Just(&b"a"[..]), Just(&b"bc"[..])]);
    let node = 1..4u64;
    prop_oneof![
        (1..4u64, any::<u32>()).prop_map(|(open, events)| FileEvent::Open { open, events }),
        (node.clone(), prop::option::of(place.clone()), any::<u32>()).prop_map(
            |(node, place, events)| FileEvent::Node {
                node,
                place,
                events
            }
        ),
        (node.clone(), place.clone(), any::<bool>()).prop_map(|(node, place, last)| {
            FileEvent::Removed {
                node,
                place,
                is_folder: false,
                last,
            }
        }),
        (
            node.clone(),
            place.clone(),
            place,
            prop::option::of((node, any::<bool>()))
        )
            .prop_map(|(node, from, to, replaced)| FileEvent::Moved {
                node,
                from,
                to,
                is_folder: false,
                replaced,
            }),
    ]
}

fn access() -> impl Strategy<Value = FileAccess> {
    let file = prop_oneof![Just(1), Just(2), Just(1 << 63)];
    (file, any::<bool>(), any::<bool>()).prop_map(|(file, read, write)| FileAccess {
        file,
        read,
        write,
    })
}

const NAMES: &[&[u8]] = &[b"7", b"stat", b"fd", b"proc"];

fn errand() -> impl Strategy<Value = Errand> {
    prop_oneof![
        Just(Errand::Read { at: 4096, len: 4 }),
        Just(Errand::Write {
            at: 4096,
            data: b"abcd".to_vec()
        }),
    ]
}

fn call() -> impl Strategy<Value = Call<'static>> {
    let id = 1..6u64;
    // Also places that do not exist.
    let system = (0..12u64, 0..32u64).prop_map(|(pid, place)| 1 << 62 | pid << 8 | place);
    let open = 1..4u64;
    let owner = prop_oneof![
        Just(LockOwner::Program),
        open.clone().prop_map(LockOwner::Open),
        open.clone().prop_map(LockOwner::Whole)
    ];
    let lock =
        (owner, any::<bool>(), 0..4u64, 1..4u64).prop_map(|(owner, write, start, len)| Lock {
            owner,
            write,
            start,
            end: start + len,
        });
    let address = (0..2u8).prop_map(|name| Address::Name(vec![name]));
    let write =
        (1..6u64, prop::collection::vec((hold(), 1..4u64), 0..3)).prop_map(|(pipe, files)| {
            let passed = files.into_iter().map(|(hold, shared)| {
                let object = match hold {
                    Hold::Node(node) => Object::File(node),
                    // Not in a circle: a pipe that is in itself stays until the group ends.
                    Hold::End(other, end) if other > pipe => Object::Pipe(other, end),
                    _ => Object::Device(crate::files::Device::Null),
                };
                Passed(Open {
                    object,
                    flags: 0,
                    shared,
                    listing: None,
                    path: Vec::new(),
                })
            });
            Call::WritePipe {
                pipe,
                data: b"abc",
                passed: passed.collect(),
            }
        });
    let info = Info {
        signal: 15,
        code: 0,
        detail: Detail::None,
    };
    prop_oneof![
        flow().prop_map(|flow| Call::CreatePipe { flow }),
        prop::option::of(opened()).prop_map(|file| Call::Open { flags: 0, file }),
        Just(Call::CreateWatcher),
        event().prop_map(Call::Happened),
        (1..3u64, 1..4u64, any::<u32>()).prop_map(|(watcher, node, events)| Call::Watch {
            watcher,
            node,
            events
        }),
        (1..3u64, 1..5i32).prop_map(|(watcher, watch)| Call::Unwatch { watcher, watch }),
        (1..3u64, 0..99u64).prop_map(|(watcher, len)| Call::ReadEvents { watcher, len }),
        Just(Call::CreateCounter { value: 1 }),
        Just(Call::CreateMemory {
            permissions: 0,
            seals: 0,
            now: 0
        }),
        address.clone().prop_map(|address| Call::Bind {
            address,
            flow: Flow::Messages
        }),
        address.prop_map(|address| Call::Connect {
            address,
            flow: Flow::Messages,
            from: Peer::default()
        }),
        id.clone().prop_map(|listener| Call::Listen {
            listener,
            backlog: 1,
            peer: Peer::default()
        }),
        id.clone()
            .prop_map(|listener| Call::StopListening { listener }),
        id.clone().prop_map(|listener| Call::Accept { listener }),
        id.clone()
            .prop_map(|counter| Call::Take { counter, one: true }),
        (id.clone(), 0..9u64).prop_map(|(pipe, len)| Call::ReadPipe { pipe, len }),
        write,
        (id.clone(), end()).prop_map(|(pipe, end)| Call::Shut { pipe, end }),
        (id, end()).prop_map(|(pipe, end)| Call::AreReady {
            sources: vec![Source::PipeChanged(pipe, end, 0)]
        }),
        (open.clone(), 0..9u64).prop_map(|(open, len)| Call::ReadNext { open, file: 2, len }),
        (open.clone(), any::<[u64; 2]>()).prop_map(|(open, [len, size])| Call::MoveOn {
            open,
            len,
            size
        }),
        (open.clone(), any::<[u64; 2]>()).prop_map(|(open, [from, to])| Call::MoveBack {
            open,
            from,
            to
        }),
        open.prop_map(|open| Call::WriteNext {
            open,
            file: 1 << 63,
            data: b"abc"
        }),
        lock.clone().prop_map(|lock| Call::Lock { file: 2, lock }),
        lock.prop_map(|l| Call::Unlock {
            file: 2,
            owner: l.owner,
            start: l.start,
            end: l.end
        }),
        Just(Call::Lost),
        any::<bool>().prop_map(|first| Call::Borrow { first }),
        (0..3u8).prop_map(|status| Call::End {
            status: Status::Exit(status)
        }),
        prop::collection::vec(hold(), 0..3).prop_map(|holds| Call::Fork {
            first: holds.len() == 1,
            network: holds.is_empty(),
            folder: holds.len() == 2,
            holds,
        }),
        prop::collection::vec(hold(), 0..3).prop_map(|holds| Call::MoveOut { holds }),
        (PID..PID + 6).prop_map(|child| Call::UndoFork { child }),
        (0..16u32).prop_map(|events| Call::Reap {
            which: Children::Any,
            events
        }),
        (18..23u32).prop_map(|signal| Call::Stop { signal }),
        Just(Call::Send {
            target: Target::Others,
            info
        }),
        Just(Call::Send {
            target: Target::Thread {
                program: 0,
                thread: PID
            },
            info
        }),
        Just(Call::NextLetter),
        (0..12u32).prop_map(|who| Call::LetIn { who }),
        Just(Call::LetIn { who: ANYONE }),
        (PID..PID + 3, 0..12u32, errand()).prop_map(|(thread, of, errand)| Call::Ask {
            thread,
            of,
            errand
        }),
        (1..4u64).prop_map(|id| Call::TakeAnswer { id }),
        (1..4u64, prop_oneof![Just(0), 3..5usize]).prop_map(|(id, len)| {
            let (len, data) = (len as u64, vec![1; len]);
            let result = Ok(Carried { len, data });
            Call::Answer { id, result }
        }),
        Just(Call::NewNumbers),
        prop::collection::vec(PID..PID + 40, 0..3)
            .prop_map(|numbers| Call::ThreadsEnded { numbers }),
        (1..12u32).prop_map(|pid| Call::Known { pid }),
        vec![any::<u8>(); 2].prop_map(|args| Call::Introduce {
            about: About {
                args,
                ..About::default()
            }
        }),
        system.clone().prop_map(|node| Call::Metadata { node }),
        system.clone().prop_map(|folder| Call::List { folder }),
        system.clone().prop_map(|link| Call::ReadLink { link }),
        (system.clone(), prop::sample::select(NAMES))
            .prop_map(|(folder, name)| Call::Lookup { folder, name }),
        system.prop_map(|file| Call::SetSize { file, size: 0 }),
        Just(Call::WakeMe),
        prop::collection::vec(access(), 0..3).prop_map(|files| Call::Confine { files }),
        hold().prop_map(Call::Hold),
        hold().prop_map(Call::Release),
        hold().prop_map(Call::Release),
    ]
}

proptest! {
    /// Whatever the programs ask and whenever they die, nothing is left and nothing panics.
    #[test]
    fn any_calls(calls in prop::collection::vec((program(), call()), 0..100)) {
        let near = group();
        let root = near.0.borrow_mut().files().root();
        let created = near.0.borrow_mut().files().create(root, b"a", Kind::File, 0o644);
        prop_assert_eq!(created, Ok(2));
        for ((process, pid), call) in calls {
            let request = request(pid, &call);
            let mut rest = request.get(4..).unwrap();
            let again = Call::take(&mut rest).map(|call| format!("{call:?}"));
            prop_assert_eq!((again, rest.len()), (Some(format!("{call:?}")), 0));
            let mut group = near.0.borrow_mut();
            // A process with a bad request goes on here, which is harder for the group than what a host does.
            let _ = group.call(process, &request);
        }
        let mut group = near.0.borrow_mut();
        (0..80).for_each(|process| group.process_ended(process));
        prop_assert_eq!(group.files().held(), 0);
        prop_assert!(group.files().opens.is_empty() && group.pipes_are_empty());
        prop_assert!(group.memories_are_empty() && group.errands_are_empty());
    }

    /// A confined process that holds nothing asks for everything, by every number. It changes and learns nothing of
    /// what the others have.
    #[test]
    fn any_calls_of_a_confined_process(calls in prop::collection::vec(prop_oneof![call(), file_call()], 0..100)) {
        let mut scene = Scene::new();
        let (near, process) = (scene.near.clone(), scene.process);
        for call in calls {
            let mut group = near.0.borrow_mut();
            // Its own files in memory get numbers after the browser's.
            let _ = group.call(process, &request(scene.pid, &call));
            if group.map_memory(process, scene.memory, 0, 1, false).is_ok() {
                return Err(TestCaseError::fail("it got the browser's memory"));
            }
        }
        scene.check();
        near.0.borrow_mut().process_ended(process);
        scene.check();
    }

    #[test]
    fn any_bytes(mut bytes in prop::collection::vec(prop_oneof![any::<u8>(), 0..3u8], 0..60), known in any::<bool>()) {
        if let Some(first) = bytes.first_chunk_mut().filter(|_| known) {
            *first = PID.to_le_bytes();
            // Which files there are is for the file service to check.
            if bytes.get(4).is_some_and(|tag| *tag < 26) {
                return Ok(());
            }
        }
        let _ = group().0.borrow_mut().call(0, &bytes);
    }

    /// Two confined clients at once, churning the holds they do have between and during calls, must
    /// never reach the browser's private memory, and the browser must keep everything it had. One
    /// client holds nothing; the other holds only its own pipe, so a successful op on anything of the
    /// browser's is a breach. proptest records a failing case under `proptest-regressions/` so it can
    /// be replayed, and `PROPTEST_CASES` scales the run: the default is a short pass for CI, a large
    /// value the long sweep kept out of it.
    #[test]
    fn many_confined_clients_with_reused_holds(
        actions in prop::collection::vec(
            (
                any::<bool>(),
                prop_oneof![
                    3 => call(),
                    3 => file_call(),
                    1 => hold().prop_map(Call::Hold),
                    1 => hold().prop_map(Call::Release),
                ],
            ),
            0..160,
        ),
    ) {
        let mut scene = Scene::new();
        let clients = [(scene.pid, scene.process), confined_with_a_pipe(&mut scene)];
        for (which, call) in actions {
            let (pid, process) = clients[usize::from(which)];
            let _ = scene.near.0.borrow_mut().call(process, &request(pid, &call));
            for (_, probe) in clients {
                if scene.near.0.borrow_mut().map_memory(probe, scene.memory, 0, 1, false).is_ok() {
                    return Err(TestCaseError::fail("a confined process mapped the browser's memory"));
                }
            }
        }
        scene.check();
        // The browser's secret never comes back from a read by a process that was not granted it.
        let read = Call::ReadFile { file: scene.memory, offset: 0, len: 7 };
        for (pid, process) in clients {
            if let Some(answer) = scene.ask(process, pid, &read)
                && answer.windows(Scene::SECRET.len()).any(|w| w == Scene::SECRET)
            {
                return Err(TestCaseError::fail("the browser's memory leaked through a read"));
            }
        }
    }

    /// Collusion: a confined process holding one file read-only tries to pass capabilities down a
    /// pipe to a confined peer. The service's `may_send` gate must let through only a capability no
    /// stronger than what the sender itself has, so the peer never gains write on the file nor any
    /// reach into the browser's private memory (ADR-0063). This generalizes the single hand-picked
    /// case in `files_sent_to_a_confined_process` to the whole object × flags surface.
    #[test]
    fn a_confined_process_cannot_smuggle_more_than_it_has(
        passes in prop::collection::vec(
            (
                prop_oneof![Just(0u8), Just(1u8), Just(2u8)],
                prop_oneof![
                    Just(raw::O_RDONLY),
                    Just(raw::O_WRONLY),
                    Just(raw::O_RDWR),
                    Just(raw::O_PATH),
                ],
            ),
            0..40,
        ),
    ) {
        let mut scene = Scene::new();
        let grant_pipe = Pipes::create(&mut scene.browser, Flow::Bytes).unwrap();
        let smuggle_pipe = Pipes::create(&mut scene.browser, Flow::Bytes).unwrap();
        for p in [grant_pipe, smuggle_pipe] {
            for end in [End::Read, End::Write] {
                Pipes::hold(&mut scene.browser, p, end);
            }
        }
        let (pid_a, proc_a) = scene
            .browser
            .fork(
                vec![Hold::End(grant_pipe, End::Read), Hold::End(smuggle_pipe, End::Write)],
                Namespaces::default(), false)
            .unwrap();
        let (pid_b, proc_b) = scene
            .browser
            .fork(vec![Hold::End(smuggle_pipe, End::Read)], Namespaces::default(), false)
            .unwrap();
        scene.browser.flush();
        for (pid, process) in [(pid_a, proc_a), (pid_b, proc_b)] {
            scene
                .near
                .0
                .borrow_mut()
                .call(process, &request(pid, &Call::Confine { files: Vec::new() }))
                .unwrap();
        }

        // Grant A read-only on the browser's file, down the grant pipe.
        let granted = scene.send(scene.file, raw::O_RDONLY);
        let shared = granted.0.shared;
        assert_eq!(scene.browser.write(grant_pipe, b"x", &mut vec![granted]), Ok(Some(1)));
        scene.browser.flush();
        assert!(scene.ask(proc_a, pid_a, &Call::ReadPipe { pipe: grant_pipe, len: 9 }).is_some());

        let denied = {
            let mut bytes = Vec::new();
            Err::<(), _>(HostError::Denied).put(&mut bytes);
            bytes
        };
        for (object, flags) in passes {
            let object = match object {
                0 => Object::File(scene.file),
                1 => Object::File(scene.memory),
                _ => Object::Folder(crate::paths::Location {
                    root: scene.file,
                    steps: Vec::new(),
                }),
            };
            let readable = flags & raw::O_PATH == 0 && flags & raw::O_ACCMODE != raw::O_WRONLY;
            let writable = flags & raw::O_PATH == 0 && flags & raw::O_ACCMODE != raw::O_RDONLY;
            // A has read-only on the file and nothing on the memory; a folder may never be passed.
            let may = match object {
                Object::File(f) if f == scene.file => !writable,
                Object::File(_) => !readable && !writable,
                _ => false,
            };
            let open = Open { object, flags, shared, listing: None, path: Vec::new() };
            let sent = scene.ask(
                proc_a,
                pid_a,
                &Call::WritePipe { pipe: smuggle_pipe, data: b"x", passed: vec![Passed(open)] },
            );
            // Safety direction only: a capability stronger than the sender's own (a writable cap on a
            // read-only file, any reach into the untouched memory, or a folder) must always be
            // refused. The service is in fact stricter still — it also checks the sender owns the
            // handle — which only ever refuses more, never less.
            if !may && sent != Some(denied.clone()) {
                return Err(TestCaseError::fail("a confined process smuggled a capability stronger than its own"));
            }
            // Drain the peer so the pipe does not fill.
            let _ = scene.ask(proc_b, pid_b, &Call::ReadPipe { pipe: smuggle_pipe, len: 64 });
        }
        scene.check();
        // However it tried, the peer never got write on the file nor any reach into the memory.
        if scene.ask(proc_b, pid_b, &Call::WriteFile { file: scene.file, offset: 0, data: b"x" })
            != Some(denied)
        {
            return Err(TestCaseError::fail("the peer could write the browser's file"));
        }
        if scene.near.0.borrow_mut().map_memory(proc_b, scene.memory, 0, 1, false).is_ok() {
            return Err(TestCaseError::fail("the peer reached the browser's memory"));
        }
    }
}

/// A confined child of the browser that holds only its own fresh pipe (both ends), nothing of the
/// browser's. It gives the fuzz a client with real holds to drop and take again.
fn confined_with_a_pipe(scene: &mut Scene) -> (u32, u32) {
    let pipe = Pipes::create(&mut scene.browser, Flow::Bytes).unwrap();
    for end in [End::Read, End::Write] {
        Pipes::hold(&mut scene.browser, pipe, end);
    }
    let ends = vec![Hold::End(pipe, End::Read), Hold::End(pipe, End::Write)];
    let (pid, process) = scene
        .browser
        .fork(ends, Namespaces::default(), false)
        .unwrap();
    scene.browser.flush();
    scene
        .near
        .0
        .borrow_mut()
        .call(process, &request(pid, &Call::Confine { files: Vec::new() }))
        .unwrap();
    (pid, process)
}

/// A dropped hold does not come back (ADR-0063): once a confined child releases a file it was given,
/// it can neither read the file nor take the hold again.
#[test]
fn a_released_hold_cannot_be_retaken() {
    let mut scene = Scene::new();
    // A confined child the browser can hand files to down a pipe (as in `files_sent_to_a_confined_process`).
    let pipe = Pipes::create(&mut scene.browser, Flow::Bytes).unwrap();
    for end in [End::Read, End::Write] {
        Pipes::hold(&mut scene.browser, pipe, end);
    }
    let ends = vec![Hold::End(pipe, End::Read), Hold::End(pipe, End::Write)];
    let (pid, process) = scene
        .browser
        .fork(ends, Namespaces::default(), false)
        .unwrap();
    (scene.pid, scene.process) = (pid, process);
    assert_eq!(
        scene.ask(process, pid, &Call::Confine { files: Vec::new() }),
        Some(vec![])
    );

    // Hand it the on-disk file, read only, and confirm it can read it.
    let file = scene.file;
    let mut sent = vec![scene.send(file, raw::O_RDONLY)];
    assert_eq!(scene.browser.write(pipe, b"x", &mut sent), Ok(Some(1)));
    scene.browser.flush();
    assert!(
        scene
            .ask(process, pid, &Call::ReadPipe { pipe, len: 9 })
            .is_some()
    );
    let read = Call::ReadFile {
        file,
        offset: 0,
        len: 9,
    };
    let mut cookies = vec![1];
    Scene::SECRET.put(&mut cookies);
    assert_eq!(scene.ask(process, pid, &read), Some(cookies));

    // Release the hold: the read is refused, and the hold cannot be taken back.
    scene.ask(process, pid, &Call::Release(Hold::Node(file)));
    assert!(scene.refused(&read));
    assert_ne!(
        scene.ask(process, pid, &Call::Hold(Hold::Node(file))),
        Some(Vec::new())
    );

    scene.check();
}

/// A terminal ends with the screen, and only who has a side may use it.
#[test]
fn pseudoterminals() {
    let near = group();
    let mut screen = Member::new(near.clone(), PID);
    let pair = screen.create_pair().unwrap();
    assert_eq!(screen.open_pair(pair, false), Err(HostError::Io));
    screen.change_pair(pair, PairChange::Locked(false));
    let (pid, process) = screen.fork(vec![], Namespaces::default(), false).unwrap();
    let mut shell = Member::new(Near(near.0.clone(), process), pid);
    let mut bad = Vec::new();
    1000_u32.put(&mut bad);
    let side = Side::Program;
    Call::Pair { pair, side }.put(&mut bad);
    bad[..4].copy_from_slice(&pid.to_le_bytes());
    assert!(near.0.borrow_mut().call(process, &bad).is_err());

    assert_eq!(shell.open_pair(pair, false), Ok(()));
    assert_eq!(shell.new_session(), Ok(()));
    let owner = PairChange::Owner {
        session: pid,
        foreground: pid,
    };
    shell.change_pair(pair, owner);
    assert_eq!(shell.pair_of(pid), Some(pair));
    assert_eq!(
        screen.write_pair(pair, Side::Screen, b"ls\r\x03"),
        Ok(Some(4))
    );
    assert_eq!(near.0.borrow_mut().signalled(), [process]);
    assert_eq!(next_signal(&mut shell), Some(2));
    // The interrupt took the line away.
    assert!(!shell.is_ready(Source::PairReadable(pair, side)));

    near.0.borrow_mut().process_ended(0);
    assert_eq!(near.0.borrow_mut().woken(), [process]);
    assert_eq!(near.0.borrow_mut().signalled(), [process, process]);
    assert_eq!(next_signal(&mut shell), Some(1));
    assert_eq!(shell.read_pair(pair, side, &mut [0; 9]), Ok(Some(0)));
    assert_eq!(shell.write_pair(pair, side, b"x"), Err(HostError::Io));
    shell.release_pair(pair, side);
    shell.flush();
    assert!(near.0.borrow().pipes_are_empty());
}

/// A process hears of what others do with files, also when they had them open before it watched.
#[test]
fn watched_files() {
    let near = group();
    let asked = Rc::new(Cell::new(0));
    let mut program = Member::new(Counts(near.clone(), asked.clone()), PID);
    let root = program.root();
    let file = Files::create(&mut program, root, b"a", Kind::File, 0o644).unwrap();
    let opened = Opened {
        node: file,
        place: Some((root, b"a".into())),
        is_folder: false,
        writable: true,
    };
    let open = program.open(0, Some(opened));
    let written = |open| FileEvent::Open {
        open,
        events: raw::IN_MODIFY,
    };
    program.flush();
    // Nobody watches, so nothing is asked for this.
    let before = asked.get();
    program.happened(written(open));
    program.flush();
    assert_eq!(asked.get(), before);

    let (pid, process) = program.fork(vec![], Namespaces::default(), false).unwrap();
    let mut other = Member::new(Near(near.0.clone(), process), pid);
    let watcher = other.create_watcher().unwrap();
    assert_eq!(other.watch(watcher, root, raw::IN_ALL_EVENTS), Ok(1));
    let changed = Source::WatcherChanged(watcher, 0);
    assert!(!other.is_ready(changed));
    program.set_watched();
    let to = (root, &b"bc"[..]);
    program.happened(FileEvent::Moved {
        node: file,
        from: (root, b"a"),
        to,
        is_folder: false,
        replaced: None,
    });
    program.happened(written(open));
    program.release_open(open);
    program.flush();
    assert_eq!(near.0.borrow_mut().woken(), [process]);
    other.woken();
    assert!(other.is_ready(changed));
    let events = other.read_events(watcher, 4096);
    let found: Vec<(u32, &[u8])> = events
        .chunks(32)
        .map(|event| {
            let number = u32::from_le_bytes(*event[4..].first_chunk().unwrap());
            (number, event[16..].split(|b| *b == 0).next().unwrap())
        })
        .collect();
    let expected: [(u32, &[u8]); 4] = [
        (raw::IN_MOVED_FROM, b"a"),
        (raw::IN_MOVED_TO, b"bc"),
        (raw::IN_MODIFY, b"bc"),
        (raw::IN_CLOSE_WRITE, b"bc"),
    ];
    assert_eq!(found, expected);

    // More than it reads.
    for turn in 0..20_000 {
        let name: &[u8] = if turn % 2 == 0 { b"even" } else { b"odd" };
        program.happened(FileEvent::Created {
            place: (root, name),
            is_folder: false,
        });
    }
    program.flush();
    let WatcherState { bytes, .. } = other.watcher(watcher);
    let mut events = Vec::new();
    while other.watcher(watcher).bytes > 0 {
        events.extend(other.read_events(watcher, 4096));
    }
    assert_eq!((events.len(), bytes <= (1 << 18) + 16), (bytes, true));
    let last = events.last_chunk::<16>().unwrap();
    assert_eq!(last[..4], [0xFF; 4]);
    assert_eq!(last[4..8], raw::IN_Q_OVERFLOW.to_le_bytes());

    other.release_watcher(watcher);
    other.flush();
    assert_eq!(near.0.borrow_mut().watched(), 0);
    assert!(near.0.borrow_mut().files().opens.is_empty());
}

/// While somebody watches one folder, what is done with files that nobody watches is no question. That ends with a new
/// watch, and when the file comes to a folder that is watched.
#[test]
fn files_that_nobody_watches() {
    let near = group();
    let asked = Rc::new(Cell::new(0));
    let mut program = Member::new(Counts(near.clone(), asked.clone()), PID);
    let root = program.root();
    let [folder, watched] = [&b"folder"[..], b"watched"]
        .map(|name| Files::create(&mut program, root, name, Kind::Folder, 0o755).unwrap());
    let file = Files::create(&mut program, folder, b"a", Kind::File, 0o644).unwrap();
    let open = program.open(
        0,
        Some(Opened {
            node: file,
            place: Some((folder, b"a".into())),
            is_folder: false,
            writable: true,
        }),
    );
    let (pid, process) = program.fork(vec![], Namespaces::default(), false).unwrap();
    let mut other = Member::new(Near(near.0.clone(), process), pid);
    let watcher = other.create_watcher().unwrap();
    other.watch(watcher, watched, raw::IN_ALL_EVENTS).unwrap();
    program.set_watched();
    let questions = |program: &mut Member<Counts>, events| {
        asked.set(0);
        for _ in 0..50 {
            program.happened(FileEvent::Open { open, events });
            program.flush_visible();
        }
        asked.get()
    };
    assert_eq!(questions(&mut program, raw::IN_ACCESS), 1);
    assert_eq!(questions(&mut program, raw::IN_MODIFY), 0);
    assert_eq!(other.watcher(watcher).bytes, 0);

    // Of what is done with it, somebody wants to hear one thing.
    other.watch(watcher, folder, raw::IN_MODIFY).unwrap();
    program.set_watched();
    assert_eq!(questions(&mut program, raw::IN_ACCESS), 1);
    assert_eq!(other.watcher(watcher).bytes, 0);
    assert_eq!(questions(&mut program, raw::IN_MODIFY), 50);
    assert_eq!(other.read_events(watcher, 4096).len(), 32);

    program.happened(FileEvent::Moved {
        node: file,
        from: (folder, b"a"),
        to: (watched, b"b"),
        is_folder: false,
        replaced: None,
    });
    program.flush();
    other.read_events(watcher, 4096);
    assert_eq!(questions(&mut program, raw::IN_ACCESS), 50);
    assert_eq!(other.read_events(watcher, 4096).len(), 32);

    // And when nobody watches any more.
    other.release_watcher(watcher);
    other.flush();
    assert_eq!(questions(&mut program, raw::IN_ACCESS), 1);
}

/// As on Linux, a new program has the name of the one that made it until it says something else.
#[test]
fn a_child_has_its_parents_name() {
    let mut parent = Member::new(group(), PID);
    let name = b"parent".to_vec();
    parent.introduce(&About {
        name: name.clone(),
        ..About::default()
    });
    let (pid, _) = parent
        .fork(Vec::new(), Namespaces::default(), false)
        .unwrap();
    assert_eq!(parent.known(pid).unwrap().about.name, name);
}

/// `/proc`: which programs there are, and what they say about themselves.
#[test]
fn programs_as_files() {
    let near = group();
    let mut parent = Member::new(near.clone(), PID);
    let (pid, process) = parent
        .fork(Vec::new(), Namespaces::default(), false)
        .unwrap();
    let mut child = Member::new(Near(near.0.clone(), process), pid);
    let about = About {
        name: b"a name that is too long".into(),
        path: b"/bin/name".into(),
        args: vec![1; 5000],
        started: 3,
    };
    child.introduce(&about);
    child.flush();

    let root = parent.root();
    let system = parent.lookup(root, b"proc").unwrap().0;
    assert!(is_system(system) && !is_system(root));
    let names = |member: &mut Member<Near>, folder| {
        let entries = member.list(folder).unwrap();
        let names = entries.into_iter().map(|entry| entry.name);
        names.collect::<Vec<_>>()
    };
    assert_eq!(names(&mut parent, root), [&b"proc"[..], b"dev", b"run"]);
    let listed = names(&mut parent, system);
    for name in ["7", "8", "self", "meminfo", "sys"] {
        assert!(listed.contains(&name.as_bytes().to_vec()), "{name}");
    }
    let find = |member: &mut Member<Near>, path: &str| {
        let mut names = path.split('/');
        names.try_fold(system, |folder, name| {
            member.lookup(folder, name.as_bytes()).map(|(node, _)| node)
        })
    };
    let own = find(&mut child, "self").unwrap();
    assert_eq!(child.read_link(own), Ok(b"8".into()));
    assert_eq!(parent.read_link(own), Ok(b"7".into()));
    let exe = find(&mut parent, "8/exe").unwrap();
    assert_eq!(parent.read_link(exe), Ok(b"/bin/name".into()));
    for path in ["08", "+8", "9", "#", "8/#", "8/sys", "sys/8", "stat/x", ""] {
        assert!(find(&mut parent, path).is_err(), "{path}");
    }
    let known = parent.known(pid).unwrap();
    assert_eq!(
        (known.parent, known.session, known.ended),
        (PID, PID, false)
    );
    assert_eq!(known.about.name, b"a name that is ");
    assert_eq!(known.about.args.len(), 4096);

    // Nobody changes anything there.
    let file = find(&mut parent, "8/stat").unwrap();
    assert_eq!(parent.set_size(file, 0), Err(HostError::Denied));
    assert_eq!(parent.remove(system, b"8"), Err(HostError::Denied));
    let new = Files::create(&mut parent, system, b"new", Kind::File, 0o644);
    assert_eq!(new, Err(HostError::Denied));
    let moved = parent.rename(root, b"x", system, b"x");
    assert_eq!(moved, Err(HostError::Denied));

    // An open file outlives its program.
    Files::hold(&mut parent, file);
    child.end(Status::Exit(0));
    assert_eq!(parent.read_link(exe), Err(HostError::NotFound));
    assert!(parent.known(pid).unwrap().ended && parent.metadata(file).is_ok());
    assert_eq!(
        parent.reap(Children::Any, raw::WEXITED),
        Ok(Some((pid, News::Ended(Status::Exit(0)))))
    );
    assert_eq!(parent.known(pid), None);
    assert_eq!(parent.metadata(file), Err(HostError::NotFound));
    Files::release(&mut parent, file);
    parent.flush();
    assert_eq!(near.0.borrow().holds(0), 0);
}

/// All calls about files, on those of [`Scene`] too.
fn file_call() -> impl Strategy<Value = Call<'static>> {
    let node = prop_oneof![1..4u64, (1 << 63)..(1u64 << 63) + 3];
    (node.clone(), node, 0..21u8, 0..4u64).prop_map(|(file, other, which, open)| {
        let (folder, name, data) = (other, &b"a"[..], &b"hostile"[..]);
        match which {
            0 => Call::Lookup { folder, name },
            1 => Call::Metadata { node: file },
            2 => Call::List { folder },
            3 => Call::ReadFile {
                file,
                offset: 0,
                len: 9,
            },
            4 => Call::WriteFile {
                file,
                offset: 0,
                data,
            },
            5 => Call::SetSize { file, size: 0 },
            6 => Call::ReadLink { link: file },
            7 => Call::Create {
                folder,
                name: b"new",
                kind: Kind::File,
                permissions: 0,
            },
            8 => Call::CreateLink {
                folder,
                name: b"new",
                target: b"a",
            },
            9 => Call::AddName {
                file,
                folder,
                name: b"new",
            },
            10 => Call::Remove { folder, name },
            11 => Call::Rename {
                folder,
                name,
                to: 1,
                new: b"new",
            },
            12 => Call::SetPermissions {
                node: file,
                permissions: 0,
            },
            13 => Call::SetModified {
                node: file,
                time: 9,
            },
            14 => Call::Append { file, data },
            15 => Call::AddSeals {
                file,
                seals: raw::F_SEAL_WRITE,
            },
            16 => Call::ReadNext { open, file, len: 9 },
            17 => Call::WriteNext { open, file, data },
            18 => Call::Hold(Hold::Node(file)),
            19 => Call::Open {
                flags: 0,
                file: None,
            },
            _ => Call::Send {
                target: Target::Process(PID),
                info: TERMINATE,
            },
        }
    })
}

const TERMINATE: Info = Info {
    signal: raw::SIGTERM,
    code: 0,
    detail: Detail::None,
};

/// A browser with a file, a file in memory, a listening socket and a pipe, and a confined process that holds none
/// of them.
struct Scene {
    near: Near,
    browser: Member<Near>,
    file: Node,
    memory: Node,
    listener: Listener,
    pipe: Pipe,
    pid: u32,
    process: u32,
}

impl Scene {
    const SECRET: &[u8] = b"cookies";

    fn new() -> Scene {
        let near = group();
        let mut browser = Member::new(near.clone(), PID);
        let root = browser.root();
        let file = Files::create(&mut browser, root, b"a", Kind::File, 0o644).unwrap();
        let memory = browser.create_memory(0o600, 0, 0).unwrap();
        for file in [file, memory] {
            assert_eq!(browser.write_file(file, 0, Scene::SECRET), Ok(7));
        }
        let listener = browser
            .bind(Address::Name(b"bus".to_vec()), Flow::Bytes)
            .unwrap();
        browser.listen(listener, 5, Peer::default());
        let pipe = Pipes::create(&mut browser, Flow::Bytes).unwrap();
        let (pid, process) = browser
            .fork(Vec::new(), Namespaces::default(), false)
            .unwrap();
        browser.flush();
        let confine = Call::Confine { files: Vec::new() };
        let mut group = near.0.borrow_mut();
        group.call(process, &request(pid, &confine)).unwrap();
        drop(group);
        Scene {
            near,
            browser,
            file,
            memory,
            listener,
            pipe,
            pid,
            process,
        }
    }

    /// The browser has all it had, and got no signal but those about its child.
    fn check(&mut self) {
        let browser = &mut self.browser;
        let root = browser.root();
        let entries = browser.list(root).unwrap();
        let names: Vec<&[u8]> = entries.iter().map(|entry| &*entry.name).collect();
        assert_eq!(names, [&b"a"[..], b"proc", b"dev", b"run"]);
        for file in [self.file, self.memory] {
            let mut buf = [0; 9];
            let n = browser.read_file(file, 0, &mut buf);
            assert_eq!((n, &buf[..7]), (Ok(7), Scene::SECRET));
        }
        assert_eq!(browser.metadata(self.file).unwrap().permissions, 0o644);
        assert_eq!(browser.seals(self.memory), Ok(0));
        assert_eq!(browser.accept(self.listener).map(|_| ()), None);
        assert_eq!(browser.state(self.pipe).bytes, 0);
        while let Some(signal) = next_signal(browser) {
            assert_eq!(signal, raw::SIGCHLD);
        }
    }

    /// `None`: the process is ended for this.
    fn ask(&self, process: u32, pid: u32, call: &Call<'_>) -> Option<Vec<u8>> {
        let answer = self.near.0.borrow_mut().call(process, &request(pid, call));
        // Without what is at the end of every answer.
        answer.ok().map(|mut answer| {
            AnswerEnd::take(&mut answer).unwrap();
            answer
        })
    }

    /// The error that the confined process gets.
    fn refused(&self, call: &Call<'_>) -> bool {
        let mut denied = Vec::new();
        Err::<(), _>(HostError::Denied).put(&mut denied);
        self.ask(self.process, self.pid, call) == Some(denied)
    }

    fn send(&mut self, file: Node, flags: u32) -> Passed {
        Files::hold(&mut self.browser, file);
        let shared = self.browser.open(0, None);
        Passed(Open {
            object: Object::File(file),
            flags,
            shared,
            listing: None,
            path: Vec::new(),
        })
    }
}

/// Fails if it is an errand.
fn next_signal(member: &mut Member<Near>) -> Option<u32> {
    member.next_letter().map(|letter| match letter {
        Letter::Signal(_, info) => info.signal,
        Letter::Errand(..) => panic!("{letter:?}"),
    })
}

/// A program has something done with the memory of its child, and is woken when that is done or cannot be any more.
#[test]
fn errands() {
    let near = group();
    let mut parent = Member::new(near.clone(), PID);
    let (pid, process) = parent
        .fork(Vec::new(), Namespaces::default(), false)
        .unwrap();
    let mut child = Member::new(Near(near.0.clone(), process), pid);
    parent.look(&[]);
    let read = Errand::Read { at: 4096, len: 4 };
    let signalled = || near.0.borrow_mut().signalled();
    let woken = || near.0.borrow_mut().woken();
    let id = parent.send_errand(PID, pid, read.clone()).unwrap();
    assert_eq!((signalled(), signalled()), (vec![process], vec![]));
    assert!(!parent.is_ready(Source::Answered(id)));
    parent.flush();
    assert_eq!(parent.take_answer(id), None);
    assert_eq!(child.next_letter(), Some(Letter::Errand(id, read.clone())));
    assert_eq!(child.next_letter(), None);
    let done = Ok(Carried {
        len: 4,
        data: b"abcd".to_vec(),
    });
    child.answer(id, done.clone());
    child.flush();
    assert_eq!(woken(), [0]);
    parent.woken();
    assert!(parent.is_ready(Source::Answered(id)));
    assert_eq!(parent.take_answer(id), Some(done));

    // The child may not, until the parent lets it.
    let denied = child.send_errand(pid, PID, read.clone());
    assert_eq!(denied, Err(HostError::Denied));
    assert_eq!(parent.let_in(99), Err(HostError::NotFound));
    assert_eq!(parent.let_in(pid), Ok(()));
    assert!(child.send_errand(pid, PID, read.clone()).is_ok());

    let id = parent.send_errand(PID, pid, read).unwrap();
    assert!(!parent.is_ready(Source::Answered(id)));
    parent.flush();
    near.0.borrow_mut().process_ended(process);
    assert_eq!(woken(), [0]);
    let gone = Some(Err(HostError::NotFound));
    assert_eq!(parent.take_answer(id), gone);
}

#[test]
fn what_a_confined_process_is_refused() {
    let mut scene = Scene::new();
    let (file, memory) = (scene.file, scene.memory);
    let address = Address::Name(b"bus".to_vec());
    let from = Peer::default();
    let flow = Flow::Bytes;
    let refused = [
        Call::Lookup {
            folder: 1,
            name: b"a",
        },
        Call::Lookup {
            folder: 1,
            name: b"proc",
        },
        Call::List { folder: 1 },
        Call::Metadata { node: file },
        Call::ReadFile {
            file,
            offset: 0,
            len: 9,
        },
        Call::ReadFile {
            file: memory,
            offset: 0,
            len: 9,
        },
        Call::WriteFile {
            file,
            offset: 0,
            data: b"x",
        },
        Call::Create {
            folder: 1,
            name: b"b",
            kind: Kind::File,
            permissions: 0,
        },
        Call::Remove {
            folder: 1,
            name: b"a",
        },
        Call::Sync,
        Call::Connect {
            address: address.clone(),
            flow,
            from: from.clone(),
        },
        Call::Connect {
            address: Address::Server(Server::Windows),
            flow,
            from,
        },
        Call::Bind {
            address: Address::Name(b"new".to_vec()),
            flow,
        },
        Call::CreatePair,
        Call::CreateWatcher,
        Call::OpenCard,
        Call::Capset { card: 1 },
        Call::CreateBlob {
            card: 1,
            size: 65536,
            reader: crate::Reader::Vulkan,
        },
        Call::ImportBlob {
            card: 1,
            file: memory,
        },
        Call::Blob { card: 1, blob: 1 },
        Call::CloseBlob { card: 1, blob: 1 },
        Call::Submit {
            card: 1,
            timeline: 0,
            commands: b"",
            fence: false,
        },
        Call::Group { pid: PID },
        Call::SetGroup {
            pid: scene.pid,
            group: PID,
        },
        Call::Send {
            target: Target::Process(PID),
            info: TERMINATE,
        },
        Call::Send {
            target: Target::Group(PID),
            info: TERMINATE,
        },
        Call::Send {
            target: Target::Others,
            info: TERMINATE,
        },
        Call::Send {
            target: Target::Thread {
                program: PID,
                thread: PID,
            },
            info: TERMINATE,
        },
        Call::Ask {
            thread: scene.pid,
            of: PID,
            errand: Errand::Read { at: 4096, len: 4 },
        },
        // Also when it does not say whose thread it is.
        Call::Send {
            target: Target::Thread {
                program: 0,
                thread: PID,
            },
            info: TERMINATE,
        },
    ];
    for call in &refused {
        assert!(scene.refused(call), "{call:?}");
    }
    // What nobody asks for who does not have it ends the process.
    let ended = [
        Call::Hold(Hold::Node(file)),
        Call::Hold(Hold::Node(memory)),
        Call::ReadPipe {
            pipe: scene.pipe,
            len: 9,
        },
        Call::Accept {
            listener: scene.listener,
        },
        Call::Listener {
            listener: scene.listener,
        },
        Call::AreReady {
            sources: vec![Source::ListenerChanged(scene.listener, 0)],
        },
        Call::Confine {
            files: vec![FileAccess {
                file,
                read: true,
                write: true,
            }],
        },
    ];
    for call in &ended {
        let answer = scene.ask(scene.process, scene.pid, call);
        assert_eq!(answer, None, "{call:?}");
    }
    // It learns nothing about others, but goes on.
    let nobody = scene.ask(scene.process, scene.pid, &Call::Known { pid: PID });
    assert_eq!(nobody, Some(vec![0]));
    let itself = scene.ask(scene.process, scene.pid, &Call::Known { pid: scene.pid });
    assert_ne!(itself, Some(vec![0]));
    let myself = Target::Process(scene.pid);
    let send = Call::Send {
        target: myself,
        info: TERMINATE,
    };
    assert_eq!(scene.ask(scene.process, scene.pid, &send), Some(vec![1]));
    scene.check();
}

/// `/proc` is about itself and those that it has started. It does not even see that there are others.
#[test]
fn what_a_confined_process_sees_of_programs() {
    let scene = Scene::new();
    let (pid, process) = (scene.pid, scene.process);
    let mut browser = scene.browser;
    let root = browser.root();
    let (proc, _) = browser.lookup(root, b"proc").unwrap();
    let mut at = |of: u32| {
        let (folder, _) = browser.lookup(proc, of.to_string().as_bytes()).unwrap();
        browser.flush();
        folder
    };
    let (own, others) = (at(pid), at(PID));

    let ask = |call: &Call<'_>| {
        let answer = scene.near.0.borrow_mut().call(process, &request(pid, call));
        answer.unwrap()
    };
    type Looked = Result<(Node, Metadata), HostError>;
    let look =
        |name: &[u8]| Looked::take(&mut &ask(&Call::Lookup { folder: proc, name })[..]).unwrap();
    assert_eq!(
        look(pid.to_string().as_bytes()).map(|found| found.0),
        Ok(own)
    );
    assert_eq!(
        look(PID.to_string().as_bytes()).map(|found| found.0),
        Err(HostError::NotFound)
    );
    let list = ask(&Call::List { folder: proc });
    let list = Result::<Vec<Entry>, HostError>::take(&mut &list[..]).unwrap();
    let programs = list
        .unwrap()
        .into_iter()
        .filter(|entry| entry.name[0].is_ascii_digit());
    assert_eq!(programs.map(|entry| entry.node).collect::<Vec<_>>(), [own]);
    for (node, refused) in [(proc, false), (own, false), (others, true)] {
        for call in [Call::Metadata { node }, Call::List { folder: node }] {
            let answer = ask(&call);
            let mut denied = Vec::new();
            Err::<(), _>(HostError::Denied).put(&mut denied);
            assert_eq!(answer.starts_with(&denied), refused, "{call:?}");
        }
    }
}

/// What others send it can be used as they had it open, by it and by what it starts.
#[test]
fn files_sent_to_a_confined_process() {
    let mut scene = Scene::new();
    // The way from the browser to it.
    let pipe = Pipes::create(&mut scene.browser, Flow::Bytes).unwrap();
    for end in [End::Read, End::Write] {
        Pipes::hold(&mut scene.browser, pipe, end);
    }
    let ends = vec![Hold::End(pipe, End::Read), Hold::End(pipe, End::Write)];
    let (pid, process) = scene
        .browser
        .fork(ends, Namespaces::default(), false)
        .unwrap();
    (scene.pid, scene.process) = (pid, process);
    let nothing = Call::Confine { files: Vec::new() };
    assert_eq!(scene.ask(process, pid, &nothing), Some(vec![]));

    let (file, memory) = (scene.file, scene.memory);
    let send = |scene: &mut Scene, file| {
        let mut sent = vec![scene.send(file, raw::O_RDONLY)];
        let shared = sent[0].0.shared;
        let written = scene.browser.write(pipe, b"x", &mut sent);
        assert_eq!(written, Ok(Some(1)));
        scene.browser.flush();
        let receive = Call::ReadPipe { pipe, len: 9 };
        assert!(scene.ask(process, pid, &receive).is_some());
        shared
    };

    let read = |file| Call::ReadFile {
        file,
        offset: 0,
        len: 9,
    };
    let write = |file| Call::WriteFile {
        file,
        offset: 0,
        data: b"hostile",
    };
    let mut cookies = vec![1];
    Scene::SECRET.put(&mut cookies);
    for file in [file, memory] {
        let shared = send(&mut scene, file);
        assert_eq!(scene.ask(process, pid, &read(file)), Some(cookies.clone()));
        let through_door = scene.near.0.borrow().confined_files(process).unwrap();
        // Files in memory have another way.
        assert_eq!(through_door, [(scene.file, (true, false))].into());
        assert!(scene.refused(&write(file)));
        assert!(scene.refused(&Call::SetSize { file, size: 0 }));
        // It cannot tell others that it may do more.
        let more = Passed(Open {
            object: Object::File(file),
            flags: raw::O_RDWR,
            shared,
            listing: None,
            path: Vec::new(),
        });
        assert!(scene.refused(&Call::WritePipe {
            pipe,
            data: b"x",
            passed: vec![more]
        }));
        // Nor get more by being confined again.
        let again = FileAccess {
            file,
            read: true,
            write: true,
        };
        let again = Call::Confine { files: vec![again] };
        assert_eq!(scene.ask(process, pid, &again), Some(vec![]));
        assert!(scene.refused(&write(file)));
        assert_eq!(scene.ask(process, pid, &read(file)), Some(cookies.clone()));
    }
    let map = |process, writable| {
        let mut group = scene.near.0.borrow_mut();
        let mapped = group.map_memory(process, memory, 0, 1, writable);
        mapped.map(|_| ())
    };
    assert_eq!(map(process, false), Ok(()));
    assert_eq!(map(process, true), Err(HostError::Denied));

    // Only what the host has goes through its door.
    let files = |process| scene.near.0.borrow().confined_files(process);
    assert_eq!(files(0), None);
    assert_eq!(files(process), Some([].into()));

    // A copy that gets one of them has the same right to it, and none to the other.
    let hold = Hold::Node(memory);
    assert_eq!(scene.ask(process, pid, &Call::Hold(hold)), Some(vec![]));
    let fork = |scene: &Scene, holds| {
        let answer = scene
            .ask(
                process,
                pid,
                &Call::Fork {
                    holds,
                    first: false,
                    network: false,
                    folder: false,
                },
            )
            .unwrap();
        let answer = Result::<(u32, u32), HostError>::take(&mut &answer[..]);
        answer.unwrap().unwrap()
    };
    // The only hold goes with the child, and comes back.
    let (child, _) = fork(&scene, vec![hold, hold]);
    assert!(scene.refused(&read(memory)));
    let undo = Call::UndoFork { child };
    assert_eq!(scene.ask(process, pid, &undo), Some(vec![]));
    assert_eq!(
        scene.ask(process, pid, &read(memory)),
        Some(cookies.clone())
    );
    assert!(scene.refused(&write(memory)));

    let (child, copy) = fork(&scene, vec![hold]);
    assert!(scene.near.0.borrow().has_made(process, copy));
    assert!(!scene.near.0.borrow().has_made(0, copy));
    (scene.pid, scene.process) = (child, copy);
    assert_eq!(scene.ask(copy, child, &read(memory)), Some(cookies));
    assert!(scene.refused(&write(memory)));
    assert!(scene.refused(&read(file)));
    // The parent may signal its child, and not the other way round.
    let send = |pid| Call::Send {
        target: Target::Process(pid),
        info: TERMINATE,
    };
    assert_eq!(scene.ask(process, pid, &send(child)), Some(vec![1]));
    assert!(scene.refused(&send(pid)));
}

#[test]
fn a_file_is_passed_without_what_the_sender_says_of_its_place() {
    let mut tree = Tree::default();
    let sent = Passed(Open {
        object: Object::File(3),
        flags: 0,
        shared: tree.open(0, None),
        listing: None,
        path: b"/another/file".to_vec(),
    });
    let mut bytes = Vec::new();
    sent.put(&mut bytes);
    let mut from = &bytes[..];
    let Passed(received) = Passed::take(&mut from).unwrap();
    assert!(from.is_empty());
    assert!(matches!(received.object, Object::File(3)));
    assert!(received.path.is_empty());
}

#[test]
fn sockets_of_the_network_on_their_way() {
    let near = group();
    let mut parent = Member::new(near.clone(), PID);
    let pipe = Pipes::create(&mut parent, Flow::Bytes).unwrap();
    let ends = vec![Hold::End(pipe, End::Read)];
    let (pid, process) = parent.fork(ends, Namespaces::default(), false).unwrap();
    parent.flush();
    let mut child = Member::new(Near(near.0.clone(), process), pid);
    let group = || near.0.borrow_mut();
    let send = |parent: &mut Member<Near>, sent| {
        let object = Object::Inet(crate::inet::on_its_way(sent));
        let open = Open {
            object,
            flags: 0,
            shared: Files::open(parent, 0, None),
            listing: None,
            path: Vec::new(),
        };
        let mut passed = vec![Passed(open)];
        assert_eq!(parent.write(pipe, b"x", &mut passed), Ok(Some(1)));
        parent.flush();
    };

    let sent = group().new_sent(0).unwrap();
    assert!(group().has_sent(0, sent));
    send(&mut parent, sent);
    // Nobody has it while it is in the pipe.
    assert!(!group().has_sent(0, sent) && !group().has_sent(process, sent));
    assert!(group().sent_gone().is_empty());
    let mut came = child.read(pipe, &mut [0; 4]).unwrap().unwrap().passed;
    let Passed(open) = came.remove(0);
    assert_eq!(open.object, Object::Inet(crate::inet::on_its_way(sent)));
    assert!(group().has_sent(process, sent));
    child.hold_sent(sent, false);
    child.flush();
    assert_eq!(group().sent_gone(), [sent]);

    // One that nobody receives goes with the last reader.
    let sent = group().new_sent(0).unwrap();
    send(&mut parent, sent);
    group().process_ended(process);
    assert_eq!(group().sent_gone(), [sent]);

    // Not all of them at once.
    let mut all: Vec<_> = core::iter::from_fn(|| group().new_sent(0)).collect();
    assert_eq!(all.len(), super::MAX_SENT);
    // A process that is confined can send none, and get none, also not the one that it sent to itself before.
    parent.hold_sent(all.remove(0), false);
    parent.confine(Vec::new());
    parent.flush();
    assert_eq!(group().new_sent(0), None);
    assert!(all.iter().all(|sent| !group().has_sent(0, *sent)));
}

/// Two programs with a disk that has a file, and `/run` with a file that the first has made.
fn with_folders() -> [Member<Near>; 2] {
    let mut disk = Tree::default();
    Files::create(&mut disk, 1, b"on-disk", Kind::File, 0o600).unwrap();
    Files::create(&mut disk, 1, b"run", Kind::File, 0o600).unwrap();
    let near = Near(Rc::new(RefCell::new(Group::new(disk, 7, 0))), 0);
    let mut first = Member::new(near.clone(), 7);
    near.0.borrow_mut().set_clock(|| 5);
    let (pid, process) = first
        .fork(Vec::new(), Namespaces::default(), false)
        .unwrap();
    let second = Member::new(Near(near.0.clone(), process), pid);
    [first, second]
}

/// Flatpak has one for each app.
#[test]
fn a_folder_in_run_from_the_start() {
    let near = Near(Rc::new(RefCell::new(Group::new(Tree::default(), 7, 0))), 0);
    near.0.borrow_mut().folder_in_run(b"app", b"org.a.B");
    let mut program = Member::new(near, 7);
    let root = program.root();
    let run = program.lookup(root, b"run").unwrap().0;
    let (outer, metadata) = program.lookup(run, b"app").unwrap();
    assert_eq!(metadata.permissions, 0o755);
    let (own, metadata) = program.lookup(outer, b"org.a.B").unwrap();
    assert_eq!((metadata.kind, metadata.permissions), (Kind::Folder, 0o700));
    Files::create(&mut program, own, b"a", Kind::File, 0o600).unwrap();
    assert!(program.lookup(own, b"a").is_ok());
    // The others are where they were.
    assert!(program.lookup(run, b"user").is_ok());
}

#[test]
fn folders_in_memory() {
    let [mut first, mut second] = with_folders();
    let root = first.root();
    // Not the file of the disk with that name.
    let (run, metadata) = first.lookup(root, b"run").unwrap();
    assert_eq!((metadata.kind, metadata.permissions), (Kind::Folder, 0o700));
    let (devices, _) = first.lookup(root, b"dev").unwrap();
    let (shared, metadata) = first.lookup(devices, b"shm").unwrap();
    assert_eq!(metadata.permissions, 0o1777);
    let listed = first.list(root).unwrap();
    let runs = listed.iter().filter(|entry| entry.name == b"run");
    assert_eq!(runs.map(|entry| entry.node).collect::<Vec<_>>(), [run]);
    let users = first.lookup(run, b"user").unwrap().0;
    assert_eq!(first.list(users).unwrap().len(), 1);

    // What one makes the other finds, and it stays without anybody who holds it.
    let file = Files::create(&mut first, shared, b"a", Kind::File, 0o640).unwrap();
    assert_eq!(first.write_file(file, 0, b"hello"), Ok(5));
    let (found, metadata) = second.lookup(shared, b"a").unwrap();
    let expected = Metadata {
        kind: Kind::File,
        size: 5,
        permissions: 0o640,
        links: 1,
        modified: 5,
        to_read: false,
    };
    assert_eq!((found, metadata), (file, expected));
    assert_eq!(
        Files::create(&mut second, shared, b"a", Kind::File, 0o600),
        Err(HostError::Exists)
    );
    // It is a file in memory like others, but cannot be sealed.
    assert_eq!(second.add_seals(file, 1), Err(HostError::Sealed));

    // More names, and none.
    second.add_name(file, run, b"b").unwrap();
    assert_eq!(first.metadata(file).unwrap().links, 2);
    first.remove(shared, b"a").unwrap();
    Files::hold(&mut first, file);
    first.flush();
    second.remove(run, b"b").unwrap();
    let mut buf = [0; 5];
    assert_eq!(first.read_file(file, 0, &mut buf), Ok(5));
    assert_eq!(first.metadata(file).unwrap().links, 0);
    // One without a name gets no new one.
    assert_eq!(first.add_name(file, run, b"c"), Err(HostError::NotFound));
    Files::release(&mut first, file);
    assert_eq!(first.metadata(file), Err(HostError::NotFound));

    // Links and sockets.
    first.create_link(run, b"link", b"../dev/shm").unwrap();
    let (link, metadata) = second.lookup(run, b"link").unwrap();
    assert_eq!((metadata.kind, metadata.size), (Kind::Link, 10));
    assert_eq!(second.read_link(link).unwrap(), b"../dev/shm");
    let socket = Files::create(&mut first, run, b"socket", Kind::Socket, 0o755).unwrap();
    let listener = first.bind(Address::File(socket), Flow::Bytes).unwrap();
    Pipes::release_listener(&mut first, listener);
    let mut kinds: Vec<_> = second.list(run).unwrap();
    kinds.sort_by(|a, b| a.name.cmp(&b.name));
    let kinds: Vec<_> = kinds.iter().map(|entry| entry.kind).collect();
    assert_eq!(kinds, [Kind::Link, Kind::Socket, Kind::Folder]);

    // What is on the disk stays there.
    let on_disk = first.lookup(root, b"on-disk").unwrap().0;
    let elsewhere = Err(HostError::OtherPlace);
    assert_eq!(first.add_name(on_disk, run, b"d"), elsewhere);
    assert_eq!(first.rename(root, b"on-disk", run, b"d"), elsewhere);
    assert_eq!(first.rename(run, b"link", root, b"d"), elsewhere);
}

#[test]
fn names_of_folders_in_memory() {
    let [mut first, mut second] = with_folders();
    let root = first.root();
    let run = first.lookup(root, b"run").unwrap().0;
    let a = Files::create(&mut first, run, b"a", Kind::Folder, 0o755).unwrap();
    let b = Files::create(&mut first, a, b"b", Kind::Folder, 0o755).unwrap();
    let file = Files::create(&mut first, b, b"file", Kind::File, 0o600).unwrap();
    // `user` and `a`.
    assert_eq!(first.metadata(run).unwrap().links, 4);
    // Another program can have moved them since the library looked.
    assert_eq!(second.rename(run, b"a", b, b"c"), Err(HostError::BadName));
    assert_eq!(second.rename(run, b"a", a, b"c"), Err(HostError::BadName));
    assert_eq!(first.remove(a, b"b"), Err(HostError::NotEmpty));
    assert_eq!(
        Files::create(&mut first, file, b"x", Kind::File, 0o600),
        Err(HostError::NotFolder)
    );
    // One that is always there.
    let devices = first.lookup(root, b"dev").unwrap().0;
    assert_eq!(first.remove(devices, b"shm"), Err(HostError::Denied));
    assert_eq!(
        first.rename(devices, b"shm", run, b"c"),
        Err(HostError::Denied)
    );

    // A name that is there is replaced by one of the same kind.
    Files::create(&mut first, run, b"d", Kind::Folder, 0o755).unwrap();
    let file_there = first.rename(b, b"file", run, b"d");
    assert_eq!(file_there, Err(HostError::IsFolder));
    assert_eq!(
        first.rename(run, b"d", b, b"file"),
        Err(HostError::NotFolder)
    );
    first.rename(a, b"b", run, b"d").unwrap();
    assert_eq!(first.lookup(run, b"d").unwrap().0, b);
    assert_eq!(first.lookup(b, b"file").unwrap().0, file);
    // `b` is not in `a` any more.
    first.rename(run, b"a", b, b"a").unwrap();

    // A removed folder that a program still has open.
    Files::hold(&mut first, a);
    first.remove(b, b"a").unwrap();
    assert_eq!(first.metadata(a).unwrap().links, 0);
    assert_eq!(
        Files::create(&mut first, a, b"x", Kind::File, 0o600),
        Err(HostError::NotFound)
    );
    Files::release(&mut first, a);
    assert_eq!(first.metadata(a), Err(HostError::NotFound));
    for name in ["", ".", "..", "x/y"] {
        let made = Files::create(&mut first, run, name.as_bytes(), Kind::File, 0o600);
        assert_eq!(made, Err(HostError::BadName));
    }

    // There is an end to it, and removing one makes room again.
    let mut made = 0;
    let full = loop {
        let name = format!("{made}");
        match Files::create(&mut first, run, name.as_bytes(), Kind::Folder, 0o755) {
            Ok(_) => made += 1,
            Err(e) => break e,
        }
    };
    assert_eq!(full, HostError::NoSpace);
    assert!(made > 4000);
    first.rename(run, b"0", b, b"0").unwrap();
    first.remove(b, b"0").unwrap();
    Files::create(&mut first, run, b"0", Kind::File, 0o755).unwrap();
}

/// A program that asks whether something has changed since some time asks about another count each time. What the group has to
/// look at with each change does not grow with that.
#[test]
fn what_has_changed_is_not_looked_at_for_ever() {
    let near = group();
    let mut reader = Member::new(near.clone(), PID);
    let counter = reader.create_counter(0).unwrap();
    reader.look(&[Source::CounterChanged(counter, 0)]);
    let mut most = 0;
    for _ in 0..200 {
        let seen = reader.counter(counter).changes;
        assert!(reader.add(counter, 1));
        assert!(reader.add(counter, 1));
        let sources = [0, 1].map(|more| Source::CounterChanged(counter, seen + more));
        reader.look(&sources);
        assert_eq!(reader.are_ready(&sources), [true; 2]);
        most = most.max(near.0.borrow().told_to(0));
    }
    assert!(most < 8, "{most}");
}
