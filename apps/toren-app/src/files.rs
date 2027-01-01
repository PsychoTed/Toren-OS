// SPDX-License-Identifier: MIT OR Apache-2.0
//! A file the user picked, as the toolkit's [`FileAccess`]: the capability
//! the powerbox handed over, for that file and nothing around it. And the
//! file manager's folder, as the toolkit's [`HomeAccess`] (ADR-0045).

extern crate alloc;

use alloc::vec::Vec;
use toren_fs::FileHandle;
use toren_gui::app::{
    EntryKind, FileAccess, FileError, HomeAccess, HomeEntry, SystemLock, SystemSaved, TrashEntry,
};

pub(crate) struct Granted(pub FileHandle);

fn error(error: toren_fs::FileError) -> FileError {
    use toren_fs::FileError as Fs;
    match error {
        Fs::NotFound => FileError::NotFound,
        Fs::Revoked => FileError::Revoked,
        Fs::Denied => FileError::Denied,
        Fs::Locked => FileError::Locked,
        Fs::SystemLocked => FileError::SystemLocked,
        Fs::TooLarge => FileError::TooLarge,
        Fs::NoSpace => FileError::NoSpace,
        Fs::Busy => FileError::Busy,
        Fs::Exists => FileError::Exists,
        Fs::NotEmpty => FileError::NotEmpty,
        Fs::InvalidName => FileError::InvalidName,
        Fs::IntoItself => FileError::IntoItself,
        Fs::WrongKind => FileError::WrongKind,
        _ => FileError::Failed,
    }
}

impl FileAccess for Granted {
    fn read(&self, max: usize) -> Result<Vec<u8>, FileError> {
        let mut out = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            let (n, size) = self
                .0
                .read_at(out.len() as u64, &mut chunk)
                .map_err(error)?;
            // Asked every time: another program may grow the file meanwhile.
            if size > max as u64 || out.len() + n > max {
                return Err(FileError::TooLarge);
            }
            out.extend_from_slice(&chunk[..n]);
            if out.len() as u64 >= size {
                return Ok(out);
            }
            if n == 0 {
                // Short of the size the service just gave.
                return Err(FileError::Failed);
            }
        }
    }

    fn replace(&self, bytes: &[u8]) -> Result<(), FileError> {
        self.0.replace(bytes).map_err(error)
    }

    fn share(&self) -> Option<u32> {
        let handle = self
            .0
            .handle()
            .derive(libtoren::rights::SEND, libtoren::flags::TRANSFERABLE);
        let handle = handle.ok()?;
        let raw = handle.handle().raw();
        // The caller owns it now.
        core::mem::forget(handle);
        Some(raw)
    }
}

pub(crate) struct Folder {
    handle: FileHandle,
    writable: bool,
}

impl Folder {
    pub fn new(handle: FileHandle) -> Result<Self, FileError> {
        let writable = handle.stat().map_err(error)?.writable;
        Ok(Self { handle, writable })
    }
}

/// How often a list starts over because the folder changed meanwhile.
const LIST_TRIES: usize = 4;

/// A whole list, from calls that each give a part of it from a start on, and
/// return how many entries there are in all and how many they gave.
fn whole<T>(
    part: impl Fn(u32, &mut Vec<T>) -> Result<(u32, u32), toren_fs::FileError>,
) -> Result<Vec<T>, FileError> {
    for _ in 0..LIST_TRIES {
        let mut entries = Vec::new();
        let mut size = None;
        loop {
            let start = u32::try_from(entries.len()).map_err(|_| FileError::TooLarge)?;
            let (total, given) = part(start, &mut entries).map_err(error)?;
            if *size.get_or_insert(total) != total {
                break;
            }
            if entries.len() >= total as usize {
                return Ok(entries);
            }
            if given == 0 {
                return Err(FileError::Failed);
            }
        }
    }
    Err(FileError::Busy)
}

fn kind(kind: toren_fs::Kind) -> EntryKind {
    match kind {
        toren_fs::Kind::File => EntryKind::File,
        toren_fs::Kind::Folder => EntryKind::Folder,
        toren_fs::Kind::Link => EntryKind::Link,
    }
}

impl HomeAccess for Folder {
    fn writable(&self) -> bool {
        self.writable
    }

    fn list(&self, folder: &[u8]) -> Result<Vec<HomeEntry>, FileError> {
        whole(|start, entries| {
            self.handle.list_below(folder, start, |e| {
                entries.push(HomeEntry {
                    name: e.name.to_vec(),
                    kind: kind(e.kind),
                    size: e.size,
                    modified_ns: e.modified_ns,
                });
            })
        })
    }

    fn make_folder(&self, path: &[u8]) -> Result<(), FileError> {
        self.handle.make_folder(path).map_err(error)
    }

    fn make_file(&self, path: &[u8], bytes: &[u8]) -> Result<(), FileError> {
        let (kind, access) = (toren_fs::Kind::File, toren_fs::Access::ReadWrite);
        let made = match path.iter().rposition(|&byte| byte == b'/') {
            Some(at) => {
                let (folder, _) = self.handle.open(&path[..at], access).map_err(error)?;
                folder.create(&path[at + 1..], kind, access)
            }
            None => self.handle.create(path, kind, access),
        };
        let file = made.map_err(error)?;
        if !bytes.is_empty()
            && let Err(why) = file.replace(bytes)
        {
            // An empty one would look like the file.
            let _ = self.handle.remove(path);
            return Err(error(why));
        }
        Ok(())
    }

    fn read_file(&self, path: &[u8], max: usize) -> Result<Vec<u8>, FileError> {
        let (file, _) = self
            .handle
            .open(path, toren_fs::Access::Read)
            .map_err(error)?;
        Granted(file).read(max)
    }

    fn remove(&self, path: &[u8]) -> Result<(), FileError> {
        self.handle.remove(path).map_err(error)
    }

    fn rename(&self, from: &[u8], to: &[u8]) -> Result<(), FileError> {
        self.handle.rename(from, to).map_err(error)
    }

    fn copy(&self, from: &[u8], to: &[u8], offset: u64) -> Result<(u64, u64), FileError> {
        self.handle.copy(from, to, offset).map_err(error)
    }

    fn trash(&self, path: &[u8]) -> Result<(), FileError> {
        self.handle.trash(path).map_err(error)
    }

    fn list_trash(&self) -> Result<Vec<TrashEntry>, FileError> {
        whole(|start, entries| {
            self.handle.list_trash(start, |e| {
                entries.push(TrashEntry {
                    id: e.id,
                    from: e.from.to_vec(),
                    kind: kind(e.kind),
                    size: e.size,
                    removed_ns: e.removed_ns,
                });
            })
        })
    }

    fn restore(&self, id: u64, to: &[u8]) -> Result<(), FileError> {
        self.handle.restore(id, to).map_err(error)
    }

    fn purge(&self, id: u64) -> Result<bool, FileError> {
        self.handle.purge(id).map_err(error)
    }

    fn system(&self, ask: bool) -> Result<SystemLock, FileError> {
        use toren_fs::SystemLock as Fs;
        Ok(match self.handle.system(ask).map_err(error)? {
            Fs::Locked => SystemLock::Locked,
            Fs::Waits(seconds) => SystemLock::Waits(seconds),
            Fs::Unlocked(seconds) => SystemLock::Unlocked(seconds),
        })
    }

    fn lock_system(&self) -> Result<(), FileError> {
        self.handle.lock_system().map_err(error)
    }

    fn system_changes(&self) -> Result<Vec<(Vec<u8>, bool)>, FileError> {
        let mut changes = Vec::new();
        let list = self
            .handle
            .system_changes(|name, used| changes.push((name.to_vec(), used)));
        list.map_err(error).map(|()| changes)
    }

    fn change_system(&self, name: &[u8], from: &[u8]) -> Result<(), FileError> {
        self.handle.change_system(name, from).map_err(error)
    }

    fn restore_system(&self, name: &[u8]) -> Result<(), FileError> {
        self.handle.restore_system(name).map_err(error)
    }

    fn system_saved(&self) -> Result<SystemSaved, FileError> {
        let mut states = Vec::new();
        let skipped = self.handle.system_saved(|id, at| states.push((id, at)));
        Ok(SystemSaved {
            skipped: skipped.map_err(error)?,
            states,
        })
    }

    fn undo_system(&self, id: u64) -> Result<(), FileError> {
        self.handle.undo_system(id).map_err(error)
    }

    fn use_system(&self) -> Result<(), FileError> {
        self.handle.use_system().map_err(error)
    }
}
