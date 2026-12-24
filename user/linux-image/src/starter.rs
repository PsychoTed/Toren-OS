// SPDX-License-Identifier: MIT OR Apache-2.0
//! The program that starts a program from the disk.
//!
//! The first process of a `linux` command runs what the shell bundles. For a file that Linux programs can see, that is
//! this program. It calls `execve` with its own arguments, of which the first is the file's path. So the runtime reads
//! the file itself, only the parts that are needed, and scripts start as from any other program.

/// An ELF file for x86-64 that can run anywhere, with one segment. Its code, after the headers:
///
/// ```text
/// mov rdi, [rsp + 8]             ; the first argument
/// lea rsi, [rsp + 8]             ; all of them
/// mov rax, [rsp]                 ; how many
/// lea rdx, [rsp + rax * 8 + 16]  ; the environment
/// mov eax, 59                    ; execve comes back only with an error
/// syscall
/// mov edi, 2
/// lea rsi, [rip + 24]            ; the text at the end of the file
/// mov edx, 85
/// mov eax, 1                     ; write
/// syscall
/// mov edi, 126                   ; what a shell says for it
/// mov eax, 231                   ; exit_group
/// syscall
/// ```
#[rustfmt::skip]
pub const STARTER: [u8; 267] = *b"\
    \x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0\
    \x03\0\x3e\0\x01\0\0\0\
    \x78\0\0\0\0\0\0\0\
    \x40\0\0\0\0\0\0\0\
    \0\0\0\0\0\0\0\0\
    \0\0\0\0\x40\0\x38\0\x01\0\0\0\0\0\0\0\
    \x01\0\0\0\x05\0\0\0\
    \0\0\0\0\0\0\0\0\
    \0\0\0\0\0\0\0\0\
    \0\0\0\0\0\0\0\0\
    \x0b\x01\0\0\0\0\0\0\
    \x0b\x01\0\0\0\0\0\0\
    \0\x10\0\0\0\0\0\0\
    \x48\x8b\x7c\x24\x08\
    \x48\x8d\x74\x24\x08\
    \x48\x8b\x04\x24\
    \x48\x8d\x54\xc4\x10\
    \xb8\x3b\0\0\0\
    \x0f\x05\
    \xbf\x02\0\0\0\
    \x48\x8d\x35\x18\0\0\0\
    \xba\x55\0\0\0\
    \xb8\x01\0\0\0\
    \x0f\x05\
    \xbf\x7e\0\0\0\
    \xb8\xe7\0\0\0\
    \x0f\x05\
    linux: cannot start the program: it is not executable, or a file it needs is missing\n";

/// Whether `execve` can start a file that begins with `head`: a program for x86-64, or a script.
pub fn can_start(head: &[u8]) -> bool {
    let program = head.starts_with(b"\x7fELF\x02\x01") && head.get(18..20) == Some(&[62, 0]);
    program || head.starts_with(b"#!")
}

#[cfg(all(test, target_arch = "x86_64", target_os = "linux"))]
mod tests {
    extern crate std;
    use super::*;
    use std::os::unix::{fs::PermissionsExt, process::CommandExt};
    use std::{fs, process::Command};

    #[test]
    fn starts_its_first_argument() {
        assert!(can_start(&STARTER) && can_start(b"#!/bin/sh\n"));
        assert!(!can_start(b"text") && !can_start(b"") && !can_start(b"\x7fELF\x01\x01"));

        let file = std::env::temp_dir().join(std::format!("toren-starter-{}", std::process::id()));
        fs::write(&file, STARTER).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        let run = |name: &str, args: &[&str]| {
            let mut command = Command::new(&file);
            command.arg0(name).args(args).env_clear().env("A", "b");
            command.output().unwrap()
        };
        let shell = run("/bin/sh", &["-c", "echo $0 $1 $A", "one", "two"]);
        let missing = run("/not/there", &[]);
        fs::remove_file(&file).unwrap();
        assert_eq!(shell.stdout, b"one two b\n");
        assert_eq!(missing.stderr, b"linux: cannot start the program: it is not executable, or a file it needs is missing\n");
        assert_eq!(missing.status.code(), Some(126));
    }
}
