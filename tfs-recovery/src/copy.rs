// SPDX-License-Identifier: MIT OR Apache-2.0
//! Copying files and directories out of the pool onto the host.
//!
//! A recovery copy saves as much as it can: a file or directory that cannot be read is
//! reported and skipped, and the copy goes on. It never overwrites: a host file or directory
//! that already exists at a target path is left alone and reported. Names are bytes in TFS;
//! the parts the host cannot store (a `/`, control characters, and on Windows its reserved
//! characters and names) are replaced, and every replacement is reported.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use tfs::fs::{FsError, ObjKind, VolId};

use crate::{Pool, show};

/// Bytes read from the pool per call: bounds memory for large files.
const CHUNK: usize = 1 << 20;

/// What a copy did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    /// Files written.
    pub files: u64,
    /// Bytes written.
    pub bytes: u64,
    /// Directories created.
    pub dirs: u64,
    /// Symbolic links created.
    pub links: u64,
    /// Names changed for the host: (pool path, host path).
    pub renamed: Vec<(String, PathBuf)>,
    /// Things not copied: (pool path, why).
    pub problems: Vec<(String, String)>,
}

/// Copies object `obj` of `vol` (a file or a directory with everything under it) to `dest`,
/// which must not exist yet. `label` is its pool path, for messages. `progress` is called with
/// each pool path as it is copied.
pub fn copy_out(
    pool: &mut Pool,
    vol: VolId,
    obj: u64,
    label: &str,
    dest: &Path,
    progress: &mut dyn FnMut(&str),
) -> Report {
    let mut r = Report::default();
    // Depth first, explicitly: a deep tree cannot overflow the stack.
    let mut work = vec![(obj, label.to_string(), dest.to_path_buf())];
    while let Some((obj, label, dest)) = work.pop() {
        let ino = match pool.fs.stat(vol, obj) {
            Ok(i) => i,
            Err(e) => {
                r.problems.push((label, format!("unreadable: {e}")));
                continue;
            }
        };
        if exists(&dest) {
            r.problems.push((
                label,
                format!("{} already exists; not overwritten", dest.display()),
            ));
            continue;
        }
        progress(&label);
        match ino.kind {
            ObjKind::File => match copy_file(pool, vol, obj, ino.size, &dest) {
                Ok(()) => {
                    r.files += 1;
                    r.bytes += ino.size;
                    set_mtime(&dest, ino.mtime_ns);
                }
                Err(e) => r.problems.push((label, e)),
            },
            ObjKind::Symlink => match copy_link(pool, vol, obj, &dest) {
                Ok(()) => r.links += 1,
                Err(e) => r.problems.push((label, e)),
            },
            ObjKind::Dir => {
                if let Err(e) = fs::create_dir(&dest) {
                    r.problems
                        .push((label, format!("creating {}: {e}", dest.display())));
                    continue;
                }
                r.dirs += 1;
                let mut entries = match pool.fs.read_dir(vol, obj) {
                    Ok(e) => e,
                    Err(e) => {
                        r.problems
                            .push((label, format!("directory unreadable: {e}")));
                        continue;
                    }
                };
                // Reverse name order on the stack: copied in name order.
                entries.sort_by(|a, b| b.name.cmp(&a.name));
                let base = if label.ends_with('/') {
                    label.clone()
                } else {
                    format!("{label}/")
                };
                for e in entries {
                    let child_label = format!("{base}{}", show::name(&e.name));
                    let (host, changed) = host_name(&e.name);
                    let child_dest = dest.join(&host);
                    if changed {
                        r.renamed.push((child_label.clone(), child_dest.clone()));
                    }
                    work.push((e.obj, child_label, child_dest));
                }
            }
        }
    }
    r
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

/// Writes the file to a new host file (never an existing one). A file that fails halfway is
/// kept with what was read, renamed to end in `.partial`, so no damaged file looks complete.
fn copy_file(pool: &mut Pool, vol: VolId, obj: u64, size: u64, dest: &Path) -> Result<(), String> {
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .map_err(|e| format!("creating {}: {e}", dest.display()))?;
    let mut pos = 0u64;
    let result = loop {
        if pos >= size {
            break out.flush().map_err(|e| e.to_string());
        }
        let len = (size - pos).min(CHUNK as u64) as usize;
        let data = match pool.fs.read(vol, obj, pos, len) {
            Ok(d) => d,
            Err(e) => break Err(read_error(pos, e)),
        };
        if data.len() != len {
            break Err(format!("short read at byte {pos}"));
        }
        if let Err(e) = out.write_all(&data) {
            break Err(format!("writing {}: {e}", dest.display()));
        }
        pos += len as u64;
    };
    drop(out);
    if let Err(e) = result {
        let mut partial = dest.as_os_str().to_owned();
        partial.push(".partial");
        let partial = PathBuf::from(partial);
        let kept = if !exists(&partial) && fs::rename(dest, &partial).is_ok() {
            format!("; the first {pos} bytes are in {}", partial.display())
        } else {
            format!("; {} holds only the first {pos} bytes", dest.display())
        };
        return Err(format!("{e}{kept}"));
    }
    Ok(())
}

/// Makes the same symbolic link on the host. Nothing is copied through it: every name in a
/// directory is copied once, and never to a path that already exists.
fn copy_link(pool: &mut Pool, vol: VolId, obj: u64, dest: &Path) -> Result<(), String> {
    let target = pool
        .fs
        .read_link(vol, obj)
        .map_err(|e| format!("unreadable link: {e}"))?;
    make_link(&target, dest)
}

#[cfg(unix)]
fn make_link(target: &[u8], dest: &Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(target), dest)
        .map_err(|e| format!("creating {}: {e}", dest.display()))
}

/// Links need a privilege on Windows, and a Linux path means nothing there.
#[cfg(not(unix))]
fn make_link(target: &[u8], _dest: &Path) -> Result<(), String> {
    Err(format!(
        "symbolic link to {}; not made on this system",
        show::name(target)
    ))
}

fn read_error(pos: u64, e: FsError) -> String {
    format!("read failed at byte {pos}: {e}")
}

fn set_mtime(path: &Path, ns: u64) {
    let t = SystemTime::UNIX_EPOCH + Duration::from_nanos(ns);
    if let Ok(f) = File::options().write(true).open(path) {
        let _ = f.set_modified(t);
    }
}

/// A TFS name as a host file name, and whether it had to change. Escapes are the same on
/// every host except for Windows' extra rules, so a copy looks alike wherever it was made.
pub fn host_name(name: &[u8]) -> (std::ffi::OsString, bool) {
    let (s, changed) = host_name_for(name, cfg!(windows));
    (s.into(), changed)
}

/// `host_name` for a given host. Exposed for tests on any system.
pub fn host_name_for(name: &[u8], windows: bool) -> (String, bool) {
    let mut out = String::new();
    let mut changed = false;
    for chunk in name.utf8_chunks() {
        for c in chunk.valid().chars() {
            let bad = c == '/'
                || c == '\0'
                || c.is_control()
                || (windows && matches!(c, '<' | '>' | ':' | '"' | '\\' | '|' | '?' | '*'));
            if bad {
                changed = true;
                let mut b = [0u8; 4];
                for byte in c.encode_utf8(&mut b).bytes() {
                    out.push_str(&format!("%{byte:02X}"));
                }
            } else {
                out.push(c);
            }
        }
        for byte in chunk.invalid() {
            // Not UTF-8: Windows and macOS cannot store it.
            changed = true;
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    if out.is_empty() || out == "." || out == ".." {
        out.insert(0, '_');
        changed = true;
    }
    if windows {
        if out.ends_with('.') || out.ends_with(' ') {
            out.push('_');
            changed = true;
        }
        let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
        let reserved = matches!(stem.trim_end(), "CON" | "PRN" | "AUX" | "NUL")
            || ((stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.len() == 4
                && stem.as_bytes()[3].is_ascii_digit());
        if reserved {
            out.insert(0, '_');
            changed = true;
        }
    }
    (out, changed)
}

/// Where `cp SRC DEST` puts SRC: inside DEST if DEST is an existing directory, else at DEST.
pub fn target(dest: &Path, src_name: &[u8]) -> io::Result<(PathBuf, bool)> {
    if dest.is_dir() {
        let (n, changed) = host_name(src_name);
        Ok((dest.join(n), changed))
    } else {
        Ok((dest.to_path_buf(), false))
    }
}

#[cfg(test)]
mod tests {
    use super::host_name_for;

    #[test]
    fn host_names() {
        assert_eq!(host_name_for(b"notes.md", true), ("notes.md".into(), false));
        assert!(!host_name_for("räksmörgås".as_bytes(), true).1);
        assert_eq!(host_name_for(b"a:b", false), ("a:b".into(), false));
        assert_eq!(host_name_for(b"a:b", true), ("a%3Ab".into(), true));
        assert_eq!(host_name_for(b"a\nb", false), ("a%0Ab".into(), true));
        assert_eq!(host_name_for(b"a\xffb", false), ("a%FFb".into(), true));
        assert_eq!(host_name_for(b"..", false), ("_..".into(), true));
        assert_eq!(host_name_for(b"con.txt", true), ("_con.txt".into(), true));
        assert_eq!(host_name_for(b"COM1", true), ("_COM1".into(), true));
        assert!(!host_name_for(b"COMx", true).1);
        assert_eq!(host_name_for(b"trail.", true), ("trail._".into(), true));
    }
}
