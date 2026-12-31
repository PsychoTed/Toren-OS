// SPDX-License-Identifier: MIT OR Apache-2.0

//! An app with a window (`window` beside it) that all the time tries what the user can let it do or not. Each line says what
//! has changed: `internet yes`, `home no`. It keeps a connection to each server, and says `lost` when one breaks off.
//! The same for one of the user's files, which it keeps open. A process of
//! its own has that file mapped, and says `mapped`. It is ended when the memory is taken away.

use std::env::current_exe;
use std::ffi::{c_int, c_void};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::net::{SocketAddr, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::process::{Child, Command};
use std::time::Duration;

const SERVERS: [(&str, &str); 2] = [("internet", "192.0.2.7:80"), ("home", "10.0.2.2:80")];
/// Longer than the user has to answer a question about the home network.
const PATIENCE: Duration = Duration::from_secs(90);
const PAUSE: Duration = Duration::from_millis(200);

/// In the user's home, by the way that programs know.
const LETTER: &str = "/home/Documents/letter.txt";

/// The user's file, if it can be read. What is not for apps must not be there.
fn letter() -> Option<File> {
    let file = File::open(LETTER).ok().filter(can_read)?;
    let names = fs::read_dir("/user").unwrap();
    let mut names = names.map(|entry| entry.unwrap().file_name());
    let is_hidden = |name: &str| ["apps", "settings", ".trash"].contains(&name);
    if names.any(|name| is_hidden(name.to_str().unwrap()))
        || fs::metadata("/user/apps").is_ok()
        || fs::read_dir("/user/apps/linux").is_ok()
        || fs::create_dir("/user/apps").is_ok()
    {
        println!("rights: files too many");
    }
    Some(file)
}

unsafe extern "C" {
    fn mmap(
        at: *mut c_void,
        len: usize,
        protection: c_int,
        how: c_int,
        file: c_int,
        from: i64,
    ) -> *mut c_void;
}

/// Go on looking at the file in memory that is shared with it.
fn keep_mapped() -> ! {
    const READ_AND_WRITE: c_int = 3;
    const SHARED: c_int = 1;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(LETTER)
        .unwrap();
    // SAFETY: a new mapping, which is only read.
    let at = unsafe {
        mmap(
            std::ptr::null_mut(),
            5,
            READ_AND_WRITE,
            SHARED,
            file.as_raw_fd(),
            0,
        )
    };
    assert_ne!(at as isize, -1);
    // SAFETY: as long as it is there. Then the process ends, which is what this is for.
    let first = || unsafe { at.cast::<u8>().read_volatile() };
    assert_eq!(first(), b'h');
    println!("rights: files mapped");
    loop {
        first();
        std::thread::sleep(PAUSE);
    }
}

fn can_read(file: &File) -> bool {
    let mut text = [0; 5];
    file.read_exact_at(&mut text, 0).is_ok() && text == *b"hello"
}

/// Whether the other side is still there. It never says anything.
fn is_there(mut connection: &TcpStream) -> bool {
    match connection.read(&mut [0]) {
        Err(error) => error.kind() == ErrorKind::WouldBlock,
        Ok(_) => false,
    }
}

fn main() {
    if std::env::args().any(|arg| arg == "map") {
        keep_mapped();
    }
    let window = current_exe().unwrap().with_file_name("window");
    let mut window = Command::new(window).spawn().unwrap();
    let mut known = [None; 2];
    let mut connections = [None, None];
    let (mut had, mut file) = (None, None::<File>);
    let mut mapping = None::<Child>;
    while window.try_wait().unwrap().is_none() {
        if file.as_ref().is_some_and(|own| !can_read(own)) {
            println!("rights: files lost");
            file = None;
        }
        let fresh = letter();
        let can = fresh.is_some();
        if had.replace(can) != Some(can) {
            println!("rights: files {}", if can { "yes" } else { "no" });
        }
        file = file.or(fresh);
        if let Some(own) = &mut mapping
            && let Some(status) = own.try_wait().unwrap()
        {
            println!("rights: files unmapped ({status})");
            mapping = None;
        }
        if can && mapping.is_none() {
            mapping = Some(
                Command::new(current_exe().unwrap())
                    .arg("map")
                    .spawn()
                    .unwrap(),
            );
        }
        for (at, (name, address)) in SERVERS.into_iter().enumerate() {
            let own: &mut Option<TcpStream> = &mut connections[at];
            if own.as_ref().is_some_and(|own| !is_there(own)) {
                println!("rights: {name} lost");
                *own = None;
            }
            let address: SocketAddr = address.parse().unwrap();
            let fresh = TcpStream::connect_timeout(&address, PATIENCE);
            let can = fresh.is_ok();
            if known[at].replace(can) != Some(can) {
                println!("rights: {name} {}", if can { "yes" } else { "no" });
            }
            if let (None, Ok(fresh)) = (&own, fresh) {
                fresh.set_nonblocking(true).unwrap();
                *own = Some(fresh);
            }
        }
        std::thread::sleep(PAUSE);
    }
    if let Some(mut own) = mapping {
        let _ = own.kill();
    }
}
