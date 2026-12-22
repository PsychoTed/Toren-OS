// SPDX-License-Identifier: MIT OR Apache-2.0

//! Files that outlive the program: `disk save` makes them in the current folder, `disk show` prints
//! everything there, and `disk clear` removes it.

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::Path;
use std::time::{Duration, SystemTime};

fn save() -> io::Result<()> {
    fs::create_dir_all("box/inner")?;
    fs::set_permissions("box", Permissions::from_mode(0o750))?;
    fs::set_permissions("box/inner", Permissions::from_mode(0o755))?;
    // Several requests to the disk, a gap and an end that was cut.
    let mut big = File::create("box/big")?;
    let bytes: Vec<u8> = (0..100_000u32).map(|n| (n % 251) as u8).collect();
    big.write_all(&bytes)?;
    big.seek(SeekFrom::Start(150_000))?;
    big.write_all(b"after the gap and gone")?;
    big.set_len(150_013)?;
    big.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_234_567_890))?;
    big.set_permissions(Permissions::from_mode(0o640))?;

    fs::write("box/new", "first\n")?;
    let mut log = OpenOptions::new().append(true).open("box/new")?;
    writeln!(log, "second")?;
    log.set_permissions(Permissions::from_mode(0o755))?;
    fs::write("box/inner/log", "replaced")?;
    fs::rename("box/new", "box/inner/log")?;
    fs::hard_link("box/inner/log", "box/twin")?;
    symlink("inner/log", "box/link")?;
    writeln!(log, "third, after the move")?;

    // A file without a name works until it is closed.
    let mut lost = OpenOptions::new().read(true).write(true).create_new(true).open("box/lost")?;
    fs::remove_file("box/lost")?;
    lost.write_all(b"still here")?;
    lost.rewind()?;
    let mut text = String::new();
    lost.read_to_string(&mut text)?;
    println!("{text}, with {} names", lost.metadata()?.nlink());
    log.sync_all()
}

fn show(folder: &Path) -> io::Result<()> {
    let mut entries: Vec<_> = fs::read_dir(folder)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let metadata = path.symlink_metadata()?;
        print!("{} {:o}", path.display(), metadata.mode());
        if metadata.is_dir() {
            println!();
            show(&path)?;
        } else if metadata.is_symlink() {
            println!(" to {}", fs::read_link(&path)?.display());
        } else {
            let data = fs::read(&path)?;
            let sum = data.iter().fold(0u32, |sum, b| sum.rotate_left(5) ^ u32::from(*b));
            println!(" links {} size {} sum {sum:08x}", metadata.nlink(), metadata.len());
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("save") => save(),
        Some("show") => {
            show(Path::new("box"))?;
            println!("{}", fs::metadata("box/big")?.mtime());
            print!("{}", fs::read_to_string("box/link")?);
            Ok(())
        }
        _ => fs::remove_dir_all("box"),
    }
}
