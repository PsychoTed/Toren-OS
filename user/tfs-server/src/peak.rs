// SPDX-License-Identifier: MIT OR Apache-2.0
//! Host test: the service's peak heap use stays well inside the target heap (`heap::SIZE`,
//! 16 MiB) when the RAM pool is filled, listed, read and emptied.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

std::thread_local! {
    /// Count only the test's own thread: the other tests run in parallel in this process.
    static COUNTED: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

fn counted() -> bool {
    COUNTED.try_with(|c| c.get()).unwrap_or(false)
}

// SAFETY: forwards to `System` and only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() && counted() {
            let now = NOW.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if counted() {
            NOW.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// The counters are shared: the measuring tests run one at a time.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn peak_heap() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    NOW.store(0, Ordering::Relaxed);
    PEAK.store(0, Ordering::Relaxed);
    use crate::protocol::{FAILURE, LIST, READ, REMOVE, WRITE};
    use crate::service::{MAX_REPLY, Service};
    COUNTED.with(|c| c.set(true));
    let mut s = Service::new(crate::service::POOL_BLOCKS, [9; 32], 1).unwrap();
    let mut out = [0; MAX_REPLY];
    let mut write = |s: &mut Service, path: &[u8], offset: u64, data: &[u8]| {
        let mut p = offset.to_le_bytes().to_vec();
        p.extend_from_slice(&(path.len() as u16).to_le_bytes());
        p.extend_from_slice(path);
        p.extend_from_slice(data);
        s.handle(crate::access::Access::General, WRITE, &p, &mut out, 2)
            .0
    };
    let chunk = [0x5a; 4096];
    let mut files = 0;
    'fill: for f in 0..64u32 {
        let path = format!("/f{f}");
        for i in 0..64u64 {
            if write(&mut s, path.as_bytes(), i * 4096, &chunk) == FAILURE {
                break 'fill;
            }
        }
        files += 1;
    }
    let mut out = [0; MAX_REPLY];
    let mut list = 0u32.to_le_bytes().to_vec();
    list.push(b'/');
    assert_eq!(
        s.handle(crate::access::Access::General, LIST, &list, &mut out, 3)
            .0,
        LIST
    );
    for f in 0..files {
        let mut p = 0u64.to_le_bytes().to_vec();
        p.extend_from_slice(format!("/f{f}").as_bytes());
        assert_eq!(
            s.handle(crate::access::Access::General, READ, &p, &mut out, 3)
                .0,
            READ
        );
        let (op, _) = s.handle(
            crate::access::Access::General,
            REMOVE,
            format!("/f{f}").as_bytes(),
            &mut out,
            3,
        );
        assert_eq!(
            op,
            REMOVE,
            "remove /f{f} of {files}: code {}",
            u32::from_le_bytes(out[..4].try_into().unwrap())
        );
    }
    COUNTED.with(|c| c.set(false));
    let peak = PEAK.load(Ordering::Relaxed);
    std::println!("peak heap {} KiB, {files} full files", peak / 1024);
    assert!(peak < 12 * 1024 * 1024, "peak heap {peak} bytes");
}

/// A sparse disk whose own storage is not counted: only the server's heap is.
struct Sparse {
    blocks: u64,
    data: std::collections::HashMap<u64, Box<[u8]>>,
    /// Else it forgets every write of more than one block. Those are never TFS's own nodes.
    keeps_data: bool,
}

impl Sparse {
    fn uncounted<R>(f: impl FnOnce() -> R) -> R {
        let was = counted();
        COUNTED.with(|c| c.set(false));
        let r = f();
        COUNTED.with(|c| c.set(was));
        r
    }
}

impl tfs::dev::BlockDevice for Sparse {
    fn block_count(&self) -> u64 {
        self.blocks
    }
    fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), tfs::dev::IoError> {
        tfs::dev::check_range(self.blocks, block, buf.len())?;
        for (i, out) in buf.chunks_mut(4096).enumerate() {
            match self.data.get(&(block + i as u64)) {
                Some(b) => out.copy_from_slice(b),
                None => out.fill(0),
            }
        }
        Ok(())
    }
    fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), tfs::dev::IoError> {
        tfs::dev::check_range(self.blocks, block, buf.len())?;
        if !self.keeps_data && buf.len() > 4096 {
            return Ok(());
        }
        Self::uncounted(|| {
            for (i, b) in buf.chunks(4096).enumerate() {
                self.data.insert(block + i as u64, b.into());
            }
        });
        Ok(())
    }
    fn flush(&mut self) -> Result<(), tfs::dev::IoError> {
        Ok(())
    }
    fn discard(&mut self, _: u64, _: u64) -> Result<(), tfs::dev::IoError> {
        Ok(())
    }
}

/// A pool on a disk: the heap the server needs does not grow with the disk's size (16 MiB
/// heap in the target, `heap.rs`). Measured at 64 MiB and 4 GiB.
#[test]
fn peak_heap_disk_pool() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    use crate::protocol::{READ, WRITE};
    use crate::service::{MAX_REPLY, Service};
    for blocks in [16 * 1024u64, 1024 * 1024] {
        let mut disk = Sparse {
            blocks,
            data: Default::default(),
            keeps_data: true,
        };
        NOW.store(0, Ordering::Relaxed);
        PEAK.store(0, Ordering::Relaxed);
        COUNTED.with(|c| c.set(true));
        let mut s = Service::create(&mut disk, [5; 32], 1).unwrap();
        let mut out = [0; MAX_REPLY];
        let chunk = [0x33; 3000];
        for i in 0..200u64 {
            let mut p = (i * 3000).to_le_bytes().to_vec();
            p.extend_from_slice(&6u16.to_le_bytes());
            p.extend_from_slice(b"/a.txt");
            p.extend_from_slice(&chunk);
            assert_eq!(
                s.handle(crate::access::Access::General, WRITE, &p, &mut out, 2)
                    .0,
                WRITE
            );
        }
        drop(s);
        let mut s = Service::mount(&mut disk, 3).unwrap();
        let mut p = 0u64.to_le_bytes().to_vec();
        p.extend_from_slice(b"/a.txt");
        assert_eq!(
            s.handle(crate::access::Access::General, READ, &p, &mut out, 3)
                .0,
            READ
        );
        drop(s);
        COUNTED.with(|c| c.set(false));
        let peak = PEAK.load(Ordering::Relaxed);
        std::println!(
            "disk pool {} MiB: peak heap {} KiB",
            blocks / 256,
            peak / 1024
        );
        assert!(peak < 8 * 1024 * 1024, "peak heap {peak} bytes");
    }
}

/// The peak of the heap, in KiB, when a pool of 4 GiB is mounted that has `files` files of `size`
/// bytes, some `snapshots`, and holes where every `gap`th file was removed.
fn peak_when_full(files: u64, size: usize, gap: usize, snapshots: u64) -> usize {
    use tfs::fs::Fs;
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut disk = Sparse {
        blocks: 1024 * 1024,
        data: Default::default(),
        keeps_data: false,
    };
    let mut fs = Fs::create(&mut disk, [1; 16], [2; 16], false).unwrap();
    let salt = core::array::from_fn(|i| i as u8);
    let vol = fs.create_volume(b"home", [3; 16], salt).unwrap();
    let data = vec![0x33; size];
    let mut made = Vec::new();
    for i in 1..=files {
        let file = fs.create_file(vol, None).unwrap();
        fs.write(vol, file, 0, &data).unwrap();
        made.push(file);
        if i.is_multiple_of(1000) {
            fs.commit().unwrap();
        }
        if snapshots > 0 && i.is_multiple_of(files / snapshots) {
            fs.commit().unwrap();
            fs.snapshot(vol, format!("{i}").as_bytes()).unwrap();
        }
    }
    fs.commit().unwrap();
    for file in made.iter().step_by(gap) {
        fs.remove_object(vol, *file).unwrap();
    }
    fs.commit().unwrap();
    drop(fs);
    NOW.store(0, Ordering::Relaxed);
    PEAK.store(0, Ordering::Relaxed);
    COUNTED.with(|c| c.set(true));
    let opened = Fs::open(&mut disk, false);
    COUNTED.with(|c| c.set(false));
    assert!(opened.is_ok());
    let peak = PEAK.load(Ordering::Relaxed) / 1024;
    std::println!("{files} files of {size} bytes: peak heap {peak} KiB at mount");
    peak
}

/// What a mount needs hardly grows with what is stored (TFS-028: a disk with 2.5 GB of files
/// could not be unlocked). These took 2.9 MiB when every extent was in a
/// list, and now 0.2. Files with holes between them are the worst, since nothing can be joined there.
#[test]
fn peak_heap_at_mount_when_full() {
    let peak = peak_when_full(20_000, 5000, 2, 0);
    assert!(peak < 1024, "peak heap {peak} KiB");
}

#[test]
fn peak_heap_at_mount_with_snapshots() {
    let peak = peak_when_full(20_000, 5000, 7, 20);
    assert!(peak < 1024, "peak heap {peak} KiB");
}

/// TFS-029: removing a file takes the same memory however large the file is, also when it goes with a
/// transaction for each step or is made empty instead.
#[test]
fn peak_heap_when_a_large_file_goes() {
    use crate::service::{CHUNK_LOG2, Service};
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let measure = |mib: u64, empty: bool| {
        let mut disk = Sparse {
            blocks: 1024 * 1024,
            data: Default::default(),
            keeps_data: false,
        };
        drop(Service::create(&mut disk, [5; 32], 1).unwrap());
        let data = vec![0x33; 1 << 20];
        let (mut fs, _) = tfs::fs::Fs::open(&mut disk, false).unwrap();
        let vol = fs.volume_by_name(b"home").unwrap().unwrap();
        let root = tfs::fs::ROOT_OBJ;
        let file = fs.create_at(vol, root, b"large", Some(CHUNK_LOG2));
        let file = file.unwrap();
        for i in 0..mib {
            fs.write(vol, file, i << 20, &data).unwrap();
            if i.is_multiple_of(32) {
                fs.commit().unwrap();
            }
        }
        fs.commit().unwrap();
        drop(fs);
        let mut s = Service::mount(&mut disk, 3).unwrap();
        // They take as much as they may, whatever is done.
        s.keep_no_nodes();
        NOW.store(1 << 30, Ordering::Relaxed);
        PEAK.store(1 << 30, Ordering::Relaxed);
        COUNTED.with(|c| c.set(true));
        let mut out = [0; crate::service::MAX_REPLY];
        let path = b"/large";
        let write = [&[0; 8][..], &[6, 0], path, b"x"].concat();
        let (op, payload) = if empty {
            (crate::protocol::WRITE, &write[..])
        } else {
            (crate::protocol::REMOVE, &path[..])
        };
        let access = crate::access::Access::General;
        assert_eq!(s.handle(access, op, payload, &mut out, 3).0, op);
        while s.remove_step() {}
        COUNTED.with(|c| c.set(false));
        let peak = (PEAK.load(Ordering::Relaxed) - (1 << 30)) / 1024;
        std::println!("{mib} MiB, emptied: {empty}: peak heap {peak} KiB");
        peak
    };
    for empty in [false, true] {
        let (small, large) = (measure(128, empty), measure(2048, empty));
        assert!(large < 4096, "peak heap {large} KiB");
        assert!(large < small + 1024, "{small} KiB, then {large} KiB");
    }
}
