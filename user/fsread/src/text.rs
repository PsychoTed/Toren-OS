// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pure helpers for `fsread`'s output and command line, tested on the host.

use core::fmt::{self, Write};

/// A command, parsed from the program's arguments.
#[derive(Debug, PartialEq, Eq)]
pub enum Command<'a> {
    /// The disk's partitions and the file system on each.
    List,
    /// A directory of partition `part` (default `/`).
    Ls { part: u32, path: &'a str },
    /// A file of partition `part`, printed.
    Cat { part: u32, path: &'a str },
    /// A file of partition `part`, copied into the TFS file service at `to`.
    Copy {
        part: u32,
        from: &'a str,
        to: &'a str,
    },
    /// TFS file `from` written to partition `part` (FAT or exFAT) as the new file `to`.
    Put {
        part: u32,
        from: &'a str,
        to: &'a str,
    },
    /// A new directory on partition `part` (FAT or exFAT).
    Mkdir { part: u32, path: &'a str },
    /// A file or an empty directory of partition `part` (FAT or exFAT) deleted.
    Rm { part: u32, path: &'a str },
    /// Test cases only (not in the usage): requests the driver must refuse on partition
    /// `part` (out of range, misaligned, any write), and its last sector, which it must serve.
    Limits { part: u32 },
    /// Test cases only: through the FAT/exFAT write endpoint (`block-fat`), write a sector of
    /// partition `part`, read it back, restore it, and check the requests it must refuse.
    FatCheck { part: u32 },
    /// Test cases only: `block-fat` must refuse to open partition `part`.
    FatDeny { part: u32 },
    /// The kernel's own (ADR-0046): is there one GPT partition named `TOREN-LOGS`? Writes nothing.
    FindLog,
    /// The kernel's own (ADR-0046): the `log` memory capability's first `size`
    /// bytes written as file `name` (letters, digits, `.`, `-`, `_`) to the root of the one
    /// GPT partition named `TOREN-LOGS` (FAT or exFAT).
    PutLog { size: u64, name: &'a str },
    /// The kernel's own (ADR-0058): is there one file [`UPDATE`] on the disk, and how large is it?
    FindUpdate,
    /// The kernel's own (ADR-0058): that file, read into the `file` memory capability, which is
    /// as large as `FindUpdate` said.
    ReadUpdate,
}

/// The update file on a USB stick, in the root of any partition (docs/INSTALLER.md).
pub const UPDATE: &str = "/toren.update";
/// The largest one: more than a system slot holds.
pub const UPDATE_MAX: u64 = 128 << 20;
/// `findupdate`'s exit status is this and the file's size in pages.
pub const UPDATE_FOUND: u32 = 1 << 16;

/// A log file name for `putlog`: 1 to 64 of letters, digits, `.`, `-` and `_`, not starting
/// with a dot.
/// At most [`MAX_LOG_NAME`] bytes: the kernel's machine name (two 24-character slugs, a hash)
/// plus `-YYYYMMDD-HHMMSS.txt` stays under it, and FAT/exFAT long names allow 255.
pub const MAX_LOG_NAME: usize = 128;

pub fn log_name(name: &str) -> bool {
    (1..=MAX_LOG_NAME).contains(&name.len())
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

pub const USAGE: &str = "usage: foreign [list] | ls <partition> [path] | cat <partition> <path> | copy <partition> <path> <tfs path>\n       FAT and exFAT only: put <partition> <tfs path> <path> | mkdir <partition> <path> | rm <partition> <path>";

/// Parse the arguments: words separated by single or repeated spaces. Paths cannot contain
/// spaces (the shell has no quoting yet).
pub fn parse(args: &str) -> Option<Command<'_>> {
    let mut words = args.split(' ').filter(|w| !w.is_empty());
    let command = words.next().unwrap_or("list");
    let mut part = || words.next().and_then(|w| w.parse::<u32>().ok());
    let parsed = match command {
        "list" => Command::List,
        "ls" => {
            let part = part()?;
            Command::Ls {
                part,
                path: words.next().unwrap_or("/"),
            }
        }
        "cat" => {
            let part = part()?;
            Command::Cat {
                part,
                path: words.next()?,
            }
        }
        "put" => {
            let part = part()?;
            Command::Put {
                part,
                from: words.next()?,
                to: words.next()?,
            }
        }
        "mkdir" => {
            let part = part()?;
            Command::Mkdir {
                part,
                path: words.next()?,
            }
        }
        "rm" => {
            let part = part()?;
            Command::Rm {
                part,
                path: words.next()?,
            }
        }
        "limits" => Command::Limits { part: part()? },
        "fatcheck" => Command::FatCheck { part: part()? },
        "fatdeny" => Command::FatDeny { part: part()? },
        "findlog" => Command::FindLog,
        "findupdate" => Command::FindUpdate,
        "readupdate" => Command::ReadUpdate,
        "putlog" => {
            let size = words.next()?.parse().ok()?;
            let name = words.next().filter(|n| log_name(n))?;
            Command::PutLog { size, name }
        }
        "copy" => {
            let part = part()?;
            Command::Copy {
                part,
                from: words.next()?,
                to: words.next()?,
            }
        }
        _ => return None,
    };
    words.next().is_none().then_some(parsed)
}

/// `text` with every control character (C0 except tab and line end, DEL, C1) replaced by
/// U+FFFD: names and file contents from a foreign disk must not steer the console.
pub struct Clean<'a>(pub &'a str, pub bool);

impl fmt::Display for Clean<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keep_lines = self.1;
        let mut rest = self.0;
        while let Some(at) = rest.find(|c: char| is_control(c, keep_lines)) {
            f.write_str(&rest[..at])?;
            f.write_char('\u{fffd}')?;
            let len = rest[at..].chars().next().map_or(1, char::len_utf8);
            rest = &rest[at + len..];
        }
        f.write_str(rest)
    }
}

fn is_control(c: char, keep_lines: bool) -> bool {
    match c {
        '\n' | '\t' | '\r' => !keep_lines,
        c => c.is_control(),
    }
}

/// A size in bytes, short: `512 B`, `1.5 KiB`, `30.9 MiB`, `2.0 GiB`, `1.8 TiB`.
pub struct Size(pub u64);

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
        if self.0 < 1024 {
            return write!(f, "{} B", self.0);
        }
        let mut unit = 0;
        let mut scaled = self.0;
        while scaled >= 1024 * 1024 && unit + 2 < UNITS.len() {
            scaled /= 1024;
            unit += 1;
        }
        // One decimal, rounded down, from integers only.
        let tenths = scaled * 10 / 1024;
        write!(f, "{}.{} {}", tenths / 10, tenths % 10, UNITS[unit + 1])
    }
}

/// Seconds since 1970 as `YYYY-MM-DD HH:MM` (UTC).
pub struct Date(pub i64);

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let days = self.0.div_euclid(86_400);
        let secs = self.0.rem_euclid(86_400);
        // Howard Hinnant's civil_from_days.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        write!(
            f,
            "{year:04}-{month:02}-{day:02} {:02}:{:02}",
            secs / 3600,
            secs % 3600 / 60
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::format;

    #[test]
    fn parses_commands() {
        assert_eq!(parse(""), Some(Command::List));
        assert_eq!(parse("list"), Some(Command::List));
        assert_eq!(
            parse("putlog 12 asus-x-1234abcd-20261219-1410.txt"),
            Some(Command::PutLog {
                size: 12,
                name: "asus-x-1234abcd-20261219-1410.txt"
            })
        );
        // John's X570 (DOS-215): 72 bytes, over the old 64-byte limit.
        let gigabyte = "gigabyte-technology-co-ltd-x570-aorus-elite-1a2b3c4d-20261220-111203.txt";
        assert_eq!(
            parse(&format!("putlog 7 {gigabyte}")),
            Some(Command::PutLog {
                size: 7,
                name: gigabyte
            })
        );
        assert_eq!(parse(&format!("putlog 7 {}", "a".repeat(129))), None);
        assert_eq!(parse("putlog 12 ../a.txt"), None);
        assert_eq!(parse("findlog"), Some(Command::FindLog));
        assert_eq!(parse("findlog 1"), None);
        assert_eq!(parse("findupdate"), Some(Command::FindUpdate));
        assert_eq!(parse("readupdate /a"), None);
        assert_eq!(parse("putlog 12 a/b.txt"), None);
        assert_eq!(parse("putlog x a.txt"), None);
        assert_eq!(parse("ls 2"), Some(Command::Ls { part: 2, path: "/" }));
        assert_eq!(
            parse("ls  5 /a/b"),
            Some(Command::Ls {
                part: 5,
                path: "/a/b"
            })
        );
        assert_eq!(
            parse("cat 1 /x.txt"),
            Some(Command::Cat {
                part: 1,
                path: "/x.txt"
            })
        );
        assert_eq!(
            parse("copy 1 /x.txt /y.txt"),
            Some(Command::Copy {
                part: 1,
                from: "/x.txt",
                to: "/y.txt"
            })
        );
        assert_eq!(parse("limits 3"), Some(Command::Limits { part: 3 }));
        assert_eq!(parse("limits"), None);
        assert_eq!(parse("fatcheck 1"), Some(Command::FatCheck { part: 1 }));
        assert_eq!(parse("fatdeny 3"), Some(Command::FatDeny { part: 3 }));
        assert_eq!(parse("fatcheck"), None);
        assert_eq!(
            parse("put 2 /a.txt /Docs/a.txt"),
            Some(Command::Put {
                part: 2,
                from: "/a.txt",
                to: "/Docs/a.txt"
            })
        );
        assert_eq!(
            parse("mkdir 2 /Docs"),
            Some(Command::Mkdir {
                part: 2,
                path: "/Docs"
            })
        );
        assert_eq!(
            parse("rm 2 /Docs/a.txt"),
            Some(Command::Rm {
                part: 2,
                path: "/Docs/a.txt"
            })
        );
        assert_eq!(parse("rm 2"), None);
        assert_eq!(parse("put 2 /a"), None);
        for bad in [
            "cat 1",
            "cat x /a",
            "copy 1 /a",
            "ls 1 /a /b",
            "rm 1 /a /b",
            "ls -1",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn control_characters_are_replaced() {
        let s = format!("{}", Clean("a\u{1b}[31mb\u{7f}c\u{9b}d\te\n", false));
        assert_eq!(s, "a\u{fffd}[31mb\u{fffd}c\u{fffd}d\u{fffd}e\u{fffd}");
        let s = format!("{}", Clean("line\u{1b}\n\ttab\r\n", true));
        assert_eq!(s, "line\u{fffd}\n\ttab\r\n");
        assert_eq!(format!("{}", Clean("ok 😀", false)), "ok 😀");
    }

    #[test]
    fn sizes() {
        let cases = [
            (0, "0 B"),
            (1023, "1023 B"),
            (1024, "1.0 KiB"),
            (1536, "1.5 KiB"),
            (64 << 20, "64.0 MiB"),
            ((31 << 20) - 100 * 1024, "30.9 MiB"),
            (2 << 30, "2.0 GiB"),
            (2_000_398_934_016, "1.8 TiB"),
            (u64::MAX, "16777215.9 TiB"),
        ];
        for (n, text) in cases {
            assert_eq!(format!("{}", Size(n)), text, "{n}");
        }
    }

    #[test]
    fn dates() {
        assert_eq!(format!("{}", Date(0)), "1970-01-01 00:00");
        assert_eq!(format!("{}", Date(951_782_400)), "2000-02-29 00:00");
        assert_eq!(format!("{}", Date(1_798_032_180)), "2026-12-23 13:23");
        assert_eq!(format!("{}", Date(-1)), "1969-12-31 23:59");
        assert_eq!(format!("{}", Date(315_532_800)), "1980-01-01 00:00");
    }
}
