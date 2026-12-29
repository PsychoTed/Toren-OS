// SPDX-License-Identifier: MIT OR Apache-2.0

//! An app with a window (`window` beside it) that all the time tries what the user can let it do or not. Each line says what
//! has changed: `internet yes`, `home no`. It keeps a connection to each server, and says `lost` when one breaks off.

use std::env::current_exe;
use std::io::{ErrorKind, Read};
use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::time::Duration;

const SERVERS: [(&str, &str); 2] = [("internet", "192.0.2.7:80"), ("home", "10.0.2.2:80")];
/// Longer than the user has to answer a question about the home network.
const PATIENCE: Duration = Duration::from_secs(90);
const PAUSE: Duration = Duration::from_millis(200);

/// Whether the other side is still there. It never says anything.
fn is_there(mut connection: &TcpStream) -> bool {
    match connection.read(&mut [0]) {
        Err(error) => error.kind() == ErrorKind::WouldBlock,
        Ok(_) => false,
    }
}

fn main() {
    let window = current_exe().unwrap().with_file_name("window");
    let mut window = Command::new(window).spawn().unwrap();
    let mut known = [None; 2];
    let mut connections = [None, None];
    while window.try_wait().unwrap().is_none() {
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
}
