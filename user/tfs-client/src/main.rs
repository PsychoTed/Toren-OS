// SPDX-License-Identifier: MIT OR Apache-2.0
//! `tfs-client`: one file command against the TFS file service, then exit. The kernel shell
//! starts it for `ls`, `cat`, `write`, `mkdir` and `rm` with the command as its arguments and
//! a send capability `tfs`. Output goes to the console (`debug_write`); the exit code is 0 on
//! success and 1 on any error. Needs no heap.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // shared with the server
mod protocol;

#[cfg(any(target_os = "none", test))]
mod editor;
#[cfg(target_os = "none")]
#[path = "../../gui-control-pixels.rs"]
mod pixels;
#[cfg(target_os = "none")]
mod window;

#[cfg(target_os = "none")]
mod target {
    use crate::protocol::{
        self, ENTRY_HEADER, FAILURE, KIND_DIR, LIST, MKDIR, READ, REMOVE, WRITE, error_text,
    };
    use core::fmt::Write;
    use libtoren::{
        Deadline, Endpoint, Message, clock_get, debug_write,
        startup::Startup,
        wire::{HEADER_SIZE, MAX_MESSAGE},
    };

    libtoren::entry!(run);

    /// Longest path, in bytes.
    const MAX_PATH: usize = 1024;

    /// UTF-8 output buffered before sending it to the caller’s sink.
    struct Out<'a> {
        sink: &'a mut dyn FnMut(&str),
        buf: [u8; 1024],
        len: usize,
    }

    impl Out<'_> {
        fn flush(&mut self) {
            if let Ok(s) = core::str::from_utf8(&self.buf[..self.len]) {
                (self.sink)(s);
            }
            self.len = 0;
        }

        /// Bytes that may not be UTF-8: invalid sequences become U+FFFD, and a sequence cut at
        /// the end is kept in `carry` for the next call.
        fn bytes(&mut self, carry: &mut ([u8; 4], usize), mut data: &[u8]) {
            // Finish a sequence cut by the previous piece, one byte at a time. An invalid one
            // is replaced as a whole.
            while carry.1 > 0 && !data.is_empty() {
                carry.0[carry.1] = data[0];
                carry.1 += 1;
                data = &data[1..];
                match core::str::from_utf8(&carry.0[..carry.1]) {
                    Ok(s) => {
                        let _ = self.write_str(s);
                        carry.1 = 0;
                    }
                    Err(e) if e.error_len().is_none() && carry.1 < 4 => {}
                    Err(_) => {
                        let _ = self.write_str("\u{fffd}");
                        carry.1 = 0;
                    }
                }
            }
            while !data.is_empty() {
                match core::str::from_utf8(data) {
                    Ok(s) => {
                        let _ = self.write_str(s);
                        return;
                    }
                    Err(e) => {
                        let (good, rest) = data.split_at(e.valid_up_to());
                        let _ = self.write_str(core::str::from_utf8(good).unwrap_or(""));
                        match e.error_len() {
                            Some(bad) => {
                                let _ = self.write_str("\u{fffd}");
                                data = &rest[bad..];
                            }
                            None => {
                                carry.0[..rest.len()].copy_from_slice(rest);
                                carry.1 = rest.len();
                                return;
                            }
                        }
                    }
                }
            }
        }
    }

    impl Write for Out<'_> {
        fn write_str(&mut self, mut s: &str) -> core::fmt::Result {
            while !s.is_empty() {
                if self.len == self.buf.len() {
                    self.flush();
                }
                let mut n = s.len().min(self.buf.len() - self.len);
                while !s.is_char_boundary(n) {
                    n -= 1;
                }
                if n == 0 {
                    self.flush();
                    continue;
                }
                self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
                self.len += n;
                s = &s[n..];
            }
            Ok(())
        }
    }

    /// Why a command failed.
    enum Fail {
        /// The service answered with this code.
        Code(u32),
        /// No answer (no service, or a malformed reply).
        Ipc,
        Usage,
        PathTooLong,
    }

    fn run(start: Startup<'_>) -> u32 {
        if let Some(gui) = start.capability("gui") {
            return match crate::window::run(start, gui) {
                Ok(()) => 0,
                Err(error) => {
                    let _ = debug_write("gui-terminal: FAIL ");
                    let _ = debug_write(error);
                    let _ = debug_write("\n");
                    1
                }
            };
        }
        execute(
            start.capability("tfs").map(Endpoint),
            start.args(),
            &mut |text| {
                let _ = debug_write(text);
            },
        )
    }

    pub(crate) fn execute(ep: Option<Endpoint>, args: &str, sink: &mut dyn FnMut(&str)) -> u32 {
        let mut out = Out {
            sink,
            buf: [0; 1024],
            len: 0,
        };
        let args = args.trim();
        let (cmd, rest) = args.split_once(' ').unwrap_or((args, ""));
        let rest = rest.trim();
        let result = match ep {
            None => Err(Fail::Ipc),
            Some(ep) => command(ep, cmd, rest, &mut out),
        };
        let code = match result {
            Ok(()) => 0,
            Err(fail) => {
                let why = match fail {
                    Fail::Code(c) => error_text(c),
                    Fail::Ipc => "the file service does not answer",
                    Fail::Usage => {
                        "usage: ls [--json] [path] | cat <path> | write <path> <text> | mkdir <path> | rm <path>"
                    }
                    Fail::PathTooLong => "path too long",
                };
                let _ = writeln!(out, "{cmd}: {why}");
                1
            }
        };
        out.flush();
        code
    }

    /// `p` as an absolute path in `buf`: `docs/a` becomes `/docs/a` (there is no working
    /// directory yet).
    fn absolute<'a>(p: &str, buf: &'a mut [u8; MAX_PATH]) -> Result<&'a [u8], Fail> {
        let slash = usize::from(!p.starts_with('/'));
        let len = slash + p.len();
        if len > MAX_PATH {
            return Err(Fail::PathTooLong);
        }
        buf[0] = b'/';
        buf[slash..len].copy_from_slice(p.as_bytes());
        Ok(&buf[..len])
    }

    fn command(ep: Endpoint, cmd: &str, rest: &str, out: &mut Out<'_>) -> Result<(), Fail> {
        let mut path = [0; MAX_PATH];
        match cmd {
            "ls" => {
                let (json, p) = match rest.strip_prefix("--json") {
                    Some(p) => (true, p.trim()),
                    None => (false, rest),
                };
                let p = if p.is_empty() { "/" } else { p };
                list(ep, absolute(p, &mut path)?, json, out)
            }
            "cat" if !rest.is_empty() => cat(ep, absolute(rest, &mut path)?, out),
            "write" => {
                let (p, text) = rest.split_once(' ').ok_or(Fail::Usage)?;
                write(ep, absolute(p, &mut path)?, text.trim_start().as_bytes())
            }
            "mkdir" if !rest.is_empty() => simple(ep, MKDIR, absolute(rest, &mut path)?),
            "rm" if !rest.is_empty() => simple(ep, REMOVE, absolute(rest, &mut path)?),
            _ => Err(Fail::Usage),
        }
    }

    /// Send one request: `parts` concatenated as its payload. Returns the reply payload.
    fn call<'b>(
        ep: Endpoint,
        buf: &'b mut [u8; MAX_MESSAGE],
        op: u32,
        parts: &[&[u8]],
    ) -> Result<&'b [u8], Fail> {
        let len: usize = parts.iter().map(|p| p.len()).sum();
        let size = protocol::encode(buf, op, len).map_err(|_| Fail::PathTooLong)?;
        let mut at = HEADER_SIZE;
        for p in parts {
            buf[at..at + p.len()].copy_from_slice(p);
            at += p.len();
        }
        let deadline = clock_get()
            .map_err(|_| Fail::Ipc)?
            .saturating_add(10_000_000_000)
            .min(u64::MAX - 1);
        let reply_len = {
            let mut message = Message::new(buf).map_err(|_| Fail::Ipc)?;
            message.set_len(size).map_err(|_| Fail::Ipc)?;
            ep.call(&mut message, Deadline::At(deadline))
                .map_err(|_| Fail::Ipc)?;
            if message.caps().next().is_some() {
                return Err(Fail::Ipc);
            }
            message.bytes().len()
        };
        let packet = protocol::decode(&buf[..reply_len]).map_err(|_| Fail::Ipc)?;
        let payload_at = HEADER_SIZE;
        let payload_len = packet.payload.len();
        match packet.op {
            FAILURE => {
                let code = packet.payload.get(..4).ok_or(Fail::Ipc)?;
                Err(Fail::Code(u32::from_le_bytes([
                    code[0], code[1], code[2], code[3],
                ])))
            }
            o if o == op => Ok(&buf[payload_at..payload_at + payload_len]),
            _ => Err(Fail::Ipc),
        }
    }

    fn simple(ep: Endpoint, op: u32, path: &[u8]) -> Result<(), Fail> {
        let mut buf = [0; MAX_MESSAGE];
        call(ep, &mut buf, op, &[path]).map(drop)
    }

    fn write(ep: Endpoint, path: &[u8], text: &[u8]) -> Result<(), Fail> {
        let mut buf = [0; MAX_MESSAGE];
        let path_len = u16::try_from(path.len()).map_err(|_| Fail::PathTooLong)?;
        let room = (MAX_MESSAGE - HEADER_SIZE)
            .checked_sub(10 + path.len())
            .filter(|r| *r > 0)
            .ok_or(Fail::PathTooLong)?;
        // The text, then a line end, as `echo` would write it.
        let mut offset = 0u64;
        let mut pieces = text.chunks(room).chain(core::iter::once(&b"\n"[..]));
        for piece in &mut pieces {
            call(
                ep,
                &mut buf,
                WRITE,
                &[&offset.to_le_bytes(), &path_len.to_le_bytes(), path, piece],
            )?;
            offset += piece.len() as u64;
        }
        Ok(())
    }

    fn cat(ep: Endpoint, path: &[u8], out: &mut Out<'_>) -> Result<(), Fail> {
        let mut buf = [0; MAX_MESSAGE];
        let mut offset = 0u64;
        let mut carry = ([0u8; 4], 0usize);
        loop {
            let reply = call(ep, &mut buf, READ, &[&offset.to_le_bytes(), path])?;
            let data = reply.get(8..).ok_or(Fail::Ipc)?;
            if data.is_empty() {
                break;
            }
            offset += data.len() as u64;
            out.bytes(&mut carry, data);
        }
        if carry.1 > 0 {
            let _ = out.write_str("\u{fffd}");
        }
        Ok(())
    }

    /// Print a name: text as UTF-8 (lossy), escaped for JSON if `json`.
    fn name(out: &mut Out<'_>, name: &[u8], json: bool) {
        let mut rest = name;
        while !rest.is_empty() {
            let (good, bad) = match core::str::from_utf8(rest) {
                Ok(s) => (s, 0),
                Err(e) => (
                    core::str::from_utf8(&rest[..e.valid_up_to()]).unwrap_or(""),
                    e.error_len().unwrap_or(rest.len() - e.valid_up_to()),
                ),
            };
            if json {
                for c in good.chars() {
                    let _ = match c {
                        '"' => out.write_str("\\\""),
                        '\\' => out.write_str("\\\\"),
                        c if (c as u32) < 0x20 => write!(out, "\\u{:04x}", c as u32),
                        c => out.write_char(c),
                    };
                }
            } else {
                let _ = out.write_str(good);
            }
            if bad > 0 {
                let _ = out.write_str("\u{fffd}");
            }
            rest = &rest[good.len() + bad..];
        }
    }

    fn list(ep: Endpoint, path: &[u8], json: bool, out: &mut Out<'_>) -> Result<(), Fail> {
        let mut buf = [0; MAX_MESSAGE];
        let (mut seen, mut files, mut dirs, mut bytes) = (0u32, 0u32, 0u32, 0u64);
        if json {
            let _ = out.write_str("{\"path\":\"");
            name(out, path, true);
            let _ = out.write_str("\",\"entries\":[");
        }
        loop {
            let reply = call(ep, &mut buf, LIST, &[&seen.to_le_bytes(), path])?;
            let total = reply
                .get(..4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .ok_or(Fail::Ipc)?;
            let mut at = 4;
            while at < reply.len() {
                let head = reply.get(at..at + ENTRY_HEADER).ok_or(Fail::Ipc)?;
                let end = at + ENTRY_HEADER + head[1] as usize;
                let n = reply.get(at + ENTRY_HEADER..end).ok_or(Fail::Ipc)?;
                let size = u64::from_le_bytes(head[2..10].try_into().map_err(|_| Fail::Ipc)?);
                let dir = head[0] == KIND_DIR;
                if json {
                    let _ = out.write_str(if seen > 0 {
                        ",{\"name\":\""
                    } else {
                        "{\"name\":\""
                    });
                    name(out, n, true);
                    let _ = write!(
                        out,
                        "\",\"kind\":\"{}\",\"size\":{size}}}",
                        if dir { "dir" } else { "file" }
                    );
                } else if dir {
                    let _ = out.write_str("   <DIR>  ");
                    name(out, n, false);
                    let _ = out.write_str("/\n");
                } else {
                    let _ = write!(out, "{size:>8}  ");
                    name(out, n, false);
                    let _ = out.write_str("\n");
                }
                if dir {
                    dirs += 1
                } else {
                    files += 1;
                    bytes += size
                }
                seen += 1;
                at = end;
            }
            if seen >= total || at == 4 {
                break;
            }
        }
        if json {
            let _ = out.write_str("]}\n");
        } else {
            let _ = writeln!(out, "{files} file(s), {dirs} dir(s), {bytes} bytes");
        }
        Ok(())
    }
}
