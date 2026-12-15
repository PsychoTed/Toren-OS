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

#[test]
fn peak_heap() {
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
        s.handle(WRITE, &p, &mut out, 2).0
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
    assert_eq!(s.handle(LIST, &list, &mut out, 3).0, LIST);
    for f in 0..files {
        let mut p = 0u64.to_le_bytes().to_vec();
        p.extend_from_slice(format!("/f{f}").as_bytes());
        assert_eq!(s.handle(READ, &p, &mut out, 3).0, READ);
        let (op, _) = s.handle(REMOVE, format!("/f{f}").as_bytes(), &mut out, 3);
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
