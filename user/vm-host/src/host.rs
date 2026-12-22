// SPDX-License-Identifier: MIT OR Apache-2.0
//! The system side: the guest's memory, the virtual machine and its one thread.
//!
//! The kernel starts it with:
//! * `vm-creator`: the right to create virtual machines;
//! * `linux` and `ramdisk`: the guest's kernel and its initial RAM disk, READ only.
//!
//! With the argument `check` it ends with 0 as soon as the guest's own program reports that it runs.

use crate::boot;
use crate::console::Lines;
use crate::devices::Devices;
use crate::memory::Memory;
use core::fmt::Write;
use libtoren::startup::Startup;
use libtoren::vm::{Exit, Start, Vm};
use libtoren::{Error, Handle, OwnedHandle, debug_write, mem_create, mem_map_object, window};

const PAGE: u64 = 4096;
/// A memory object holds at most 48 MiB, so the guest's 64 MiB are two.
const PARTS: [u64; 2] = [48 << 20, 16 << 20];
const SIZE: u64 = PARTS[0] + PARTS[1];
const MEMORY_VA: u64 = 0x1000_0000;
/// The images: at most 48 MiB each.
const LINUX_VA: u64 = 0x2000_0000;
const RAMDISK_VA: u64 = 0x2400_0000;
/// What the guest's program prints when it runs (tools/driver-vm/init).
const STARTED: &str = "driver-vm: started";

/// Text of bounded length, without a heap. What does not fit is an error for the writer.
struct Text<const N: usize> {
    bytes: [u8; N],
    length: usize,
}

impl<const N: usize> Text<N> {
    fn new(text: core::fmt::Arguments<'_>) -> Self {
        let mut out = Self {
            bytes: [0; N],
            length: 0,
        };
        let _ = out.write_fmt(text);
        out
    }

    fn as_str(&self) -> &str {
        str::from_utf8(&self.bytes[..self.length]).unwrap_or("")
    }
}

impl<const N: usize> Write for Text<N> {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let end = self.length + text.len();
        self.bytes
            .get_mut(self.length..end)
            .ok_or(core::fmt::Error)?
            .copy_from_slice(text.as_bytes());
        self.length = end;
        Ok(())
    }
}

fn say(text: core::fmt::Arguments<'_>) {
    let _ = debug_write(Text::<256>::new(text).as_str());
}

/// The guest's memory, mapped here. The guest runs only inside `Vm::run`, on this program's only thread, so
/// nothing changes it during a copy.
struct Ram {
    base: *mut u8,
}

impl Ram {
    /// Where `length` bytes at `address` are, if they are all inside.
    fn at(&self, address: u64, length: usize) -> Option<*mut u8> {
        let end = address.checked_add(length as u64)?;
        (end <= SIZE).then(|| self.base.wrapping_add(address as usize))
    }
}

impl Memory for Ram {
    fn size(&self) -> u64 {
        SIZE
    }

    fn write(&mut self, address: u64, data: &[u8]) -> bool {
        let Some(to) = self.at(address, data.len()) else {
            return false;
        };
        // SAFETY: `at` keeps to the mapping, `data` is not part of it, and the guest is not running.
        unsafe { to.copy_from_nonoverlapping(data.as_ptr(), data.len()) };
        true
    }
}

pub fn run(start: Startup<'_>) -> u32 {
    let (Some(creator), Some(linux), Some(ramdisk)) = (
        start.capability("vm-creator"),
        start.capability("linux"),
        start.capability("ramdisk"),
    ) else {
        say(format_args!(
            "vm-host: FAIL missing vm-creator, linux or ramdisk\n"
        ));
        return 1;
    };
    match host(creator, linux, ramdisk, start.args() == "check") {
        Ok(()) => 0,
        // No virtualization, or turned off in the firmware. Not a fault.
        Err(Failure::Create(Error::NotSupported)) => {
            say(format_args!(
                "vm-host: this machine has no virtualization, or it is turned off in the firmware setup\n"
            ));
            2
        }
        Err(error) => {
            say(format_args!("vm-host: FAIL {error:?}\n"));
            1
        }
    }
}

#[derive(Debug)]
#[allow(dead_code)] // read by `Debug`
enum Failure {
    System(Error),
    Create(Error),
    Load(boot::Error),
    Guest(Exit),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::System(error)
    }
}

/// A boot file, with zeros up to the end of its last page.
fn image(handle: Handle, at: u64) -> Result<&'static [u8], Error> {
    let at = window(at);
    // SAFETY: nothing else in this program uses the 64 MiB from `at`, and an object is no larger than 48.
    let pages = unsafe { mem_map_object(handle, at, false)? };
    // SAFETY: just mapped, for as long as the program lives. The kernel made the object for us alone and gave
    // no right to write to it.
    Ok(unsafe { core::slice::from_raw_parts(at as *const u8, (pages * PAGE) as usize) })
}

fn host(creator: Handle, linux: Handle, ramdisk: Handle, check: bool) -> Result<(), Failure> {
    let mut parts: [Option<OwnedHandle>; PARTS.len()] = [const { None }; PARTS.len()];
    let mut regions = [(creator, 0); PARTS.len()];
    let mut at = 0;
    for ((part, region), size) in parts.iter_mut().zip(&mut regions).zip(PARTS) {
        let object = part.insert(mem_create(size / PAGE)?);
        *region = (object.handle(), at);
        // SAFETY: nothing else in this program uses the `SIZE` bytes from `MEMORY_VA`.
        unsafe { mem_map_object(object.handle(), window(MEMORY_VA + at), true)? };
        at += size;
    }
    let mut ram = Ram {
        base: window(MEMORY_VA) as *mut u8,
    };
    let layout = boot::START;
    let start = Start {
        entry: layout.entry,
        page_tables: layout.page_tables,
        argument: layout.parameters,
    };
    let (vm, khz) = Vm::create(creator, &regions, start).map_err(Failure::Create)?;
    // `earlycon` shows what goes wrong before Linux has its console. Without the clock's speed Linux measures it against a timer chip that is not there.
    let command_line = Text::<256>::new(format_args!(
        "earlycon=uart8250,io,0x3f8 console=ttyS0 panic=-1 tsc=reliable tsc_early_khz={khz}"
    ));
    boot::load(
        &mut ram,
        image(linux, LINUX_VA)?,
        image(ramdisk, RAMDISK_VA)?,
        command_line.as_str().as_bytes(),
    )
    .map_err(Failure::Load)?;

    let mut devices = Devices::new();
    let mut lines = Lines::new();
    let mut started = false;
    let mut answer = 0;
    loop {
        match vm.run(answer)? {
            Exit::PortRead { port, width } => answer = devices.port_read(port, width).into(),
            Exit::PortWrite { port, width, value } => {
                let effect = devices.port_write(port, width, value);
                if let Some(byte) = effect.printed {
                    lines.push(byte, |line| {
                        say(format_args!("linux: {line}\n"));
                        started |= line == STARTED;
                    });
                }
                if let Some(vector) = effect.vector {
                    // The guest chose the vector. One that does not exist is its own loss.
                    let _ = vm.interrupt(vector);
                }
                if check && started {
                    return Ok(());
                }
            }
            Exit::MemoryRead { address, width } => answer = devices.memory_read(address, width),
            Exit::MemoryWrite {
                address,
                width,
                value,
            } => devices.memory_write(address, width, value),
            Exit::CalledBack => {}
            exit => return Err(Failure::Guest(exit)),
        }
    }
}
