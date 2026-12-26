// SPDX-License-Identifier: MIT OR Apache-2.0
//! `tfs-client`: one file command against the TFS file service, then exit. The shell
//! starts it for its file commands (`ls`, `cat`, `write`, `mkdir`, `rm`, ...) with the command
//! as its arguments and a send capability `tfs`. It has no window: the terminal window runs
//! the shell itself (`user/terminal`). Output goes to the console (`debug_write`); the exit code is 0 on
//! success and 1 on any error. Needs no heap.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // shared with the server
mod protocol;

#[cfg(target_os = "none")]
#[path = "../../block-protocol.rs"]
#[allow(dead_code)] // shared with the drivers
mod blockproto;
#[cfg(target_os = "none")]
#[path = "../../gpt.rs"]
#[allow(dead_code)] // only the type names are used here
mod gpt;

#[cfg(target_os = "none")]
mod target {
    use crate::protocol::{
        self, ENTRY_HEADER, FAILURE, KIND_DIR, KIND_LINK, LIST, MKDIR, READ, REMOVE, RENAME, WRITE,
        error_text,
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
        /// The session supplied no file-service capability.
        MissingService,
        /// No answer or a malformed reply.
        Ipc,
        Usage,
        PathTooLong,
    }

    /// Where `own-file` maps the memory it fills. Nothing else in this program is there.
    const COPY: u64 = 0x3000_0000;

    /// `own-file <path>`: copy the file that the user has instead of the shipped file `path` into the
    /// memory `copy` (ADR-0064). The exit code is its length, which is why it is not a command of the
    /// shell: 0 is the original and 1 an error, as elsewhere, and no picture is that short.
    #[inline(never)] // its buffer must not be in the frame of `run`: the stack is 16 KiB
    fn own_file(start: &Startup<'_>, path: &[u8]) -> Result<u32, Fail> {
        let ep = start
            .capability("tfs")
            .map(Endpoint)
            .ok_or(Fail::MissingService)?;
        let mut buf = [0; MAX_MESSAGE];
        let reply = call(ep, &mut buf, protocol::SYSTEM_OWN, &[path])?;
        let size = reply
            .first_chunk::<8>()
            .map(|size| u64::from_le_bytes(*size))
            .ok_or(Fail::Ipc)?;
        if size == 0 {
            return Ok(0);
        }
        let copy = start.capability("copy").ok_or(Fail::Usage)?;
        // SAFETY: nothing else in this program is at `COPY`.
        let pages = unsafe { libtoren::mem_map_object(copy, libtoren::window(COPY), true) }
            .map_err(|_| Fail::Usage)?;
        if size == 1 || size > pages * 4096 {
            return Err(Fail::Code(protocol::ERR_TOO_LARGE));
        }
        // SAFETY: the object was just mapped writable with this many pages, and only this process
        // has it until it exits.
        let copy = unsafe {
            core::slice::from_raw_parts_mut(libtoren::window(COPY) as *mut u8, size as usize)
        };
        let mut at = 0;
        while at < copy.len() {
            let reply = call(ep, &mut buf, READ, &[&(at as u64).to_le_bytes(), path])?;
            let data = reply.get(8..).filter(|data| !data.is_empty());
            let data = data.ok_or(Fail::Ipc)?;
            let to = copy.get_mut(at..at + data.len()).ok_or(Fail::Ipc)?;
            to.copy_from_slice(data);
            at += data.len();
        }
        Ok(size as u32)
    }

    fn run(start: Startup<'_>) -> u32 {
        if let Some(path) = start.args().strip_prefix("own-file ") {
            return own_file(&start, path.as_bytes()).unwrap_or(1);
        }
        execute(
            start.capability("tfs").map(Endpoint),
            start.args(),
            &mut |text| {
                let _ = debug_write(text);
            },
        )
    }

    fn execute(ep: Option<Endpoint>, args: &str, sink: &mut dyn FnMut(&str)) -> u32 {
        let mut out = Out {
            sink,
            buf: [0; 1024],
            len: 0,
        };
        let args = args.trim();
        let (cmd, rest) = args.split_once(' ').unwrap_or((args, ""));
        let rest = rest.trim();
        let result = match ep {
            None => Err(Fail::MissingService),
            Some(ep) => command(ep, cmd, rest, &mut out),
        };
        let code = match result {
            Ok(()) => 0,
            Err(fail) => {
                let why = match fail {
                    Fail::Code(c) => error_text(c),
                    Fail::MissingService => "file service missing",
                    Fail::Ipc => "the file service does not answer",
                    Fail::Usage => {
                        "usage: ls [--json] [path] | cat <path> | write <path> <text> | mkdir <path> | rm <path> | mv <from> <to> | lsblk [--short]"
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
            "mv" => {
                let (from, to) = rest.split_once(' ').ok_or(Fail::Usage)?;
                let (to, from) = (to.trim(), absolute(from, &mut path)?);
                if to.is_empty() || to.contains(' ') {
                    return Err(Fail::Usage);
                }
                let mut target = [0; MAX_PATH];
                rename(ep, from, absolute(to, &mut target)?)
            }
            // The shell, before it turns the computer off (ADR-0064 section 5).
            "desktop-ran" if rest.is_empty() => {
                call(ep, &mut [0; MAX_MESSAGE], protocol::SYSTEM_RAN, &[]).map(drop)
            }
            "lsblk" if rest.is_empty() => lsblk(ep, out, false),
            "lsblk" if rest == "--short" => lsblk(ep, out, true),
            "powerbox-check" if !rest.is_empty() => {
                powerbox_check(ep, absolute(rest, &mut path)?, out)
            }
            _ => Err(Fail::Usage),
        }
    }

    #[inline(never)] // its buffer must not be in the frame of `powerbox_check`: the stack is 16 KiB
    fn refuses_paths(badged: Endpoint) -> bool {
        let mut buf = [0; MAX_MESSAGE];
        let answer = call(badged, &mut buf, LIST, &[&0u32.to_le_bytes(), b"/"]);
        matches!(answer, Err(Fail::Code(protocol::ERR_MALFORMED)))
    }

    /// `powerbox-check <folder>`: only with the powerbox's capability (the kernel's test case
    /// `tfs` gives it). Grants the folder as the powerbox would, then works only through the
    /// badged capabilities (`toren-fs`, ADR-0037): create, save, open, read, the refusals, and
    /// revocation. Prints one line per step and `powerbox-check pass` at the end.
    #[inline(never)] // its buffer must not be in the frame of `run`: the stack is 16 KiB
    fn powerbox_check(ep: Endpoint, folder: &[u8], out: &mut Out<'_>) -> Result<(), Fail> {
        use toren_fs::{Access, FileError, Grantor, Kind};
        const APP: u64 = 42;
        let fail = |e: FileError| match e {
            FileError::Transport => Fail::Ipc,
            FileError::Denied => Fail::Code(protocol::ERR_DENIED),
            FileError::NotFound => Fail::Code(protocol::ERR_NOT_FOUND),
            FileError::Other(code) => Fail::Code(code),
            _ => Fail::Code(protocol::ERR_INTERNAL),
        };
        let mut step = |name: &str, ok: bool| {
            let _ = writeln!(
                out,
                "powerbox-check {name} {}",
                if ok { "ok" } else { "FAIL" }
            );
            ok
        };
        let grantor = Grantor(ep);
        let dir = grantor
            .grant(folder, Access::ReadWrite, APP)
            .map_err(fail)?;
        let mut pass = step("grant", dir.kind == Kind::Folder);
        let file = dir
            .handle
            .create(b"picked.txt", Kind::File, Access::ReadWrite)
            .map_err(fail)?;
        pass &= step("save", file.replace(b"saved through a grant").is_ok());
        let (again, kind) = dir.handle.open(b"picked.txt", Access::Read).map_err(fail)?;
        let mut text = [0u8; 64];
        let read = again.read_at(0, &mut text).map_err(fail)?;
        pass &= step(
            "read",
            kind == Kind::File && &text[..read.0] == b"saved through a grant" && read.1 == 21,
        );
        let stat = again.stat().map_err(fail)?;
        pass &= step(
            "stat",
            stat.name() == b"picked.txt" && !stat.writable && stat.size == 21,
        );
        pass &= step("read-only", again.replace(b"x") == Err(FileError::Denied));
        pass &= step(
            "no-escape",
            dir.handle.open(b"../readme.txt", Access::Read).err() == Some(FileError::InvalidName),
        );
        // A badged capability reaches no path op.
        pass &= step("no-paths", refuses_paths(Endpoint(file.handle())));
        let mut names = 0;
        let listed = dir
            .handle
            .list(0, |e| names += usize::from(e.name == b"picked.txt"));
        pass &= step("list", listed.is_ok() && names == 1);
        pass &= step("revoke", grantor.revoke_app(APP) == Ok(3));
        pass &= step(
            "revoked",
            file.stat().err() == Some(FileError::Revoked)
                && dir.handle.list(0, |_| {}).err() == Some(FileError::Revoked),
        );
        if !pass {
            return Err(Fail::Code(protocol::ERR_INTERNAL));
        }
        let _ = writeln!(out, "powerbox-check pass");
        Ok(())
    }

    /// A size in bytes, with a binary unit.
    struct Size(u64);

    impl core::fmt::Display for Size {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            let units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
            let mut unit = 0;
            let mut whole = self.0;
            let mut tenths = 0;
            while whole >= 1024 && unit + 1 < units.len() {
                tenths = (whole % 1024) * 10 / 1024;
                whole /= 1024;
                unit += 1;
            }
            let mut b = [0u8; 24];
            let mut w = Buf(&mut b, 0);
            let _ = if unit == 0 {
                write!(w, "{whole} B")
            } else {
                write!(w, "{whole}.{tenths} {}", units[unit])
            };
            f.pad(core::str::from_utf8(&w.0[..w.1]).unwrap_or(""))
        }
    }

    /// A small text buffer for padded columns.
    struct Buf<'a>(&'a mut [u8], usize);

    impl Write for Buf<'_> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let end = self.1 + s.len();
            if end > self.0.len() {
                return Err(core::fmt::Error);
            }
            self.0[self.1..end].copy_from_slice(s.as_bytes());
            self.1 = end;
            Ok(())
        }
    }

    /// A GPT type GUID in its text form.
    struct GuidText<'a>(&'a [u8]);

    impl core::fmt::Display for GuidText<'_> {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            let g = self.0;
            let mut b = [0u8; 40];
            let mut w = Buf(&mut b, 0);
            let _ = write!(
                w,
                "{:08X}-{:04X}-{:04X}-{:02X}{:02X}-",
                u32::from_le_bytes([g[0], g[1], g[2], g[3]]),
                u16::from_le_bytes([g[4], g[5]]),
                u16::from_le_bytes([g[6], g[7]]),
                g[8],
                g[9]
            );
            for x in &g[10..16] {
                let _ = write!(w, "{x:02X}");
            }
            f.pad(core::str::from_utf8(&w.0[..w.1]).unwrap_or(""))
        }
    }

    /// Text from the disk (ASCII, zero-padded) without its padding.
    fn ascii(b: &[u8]) -> &str {
        let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        core::str::from_utf8(&b[..end]).unwrap_or("?").trim()
    }

    /// A GPT partition name (UTF-16LE, zero-padded) as printable text: control and format
    /// characters (bidi overrides, zero-width ones) become `?`, so a hostile name cannot
    /// rearrange or hide the listing.
    fn partition_name(raw: &[u8], out: &mut Out<'_>, width: usize) {
        let units = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .take_while(|&u| u != 0);
        let mut n = 0;
        for c in char::decode_utf16(units) {
            let c = match c {
                Ok(c)
                    if !c.is_control()
                        && !matches!(c as u32, 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f | 0xfeff | 0xad) =>
                {
                    c
                }
                _ => '?',
            };
            let _ = out.write_char(c);
            n += 1;
        }
        if n == 0 {
            let _ = out.write_char('-');
            n = 1;
        }
        for _ in n..width {
            let _ = out.write_char(' ');
        }
    }

    /// `lsblk`: the disk behind the file service and its partitions.
    /// `short` (`hwinfo`): the disk line with a partition count, no table.
    #[inline(never)] // its buffer must not be in the frame of `run`: the stack is 16 KiB
    fn lsblk(ep: Endpoint, out: &mut Out<'_>, short: bool) -> Result<(), Fail> {
        use crate::blockproto::*;
        let mut buf = [0; MAX_MESSAGE];
        let mut from = 0u32;
        let mut warning;
        let mut table_kind;
        loop {
            let reply = call(ep, &mut buf, protocol::DISKS, &[&from.to_le_bytes()])?;
            if reply.len() < DESCRIBE_HEADER {
                return Err(Fail::Ipc);
            }
            let u32_at = |at: usize| {
                u32::from_le_bytes([reply[at], reply[at + 1], reply[at + 2], reply[at + 3]])
            };
            let u64_at = |at: usize| {
                let mut v = [0; 8];
                v.copy_from_slice(&reply[at..at + 8]);
                u64::from_le_bytes(v)
            };
            let sectors = u64_at(D_SECTORS);
            let sector = u64::from(u32_at(D_SECTOR_SIZE));
            let table = reply[D_TABLE];
            warning = reply[D_STATUS];
            table_kind = table;
            let served = u32::from(u16::from_le_bytes([reply[D_SERVED], reply[D_SERVED + 1]]));
            let total = u32_at(D_TOTAL);
            let count = u32_at(D_COUNT) as usize;
            if reply.len() < DESCRIBE_HEADER + count * RECORD {
                return Err(Fail::Ipc);
            }
            if from == 0 {
                let model = ascii(&reply[D_MODEL..D_MODEL + 40]);
                let _ = writeln!(
                    out,
                    "disk 0: {}, model {}, {} ({} sectors of {} B), {}",
                    ascii(&reply[D_DRIVER..D_DRIVER + 12]),
                    if model.is_empty() { "-" } else { model },
                    Size(sectors.saturating_mul(sector)),
                    sectors,
                    sector,
                    match table {
                        TABLE_GPT => "GPT",
                        TABLE_MBR => "MBR (no GPT): read-only, not used",
                        TABLE_DAMAGED => "damaged partition table: not used",
                        _ => "no partition table: not used",
                    }
                );
                if short {
                    let _ = writeln!(
                        out,
                        "  {total} partition(s), {}",
                        if served != 0 {
                            "one served"
                        } else {
                            "none served"
                        }
                    );
                }
                if table == TABLE_DAMAGED {
                    let _ = writeln!(out, "  reason: {}", ascii(&reply[D_REASON..D_REASON + 48]));
                }
                if reply[D_FAILED] != 0 {
                    let _ = writeln!(
                        out,
                        "  the disk failed: the driver refuses further requests"
                    );
                }
                if total > 0 && !short {
                    let _ = writeln!(
                        out,
                        "  {:>3}  {:<36}  {:<20}  {:>12}  {:>10}",
                        "#", "TYPE", "NAME", "START LBA", "SIZE"
                    );
                }
            }
            let rows = if short { 0 } else { count };
            for r in reply[DESCRIBE_HEADER..DESCRIBE_HEADER + rows * RECORD]
                .as_chunks::<RECORD>()
                .0
            {
                let number = u32::from_le_bytes([r[0], r[1], r[2], r[3]]);
                let mut v = [0; 8];
                v.copy_from_slice(&r[R_FIRST..R_FIRST + 8]);
                let first = u64::from_le_bytes(v);
                v.copy_from_slice(&r[R_LAST..R_LAST + 8]);
                let last = u64::from_le_bytes(v);
                let bytes = last
                    .saturating_sub(first)
                    .saturating_add(1)
                    .saturating_mul(sector);
                let _ = write!(out, "  {number:>3}  ");
                if table == TABLE_MBR {
                    let kind = r[R_MBR_TYPE];
                    match crate::gpt::mbr_type_name(kind) {
                        Some(n) => {
                            let _ = write!(out, "{n:<36}");
                        }
                        None => {
                            let _ = write!(out, "MBR type {kind:02x}{:<24}", "");
                        }
                    }
                    let _ = write!(out, "  {:<20}", "-");
                } else {
                    let kind = &r[R_TYPE..R_TYPE + 16];
                    match <&[u8; 16]>::try_from(kind)
                        .ok()
                        .and_then(crate::gpt::type_name)
                    {
                        Some(n) => {
                            let _ = write!(out, "{n:<36}");
                        }
                        None => {
                            let _ = write!(out, "{:<36}", GuidText(kind));
                        }
                    }
                    let _ = write!(out, "  ");
                    partition_name(&r[R_NAME..R_NAME + 72], out, 20);
                }
                let _ = write!(out, "  {first:>12}  {:>10}", Size(bytes));
                if served != 0 && number == served && table == TABLE_GPT {
                    let _ = write!(
                        out,
                        "  served{}",
                        if reply[D_READ_ONLY] != 0 {
                            " (read-only)"
                        } else {
                            ""
                        }
                    );
                }
                let _ = writeln!(out);
            }
            from = from.saturating_add(count as u32);
            if short || count == 0 || from >= total {
                break;
            }
        }
        // The status line comes last, after the table it describes.
        if table_kind == TABLE_MBR {
            for (bit, text) in crate::gpt::MBR_PROBLEMS {
                if warning & bit != 0 {
                    let _ = writeln!(out, "  warning: {text}");
                }
            }
        } else if warning == crate::gpt::BACKUP_MOVED {
            let _ = writeln!(
                out,
                "  the partition table was made for a smaller disk; the space after it is not used"
            );
        } else if warning != 0 {
            let _ = write!(out, "  warning:");
            for (bit, text) in [
                (
                    crate::gpt::PRIMARY_BAD,
                    " primary GPT damaged, using the backup;",
                ),
                (crate::gpt::BACKUP_BAD, " backup GPT damaged;"),
                (crate::gpt::MISMATCH, " primary and backup GPT differ;"),
                (crate::gpt::NO_PROTECTIVE_MBR, " no protective MBR;"),
                (
                    crate::gpt::BACKUP_MOVED,
                    " backup GPT not at the end of the disk;",
                ),
                (
                    crate::gpt::NONSTANDARD,
                    " table outside the standard GPT areas;",
                ),
            ] {
                if warning & bit != 0 {
                    let _ = write!(out, "{text}");
                }
            }
            let _ = writeln!(
                out,
                " Toren only reads this disk until the table is repaired"
            );
        }
        Ok(())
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

    #[inline(never)] // its buffer must not be in the frame of `run`: the stack is 16 KiB
    fn simple(ep: Endpoint, op: u32, path: &[u8]) -> Result<(), Fail> {
        let mut buf = [0; MAX_MESSAGE];
        call(ep, &mut buf, op, &[path]).map(drop)
    }

    #[inline(never)] // its buffer must not be in the frame of `run`: the stack is 16 KiB
    fn rename(ep: Endpoint, from: &[u8], to: &[u8]) -> Result<(), Fail> {
        let mut buf = [0; MAX_MESSAGE];
        let from_len = u16::try_from(from.len()).map_err(|_| Fail::PathTooLong)?;
        call(ep, &mut buf, RENAME, &[&from_len.to_le_bytes(), from, to]).map(drop)
    }

    #[inline(never)] // its buffer must not be in the frame of `run`: the stack is 16 KiB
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

    #[inline(never)] // its buffer must not be in the frame of `run`: the stack is 16 KiB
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

    #[inline(never)] // its buffer must not be in the frame of `run`: the stack is 16 KiB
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
                let link = head[0] == KIND_LINK;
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
                        if dir {
                            "dir"
                        } else if link {
                            "link"
                        } else {
                            "file"
                        }
                    );
                } else if dir {
                    let _ = out.write_str("   <DIR>  ");
                    name(out, n, false);
                    let _ = out.write_str("/\n");
                } else if link {
                    let _ = out.write_str("  <LINK>  ");
                    name(out, n, false);
                    let _ = out.write_str("\n");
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
