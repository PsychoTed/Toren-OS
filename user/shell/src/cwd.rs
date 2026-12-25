// SPDX-License-Identifier: MIT OR Apache-2.0
//! The shell's current folder (`cd`) and paths that start from it: no system calls, so it is
//! tested on the host. The folder is the shell's own: the file service knows only absolute paths.

/// Longest path, in bytes.
pub const PATH_MAX: usize = 512;

/// An absolute path without `.`, `..` or empty names. The root is `/`.
#[derive(Clone, Copy)]
pub struct Path {
    buf: [u8; PATH_MAX],
    /// Without the slash of the root, so 0 there.
    len: usize,
}

impl Path {
    pub const ROOT: Path = Path {
        buf: [0; PATH_MAX],
        len: 0,
    };

    pub fn as_str(&self) -> &str {
        match core::str::from_utf8(&self.buf[..self.len]) {
            // Only whole names are ever added.
            Ok("") | Err(_) => "/",
            Ok(path) => path,
        }
    }

    /// The path that `typed` names from here. `None` if it is too long. Taking `..` away without
    /// asking the file service is right, because the service follows no links.
    pub fn join(&self, typed: &str) -> Option<Path> {
        let mut path = if typed.starts_with('/') {
            Path::ROOT
        } else {
            *self
        };
        for name in typed.split('/') {
            match name {
                "" | "." => {}
                ".." => {
                    let names = &path.buf[..path.len];
                    path.len = names.iter().rposition(|&b| b == b'/').unwrap_or(0);
                }
                name => {
                    let end = path.len.checked_add(1)?.checked_add(name.len())?;
                    let room = path.buf.get_mut(path.len..end)?;
                    let (slash, rest) = room.split_first_mut()?;
                    *slash = b'/';
                    rest.copy_from_slice(name.as_bytes());
                    path.len = end;
                }
            }
        }
        Some(path)
    }
}

/// Why [`Command::word`] and [`Command::rest`] made no command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unfit {
    TooLong,
    /// The program takes its arguments apart at spaces, and the folder's name has one.
    Space,
}

/// The arguments for a program that knows only absolute paths.
pub struct Command {
    buf: [u8; PATH_MAX + crate::line::LINE_MAX + 16],
    len: usize,
}

impl Command {
    const EMPTY: Command = Command {
        buf: [0; PATH_MAX + crate::line::LINE_MAX + 16],
        len: 0,
    };

    fn add(&mut self, part: &str) -> Result<(), Unfit> {
        let end = self.len + part.len();
        let room = self.buf.get_mut(self.len..end).ok_or(Unfit::TooLong)?;
        room.copy_from_slice(part.as_bytes());
        self.len = end;
        Ok(())
    }

    pub fn as_str(&self) -> &str {
        // Only whole strings are ever added.
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    /// `name` and then all of `path` as one path from `folder`, spaces too.
    pub fn rest(name: &str, path: &str, folder: &Path) -> Result<Command, Unfit> {
        let mut command = Command::EMPTY;
        command.add(name)?;
        command.add(" ")?;
        command.add(folder.join(path).ok_or(Unfit::TooLong)?.as_str())?;
        Ok(command)
    }

    /// `line` with its word number `index` as a path from `folder`, and nothing else changed. Without such a
    /// word it stays as it is.
    pub fn word(line: &str, index: usize, folder: &Path) -> Result<Command, Unfit> {
        let mut command = Command::EMPTY;
        let word = line.split(' ').filter(|w| !w.is_empty()).nth(index);
        let Some(word) = word else {
            command.add(line)?;
            return Ok(command);
        };
        let path = folder.join(word).ok_or(Unfit::TooLong)?;
        if path.as_str().contains(' ') {
            return Err(Unfit::Space);
        }
        // `word` is a part of `line`.
        let start = word.as_ptr() as usize - line.as_ptr() as usize;
        command.add(&line[..start])?;
        command.add(path.as_str())?;
        command.add(&line[start + word.len()..])?;
        Ok(command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_start_from_the_folder() {
        let docs = Path::ROOT.join("/user/Documents").unwrap();
        for (typed, path) in [
            ("", "/user/Documents"),
            (".", "/user/Documents"),
            ("a b.txt", "/user/Documents/a b.txt"),
            ("./å/", "/user/Documents/å"),
            ("..", "/user"),
            ("../..", "/"),
            ("../../../..", "/"),
            ("../Pictures//x", "/user/Pictures/x"),
            ("/", "/"),
            ("/system/./settings/../assets", "/system/assets"),
            ("...", "/user/Documents/..."),
        ] {
            assert_eq!(docs.join(typed).unwrap().as_str(), path, "{typed:?}");
        }
        assert_eq!(Path::ROOT.as_str(), "/");
    }

    #[test]
    fn a_path_that_is_too_long_is_none() {
        let name = "x".repeat(PATH_MAX - 1);
        let full = Path::ROOT.join(&name).unwrap();
        assert_eq!(full.as_str().len(), PATH_MAX);
        assert!(full.join("y").is_none());
        assert_eq!(full.join("../y").unwrap().as_str(), "/y");
        assert!(Path::ROOT.join(&"x".repeat(PATH_MAX)).is_none());
    }

    #[test]
    fn commands_get_absolute_paths() {
        let docs = Path::ROOT.join("/user/docs").unwrap();
        let rest = |path| Command::rest("cat", path, &docs).unwrap();
        assert_eq!(rest("a  b.txt").as_str(), "cat /user/docs/a  b.txt");
        assert_eq!(rest("").as_str(), "cat /user/docs");
        for (line, index, expected) in [
            (
                "write a.txt  two  words ",
                1,
                "write /user/docs/a.txt  two  words ",
            ),
            ("copy 2  /a.txt b.txt", 3, "copy 2  /a.txt /user/docs/b.txt"),
            ("copy 2 /a.txt", 3, "copy 2 /a.txt"),
            ("a a", 1, "a /user/docs/a"),
            ("/x.rhai ../y", 0, "/x.rhai ../y"),
        ] {
            let made = Command::word(line, index, &docs).unwrap();
            assert_eq!(made.as_str(), expected);
        }
    }

    #[test]
    fn a_folder_with_a_space_never_becomes_two_words() {
        let mine = Path::ROOT.join("My files").unwrap();
        assert_eq!(
            Command::word("write a hello", 1, &mine).err(),
            Some(Unfit::Space)
        );
        assert!(Command::word("write /a hello", 1, &mine).is_ok());
        let long = Path::ROOT.join(&"x".repeat(PATH_MAX - 1)).unwrap();
        assert_eq!(Command::word("a", 0, &long).err(), Some(Unfit::TooLong));
    }
}
