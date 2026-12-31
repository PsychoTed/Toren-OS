// SPDX-License-Identifier: MIT OR Apache-2.0

//! The translation part of Toren's Linux personality (ADR-0017, docs/COMPATIBILITY.md).
//!
//! A Linux program's system calls are answered by [`Process::syscall`] inside the program's own
//! process. Everything the library needs from the outside goes through the [`Host`] trait, so the
//! same code runs on Toren and, for the tests, on an ordinary Linux machine.
//!
//! The library holds no authority. A program can overwrite the memory it lives in, and gains
//! nothing by it: the process has the same capabilities either way.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
// Every number here can come from an untrusted program (#640).
#![cfg_attr(not(test), deny(clippy::arithmetic_side_effects))]

extern crate alloc;

mod bpf;
mod bubblewrap;
mod calls;
mod cards;
mod elf;
mod errno;
mod exception;
mod file_calls;
mod files;
mod fork;
mod host;
mod inet;
mod layout;
mod locks;
mod memory;
mod namespaces;
mod netlink;
mod network;
mod other_memory;
mod pair_calls;
mod paths;
mod process;
mod quick;
pub mod ram;
mod ready;
mod seccomp;
pub mod shared;
mod signal_calls;
mod signal_frame;
mod signals;
mod small_calls;
mod sockets;
mod stack;
mod starters;
mod system_files;
mod terminal;
mod threads;
mod timer_files;
mod vdso;
mod watching;

pub use cards::{Card, Cards, DEVICE as CARD_DEVICE, Reader};
pub use elf::{ElfError, Image, Segment};
pub use errno::Errno;
pub use exception::Exception;
pub use files::Hold;
pub use fork::Spawn;
pub use host::{
    ANYONE, Address, BUS, Bases, Carried, Children, Clock, Connect, Connection, Counter,
    CounterState, End, Entry, Errand, ErrandId, ExtendedState, Files, Flow, Host, HostError, Kind,
    Letter, Listener, ListenerState, Lock, LockOwner, MAX_MESSAGE, Metadata, News, Node, OpenFile,
    OpenState, PairChange, PairNumber, PairState, Passed, Peer, Pipe, PipeState, Pipes, Processes,
    Protection, Received, SOUND_SERVER, Seen, Server, Session, Side, Source, Status, Stream,
    Target, WINDOW_SERVER, Walk, walk_one,
};
pub use memory::{AddressSpace, Mapping, Range, SharedFile};
pub use namespaces::Namespaces;
pub use netlink::Netlink;
pub use network::{
    Interface, NetError, NetSocket, NetState, Network, Phase, Remote, SentSocket, Transport,
};
pub use process::{Config, LoadError, Outcome, Process, Program, Registers, Start};
pub use quick::{Done, Quick, SteadyMemory, quick_memory};
pub use signal_calls::Fault;
pub use signals::{Detail, Info};
pub use system_files::{About, Known};
pub use terminal::Terminal;
pub use timer_files::Timer;
pub use vdso::{CounterClock, FastClock, ProcessorCounter};
pub use watching::{FileEvent, Opened, Place, Watcher, WatcherState, Watching};
