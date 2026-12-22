// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
#[allow(dead_code)]
#[path = "../../settings-server/src/document.rs"]
mod document;
#[cfg(target_os = "none")]
#[allow(dead_code)]
#[path = "../../settings-server/src/theme.rs"]
mod theme;

#[cfg(target_os = "none")]
libtoren::entry!(run);

#[cfg(target_os = "none")]
fn run(start: libtoren::startup::Startup<'_>) -> u32 {
    decode(start).unwrap_or(1)
}

#[cfg(target_os = "none")]
fn decode(start: libtoren::startup::Startup<'_>) -> Option<u32> {
    use toren_settings::{ThemeId, reader};
    const INPUT: u64 = 0x3000_0000;
    const OUTPUT: u64 = 0x4000_0000;
    static mut COPY: [u8; document::MAX_FILE] = [0; document::MAX_FILE];
    if start.capability_count() != 2 {
        return None;
    }
    let (id, n) = start.args().split_once(' ')?;
    let id = ThemeId::new(id)?;
    let n = n.parse::<usize>().ok()?;
    if !(1..=document::MAX_FILE).contains(&n) {
        return None;
    }
    let input = start.capability("input")?;
    let output = start.capability("result")?;
    let read = libtoren::rights::READ | libtoren::rights::MAP;
    for (handle, expected) in [(input, read), (output, read | libtoren::rights::WRITE)] {
        let info = handle.info().ok()?;
        if info.flags != 0 || info.rights != expected {
            return None;
        }
    }
    // SAFETY: disjoint windows reserved for this one-shot process, each
    // larger than the largest memory object. Never borrow shared memory.
    unsafe {
        if libtoren::mem_map_object(input, libtoren::window(INPUT), false).ok()?
            != n.div_ceil(4096) as u64
            || libtoren::mem_map_object(output, libtoren::window(OUTPUT), true).ok()? != 1
        {
            return None;
        }
    }
    // SAFETY: single thread, private static buffer and checked input extent.
    let bytes = unsafe { core::slice::from_raw_parts_mut((&raw mut COPY).cast::<u8>(), n) };
    for (i, b) in bytes.iter_mut().enumerate() {
        // SAFETY: page count checked above, take one private snapshot.
        *b = unsafe {
            (libtoren::window(INPUT) as *const u8)
                .add(i)
                .read_volatile()
        };
    }
    let mut height = None;
    let values = match theme::check_with_panel(id, bytes, &mut height).1 {
        Ok(v) => v,
        Err(reason) => return Some(reason as u32),
    };
    let record = reader::encode(&values, height);
    for (i, b) in record.iter().enumerate() {
        // SAFETY: the fixed record fits in one writable output page.
        unsafe {
            (libtoren::window(OUTPUT) as *mut u8)
                .add(i)
                .write_volatile(*b)
        };
    }
    // Test only: even a complete valid record must be ignored on failure.
    #[cfg(feature = "test-reader")]
    match id.name() {
        "stall" => loop {
            core::hint::spin_loop()
        },
        "forged" => {
            // SAFETY: simulate an untrusted writer within the result page.
            unsafe {
                (libtoren::window(OUTPUT) as *mut u8)
                    .add(4)
                    .write_volatile(65)
            };
        }
        "fault" => panic!("theme reader test"),
        _ => {}
    }
    Some(0)
}
