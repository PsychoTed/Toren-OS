// SPDX-License-Identifier: MIT OR Apache-2.0
//! Work that takes more than one call: removing or copying a folder with
//! everything in it. It runs in short steps between frames, so the window
//! stays alive and the user can stop it. There is no recursion: a folder may
//! be nested deeper than a stack.

use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{EntryKind, FileError, Home};

/// How many calls one step makes at most.
const CALLS: usize = 16;
/// A step ends once it has copied this many bytes.
const BYTES: u64 = 1024 * 1024;

/// `folder` + `name` as a path, below the home or from the root as `folder` is.
pub fn join(folder: &[u8], name: &[u8]) -> Vec<u8> {
    if folder.is_empty() || folder == b"/" {
        [folder, name].concat()
    } else {
        [folder, b"/", name].concat()
    }
}

/// `path` is `folder` or below it.
pub fn inside(path: &[u8], folder: &[u8]) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest[0] == b'/')
}

enum Todo {
    Remove(Vec<u8>, EntryKind),
    /// The folder's contents are gone.
    RemoveEmptied(Vec<u8>),
    Copy {
        from: Vec<u8>,
        to: Vec<u8>,
        kind: EntryKind,
    },
    /// The file's next part, from this offset.
    CopyPart {
        from: Vec<u8>,
        to: Vec<u8>,
        offset: u64,
    },
    /// This entry of the trash can.
    Purge(u64),
}

pub struct Work {
    todo: Vec<Todo>,
    /// Files and folders finished.
    pub done: usize,
    /// Links that were not copied.
    pub skipped: usize,
}

impl Work {
    pub fn remove(path: Vec<u8>, kind: EntryKind) -> Self {
        Self::new(Todo::Remove(path, kind))
    }

    /// `to` must not exist, nor lie inside `from`.
    pub fn copy(from: Vec<u8>, to: Vec<u8>, kind: EntryKind) -> Self {
        Self::new(Todo::Copy { from, to, kind })
    }

    /// Remove these entries of the trash can for good.
    pub fn purge(ids: impl Iterator<Item = u64>) -> Self {
        Self {
            todo: ids.map(Todo::Purge).collect(),
            done: 0,
            skipped: 0,
        }
    }

    fn new(first: Todo) -> Self {
        Self {
            todo: vec![first],
            done: 0,
            skipped: 0,
        }
    }

    /// Do a little. True when everything is done. After an error nothing more
    /// is done; what was finished before it stays.
    pub fn step(&mut self, home: &Home) -> Result<bool, FileError> {
        let mut copied = 0;
        for _ in 0..CALLS {
            if copied >= BYTES {
                break;
            }
            let Some(next) = self.todo.pop() else {
                return Ok(true);
            };
            match next {
                Todo::Remove(path, EntryKind::Folder) => {
                    let entries = match home.list(&path) {
                        Err(FileError::NotFound) => continue,
                        entries => entries?,
                    };
                    self.todo.push(Todo::RemoveEmptied(path.clone()));
                    self.todo.extend(
                        entries
                            .iter()
                            .map(|e| Todo::Remove(join(&path, &e.name), e.kind)),
                    );
                }
                Todo::Remove(path, _) | Todo::RemoveEmptied(path) => {
                    // Gone already is what was asked for.
                    match home.remove(&path) {
                        Ok(()) | Err(FileError::NotFound) => self.done += 1,
                        Err(e) => return Err(e),
                    }
                }
                Todo::Copy { from, to, kind } => match kind {
                    EntryKind::Folder => {
                        let entries = home.list(&from)?;
                        home.make_folder(&to)?;
                        self.done += 1;
                        self.todo.extend(entries.iter().map(|e| Todo::Copy {
                            from: join(&from, &e.name),
                            to: join(&to, &e.name),
                            kind: e.kind,
                        }));
                    }
                    EntryKind::Link => self.skipped += 1,
                    EntryKind::File => copied += self.part(home, from, to, 0)?,
                },
                Todo::CopyPart { from, to, offset } => {
                    copied += self.part(home, from, to, offset)?;
                }
                Todo::Purge(id) => {
                    match home.purge(id) {
                        Ok(true) | Err(FileError::NotFound) => self.done += 1,
                        Ok(false) => self.todo.push(Todo::Purge(id)),
                        Err(e) => return Err(e),
                    }
                    // One call removes many files.
                    copied += BYTES / 4;
                }
            }
        }
        Ok(self.todo.is_empty())
    }

    /// Copy a file's next part; how many bytes it was.
    fn part(
        &mut self,
        home: &Home,
        from: Vec<u8>,
        to: Vec<u8>,
        offset: u64,
    ) -> Result<u64, FileError> {
        match home.copy(&from, &to, offset) {
            Ok((next, size)) if next >= size => {
                self.done += 1;
                Ok(next.saturating_sub(offset))
            }
            // No progress: the file ends earlier than it said.
            Ok((next, _)) if next == offset => {
                let _ = home.remove(&to);
                Err(FileError::Failed)
            }
            Ok((next, _)) => {
                self.todo.push(Todo::CopyPart {
                    from,
                    to,
                    offset: next,
                });
                Ok(next.saturating_sub(offset))
            }
            Err(e) => {
                // Half a file would look like a whole one. At offset 0 `to`
                // is not ours: it may have been there before.
                if offset > 0 {
                    let _ = home.remove(&to);
                }
                Err(e)
            }
        }
    }

    /// The user stopped it: take away the file that is half copied.
    pub fn stop(self, home: &Home) {
        for todo in self.todo {
            if let Todo::CopyPart { to, .. } = todo {
                let _ = home.remove(&to);
            }
        }
    }
}
