// SPDX-License-Identifier: MIT OR Apache-2.0
//! `packages`: installs and removes Linux programs from Flathub (ADR-0065). What the server sends is a stranger's, so
//! whatever goes wrong here reaches neither the user's files nor the home network.
//!
//! The kernel starts it as the package service of the app library's window ([`service`]). It then has the endpoint
//! `packages`, the internet and a way to the folder `/apps`.
//!
//! The shell starts it for one command. It then has two capabilities and nothing else: `net`, the internet, and `apps`, the
//! folder `/apps`. The arguments are the number of the folder, the user's language (`sv`), the command (`list`, `find`, `install`, `remove`)
//! and an app's id or what to look for. The exit code is 0 or from `../../packages-exit.rs`.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod ahead;
#[cfg(target_os = "none")]
mod disk;
#[cfg(target_os = "none")]
#[path = "../../packages-exit.rs"]
mod exit;
#[cfg(target_os = "none")]
mod files;
#[cfg(target_os = "none")]
mod heap;
#[cfg(target_os = "none")]
mod lock;
#[cfg(target_os = "none")]
#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // Only the tree ops and how to get there are needed.
mod protocol;
#[cfg(target_os = "none")]
mod service;

#[cfg(target_os = "none")]
pub mod target {
    extern crate alloc;

    use crate::disk::Folder;
    use crate::exit;
    use crate::files::Service;
    use alloc::format;
    use alloc::string::String;
    use core::cell::UnsafeCell;
    use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use libtoren::startup::Startup;
    use libtoren::{Endpoint, Handle, debug_write, unix_time_ns};
    use toren_flatpak::Keys;
    use toren_net::protocol::ERR_OFFLINE;
    use toren_net::web::page;
    use toren_net::{SECOND, why};
    use toren_packages::{Error, Packages, Progress, Result, Server};

    libtoren::entry!(run);

    #[cfg(not(feature = "test-repository"))]
    pub const KEY: &[u8] = include_bytes!("../flathub.gpg");
    #[cfg(feature = "test-repository")]
    pub const KEY: &[u8] = include_bytes!("../../toren-flatpak/tests/key.gpg");
    /// The tests' second address is nobody's and counts as the internet, which is all that the service reaches.
    const REPOSITORY: &str = if cfg!(feature = "test-service") {
        "http://192.0.2.7/repository/"
    } else if cfg!(feature = "test-repository") {
        "http://10.0.2.100/repository/"
    } else {
        "https://dl.flathub.org/repo/"
    };

    /// Without the feature, on a disk that has hundreds of MB for a runtime. The test's is in memory and has 8 MB.
    pub const SPARE: u64 = if cfg!(feature = "test-repository") {
        0
    } else {
        64 << 20
    };

    /// The worker thread's stack: checking signatures needs more than the 16 KiB of the first one.
    const STACK_BASE: u64 = 0x1000_1000;
    const STACK_SIZE: u64 = 1024 * 1024;
    /// The stack of [`crate::ahead`]'s thread, with a page between them that is not there.
    const FETCHER_STACK_BASE: u64 = STACK_BASE + STACK_SIZE + 0x1000;
    /// What the threads are for: one command, the service, or to fetch ahead.
    const COMMAND: u64 = 0;
    const SERVICE: u64 = 1;
    const FETCHER: u64 = 2;
    const ARGUMENTS_MAX: usize = 512;
    const MB: u64 = 1_000_000;

    static ARGUMENTS: Buffer = Buffer(UnsafeCell::new([0; ARGUMENTS_MAX]));
    static LENGTH: AtomicUsize = AtomicUsize::new(0);
    static NET: AtomicU32 = AtomicU32::new(0);
    static APPS: AtomicU32 = AtomicU32::new(0);

    struct Buffer(UnsafeCell<[u8; ARGUMENTS_MAX]>);
    // SAFETY: written once by `run` before the worker starts, then only read.
    unsafe impl Sync for Buffer {}

    fn run(start: Startup<'_>) -> u32 {
        if let Some(window) = start.capability("packages") {
            return crate::service::run(&start, Endpoint(window));
        }
        let arguments = start.args().as_bytes();
        let (Some(net), Some(apps)) = (start.capability("net"), start.capability("apps")) else {
            return exit::DISK;
        };
        if arguments.len() > ARGUMENTS_MAX || crate::heap::init().is_err() {
            return exit::DISK;
        }
        NET.store(net.raw(), Ordering::Release);
        APPS.store(apps.raw(), Ordering::Release);
        // SAFETY: the worker does not exist yet; nothing else touches `ARGUMENTS`.
        unsafe { (&mut *ARGUMENTS.0.get())[..arguments.len()].copy_from_slice(arguments) };
        LENGTH.store(arguments.len(), Ordering::Release);
        if start_worker(false).is_err() {
            return exit::DISK;
        }
        // The worker ends the process with its exit code.
        libtoren::thread_exit()
    }

    /// Starts the thread that does the work, once. The heap is there.
    pub fn start_worker(is_service: bool) -> core::result::Result<(), libtoren::Error> {
        let job = if is_service { SERVICE } else { COMMAND };
        start_thread(STACK_BASE, job)
    }

    /// Starts [`crate::ahead`]'s thread, once.
    pub fn start_fetcher() -> core::result::Result<(), libtoren::Error> {
        start_thread(FETCHER_STACK_BASE, FETCHER)
    }

    fn start_thread(base: u64, job: u64) -> core::result::Result<(), libtoren::Error> {
        let base = libtoren::window(base);
        let flags = crate::heap::MAP_WRITE | crate::heap::MAP_ON_DEMAND;
        // SAFETY: the range from `base` is reserved for the stack of this one thread.
        unsafe {
            libtoren::mem_map(base, STACK_SIZE, flags)?;
            let entry = worker_start as *const () as u64;
            libtoren::thread_create(entry, base + STACK_SIZE, job)?;
        }
        Ok(())
    }

    libtoren::thread_entry!("packages_worker_start", worker_main);
    unsafe extern "C" {
        #[link_name = "packages_worker_start"]
        fn worker_start();
    }

    extern "C" fn worker_main(job: u64) -> ! {
        match job {
            SERVICE => crate::service::work(),
            FETCHER => crate::ahead::work(page(REPOSITORY)),
            _ => {}
        }
        let length = LENGTH.load(Ordering::Acquire);
        // SAFETY: written before the worker started, read-only since.
        let arguments = unsafe { &(&*ARGUMENTS.0.get())[..length] };
        let arguments = core::str::from_utf8(arguments).unwrap_or_default();
        libtoren::exit(match work(arguments) {
            Ok(true) => 0,
            Ok(false) => exit::NOTHING_TO_DO,
            Err(error) => code(error),
        })
    }

    fn work(arguments: &str) -> Result<bool> {
        const WRONG: Error = Error::Disk(0);
        let mut arguments = arguments.splitn(4, ' ');
        let root = arguments.next().and_then(|n| n.parse().ok()).ok_or(WRONG)?;
        let language = arguments.next().ok_or(WRONG)?;
        let command = arguments.next().ok_or(WRONG)?;
        let text = arguments.next().unwrap_or_default();
        let handle = |raw: &AtomicU32| Handle::from_raw(raw.load(Ordering::Acquire));
        let (net, apps) = (handle(&NET), handle(&APPS));
        let keys = Keys::parse(KEY)?;
        let net = Endpoint(net.map_err(|_| WRONG)?);
        let mut packages = Packages {
            server: Flathub::new(Some(net))?,
            disk: Folder::new(Service::new(Endpoint(apps.map_err(|_| WRONG)?)), root),
            keys: &keys,
            now: now()?,
            spare: SPARE,
            language,
        };
        match command {
            "list" => {
                let apps = packages.installed()?;
                for app in &apps {
                    write(&format!("{}  ({})\n", app.id, app.runtime));
                }
                Ok(!apps.is_empty())
            }
            "find" => {
                let shelf = packages.shelf()?;
                let found = toren_shelf::find(toren_shelf::apps(&shelf), text, language);
                for app in &found {
                    let mark = mark(app.is_verified());
                    let old = app.over().map_or("", |_| "  (!)");
                    let size = megabytes(app.size());
                    write(&format!("{mark} {}  {size} MB{old}\n", app.id));
                    if let Some(name) = app.name(language) {
                        let summary = app.summary(language).unwrap_or_default();
                        write(&format!("    {name}: {summary}\n"));
                    }
                }
                Ok(!found.is_empty())
            }
            "install" => {
                let mut shown = Shown::default();
                packages.install(text, &mut |progress| shown.show(progress))
            }
            "update" => {
                let outdated = packages.outdated()?;
                for id in &outdated {
                    let mut shown = Shown::default();
                    packages.install(id, &mut |progress| shown.show(progress))?;
                }
                Ok(!outdated.is_empty())
            }
            "remove" => packages.remove(text).map(|()| true),
            _ => Err(WRONG),
        }
    }

    /// Seconds since 1970.
    pub fn now() -> Result<u64> {
        let now = unix_time_ns().map_err(|_| Error::Server(why::TIME))?;
        Ok(now / SECOND)
    }

    /// The error as `exit` has it.
    pub fn code(error: Error) -> u32 {
        let (kind, detail) = match error {
            Error::Server(code) => (exit::SERVER, code),
            Error::Disk(code) => (exit::DISK, code),
            Error::Repository(error) => {
                // For whoever looks into it. The shell says it in the user's language.
                write(&format!("packages: {error:?}\n"));
                (exit::REPOSITORY, 0)
            }
            Error::Old => (exit::OLD, 0),
            Error::Unknown => (exit::UNKNOWN, 0),
            Error::NotInstalled => (exit::NOT_INSTALLED, 0),
            Error::Incomplete => (exit::INCOMPLETE, 0),
            Error::Stopped => (exit::STOPPED, 0),
            Error::NoMemory => (exit::NO_MEMORY, 0),
            Error::NoSpace(bytes) => (
                exit::NO_SPACE,
                u32::try_from(megabytes(bytes)).unwrap_or(exit::DETAIL),
            ),
        };
        kind | detail.min(exit::DETAIL)
    }

    /// The server, or `None` without a network.
    pub struct Flathub {
        net: Option<Endpoint>,
        server: Option<toren_web::Server<'static>>,
    }

    impl Flathub {
        pub fn new(net: Option<Endpoint>) -> Result<Self> {
            let page = page(REPOSITORY).ok_or(Error::Disk(0))?;
            let server = net.map(|net| toren_web::Server::new(net, page));
            Ok(Flathub { net, server })
        }
    }

    impl Drop for Flathub {
        fn drop(&mut self) {
            crate::ahead::end();
        }
    }

    impl Server for Flathub {
        fn get(
            &mut self,
            path: &str,
            most: u64,
            give: &mut dyn FnMut(&[u8]) -> Result<()>,
        ) -> Result<()> {
            let mut give = |piece: &[u8]| {
                if crate::service::is_stopped() {
                    return Err(Error::Stopped);
                }
                give(piece)
            };
            if let Some(result) = crate::ahead::get(path, &mut give) {
                return result;
            }
            let server = self.server.as_mut().ok_or(Error::Server(ERR_OFFLINE))?;
            server.get(path, most, &mut give).map_err(Error::Server)?
        }

        fn ahead(&mut self, path: &str, most: u64) {
            if let Some(net) = self.net {
                crate::ahead::begin(net, path, most);
            }
        }
    }

    /// What stands before an app's name. The shell says what they mean.
    fn mark(is_verified: bool) -> char {
        if is_verified { '+' } else { '?' }
    }

    /// A line for each tenth of what is fetched.
    #[derive(Default)]
    struct Shown {
        bytes: u64,
        tenths: u64,
    }

    impl Shown {
        fn show(&mut self, progress: Progress<'_>) {
            match progress {
                Progress::Publisher { id, is_verified } => {
                    write(&format!("{} {id}\n", mark(is_verified)));
                }
                Progress::Begins { name, bytes } => {
                    (self.bytes, self.tenths) = (bytes, 0);
                    write(&format!("{name}  {} MB\n", megabytes(bytes)));
                }
                Progress::Done(bytes) => {
                    let tenths = bytes.saturating_mul(10) / self.bytes.max(1);
                    if tenths > self.tenths {
                        self.tenths = tenths;
                        write(&format!("  {} %\n", tenths.saturating_mul(10)));
                    }
                }
                Progress::EndOfLife { name, why } => {
                    write(&format!("(!) {name}: \"{}\"\n", plain(why)));
                }
            }
        }
    }

    /// A stranger's text in one line, without what a console would obey.
    fn plain(text: &str) -> String {
        let clean = |c: char| if c.is_control() { ' ' } else { c };
        text.chars().take(300).map(clean).collect()
    }

    /// Rounded up.
    fn megabytes(bytes: u64) -> u64 {
        bytes.div_ceil(MB)
    }

    /// `debug_write` in pieces it takes whole.
    pub fn write(mut text: &str) {
        const PIECE: usize = 512;
        while !text.is_empty() {
            let mut n = text.len().min(PIECE);
            while !text.is_char_boundary(n) {
                n -= 1;
            }
            let _ = debug_write(&text[..n]);
            text = &text[n..];
        }
    }
}
