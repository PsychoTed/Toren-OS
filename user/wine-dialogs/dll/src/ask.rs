// SPDX-License-Identifier: MIT OR Apache-2.0
//! Ask the desktop, and wait for the answer as a Windows dialog does: the program's other windows live on, and its own cannot be used.

use super::api::*;
use super::text::{self as words, Answer, Question};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem::{MaybeUninit, zeroed};
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, Ordering};

/// Where `linux-runtime` puts `../ask`.
const PROGRAM: &str = "/etc/toren/ask";
/// Wine's name for `/`, for programs and files.
const UNIX: &str = r"\\?\unix";
/// How often to look for the answer, in milliseconds.
const PAUSE: u32 = 50;

/// What the program gets.
pub enum Picked {
    /// The file's path in Windows' form, without a zero at the end.
    File(Vec<u16>),
    Cancelled,
    Failed,
}

/// `owner` is the program's window, or null.
pub fn ask(question: &Question, owner: Handle) -> Picked {
    static ASKED: AtomicU32 = AtomicU32::new(0);
    let number = ASKED.fetch_add(1, Ordering::Relaxed);
    // SAFETY: it only gives a number.
    let process = unsafe { GetCurrentProcessId() };
    let place = format!("/tmp/.toren-ask-{process}-{number}");
    let file = wide(&[UNIX, &place.replace('/', "\\")].concat());
    // SAFETY: the name ends with a zero. An older process may have had the same number.
    unsafe { DeleteFileW(file.as_ptr()) };
    if !start(question, &place) {
        return Picked::Failed;
    }
    // SAFETY: Windows checks the handles. `on` is 0 or 1.
    let window = unsafe { GetAncestor(owner, GA_ROOT) };
    let enable = |on| unsafe { EnableWindow(window, on) };
    let was_on = !window.is_null() && enable(0) == 0;
    let answer = wait(&file);
    if was_on {
        enable(1);
        // SAFETY: Windows checks the handle. It could not get the keyboard back while it was off.
        unsafe { SetActiveWindow(window) };
    }
    match answer {
        Answer::File(path) => dos(path).map_or(Picked::Failed, Picked::File),
        Answer::Cancelled => Picked::Cancelled,
        Answer::Failed => Picked::Failed,
    }
}

fn start(question: &Question, place: &str) -> bool {
    let how = match question.saves {
        true => "save",
        false => "open",
    };
    let filter = &question.filter;
    let args = [PROGRAM, place, how, &question.name, &filter.label];
    let endings = filter.endings.iter().map(String::as_str);
    let mut command = words::command(args.into_iter().chain(endings));
    let program = wide(&[UNIX, &PROGRAM.replace('/', "\\")].concat());
    // SAFETY: zeros are right for both.
    let (mut startup, mut process): (Startup, Process) = unsafe { (zeroed(), zeroed()) };
    startup.size = size_of::<Startup>() as u32;
    // SAFETY: the texts end with a zero, and the rest lives until the call is over. Wine gives no handles to a Linux program.
    unsafe {
        let started = CreateProcessW(
            program.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            0,
            0,
            null(),
            null(),
            &startup,
            &mut process,
        );
        for handle in [process.process, process.thread] {
            if !handle.is_null() {
                CloseHandle(handle);
            }
        }
        started != 0
    }
}

/// `file` appears with all of the answer in it.
fn wait(file: &[u16]) -> Answer {
    loop {
        // SAFETY: there are no handles to wait for.
        unsafe { MsgWaitForMultipleObjects(0, null(), 0, PAUSE, QS_ALLINPUT) };
        let mut message = MaybeUninit::uninit();
        // SAFETY: `PeekMessageW` writes all of the message when it says that there is one.
        while unsafe { PeekMessageW(message.as_mut_ptr(), null_mut(), 0, 0, PM_REMOVE) } != 0 {
            // SAFETY: as above.
            let message = unsafe { message.assume_init_ref() };
            if message.message == WM_QUIT {
                // SAFETY: it takes a number. The program's own loop must see it too.
                unsafe { PostQuitMessage(message.first as i32) };
                return Answer::Cancelled;
            }
            // SAFETY: as above.
            unsafe {
                TranslateMessage(message);
                DispatchMessageW(message);
            }
        }
        if let Some(data) = take(file) {
            return words::answer(&data);
        }
    }
}

/// Read the file and delete it. `None` if it is not there.
fn take(file: &[u16]) -> Option<Vec<u8>> {
    // SAFETY: the name ends with a zero.
    let handle = unsafe {
        CreateFileW(
            file.as_ptr(),
            GENERIC_READ,
            SHARE_ALL,
            null(),
            OPEN_EXISTING,
            0,
            null_mut(),
        )
    };
    if handle == INVALID {
        return None;
    }
    let mut data = Vec::new();
    let mut part = [0; 512];
    loop {
        let mut len = 0;
        // SAFETY: it writes no more than the part's length.
        let read = unsafe {
            ReadFile(
                handle,
                part.as_mut_ptr(),
                part.len() as u32,
                &mut len,
                null_mut(),
            )
        };
        match part.get(..len as usize) {
            Some(part) if read != 0 && !part.is_empty() => data.extend(part),
            _ => break,
        }
    }
    // SAFETY: the handle is ours, and the name ends with a zero.
    unsafe {
        CloseHandle(handle);
        DeleteFileW(file.as_ptr());
    }
    Some(data)
}

fn dos(mut path: Vec<u8>) -> Option<Vec<u16>> {
    path.push(0);
    // SAFETY: the path ends with a zero. The text that comes back does too, and is ours to free.
    unsafe {
        let name = wine_get_dos_file_name(path.as_ptr());
        let copy = text(name);
        if !name.is_null() {
            HeapFree(GetProcessHeap(), 0, name.cast());
        }
        Some(copy).filter(|copy| !copy.is_empty())
    }
}
