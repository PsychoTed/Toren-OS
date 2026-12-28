// SPDX-License-Identifier: MIT OR Apache-2.0
//! `GetOpenFileName` and `GetSaveFileName`, in both kinds of text: `W` is UTF-16, and `A` is in the program's code page.
//!
//! A program can put controls of its own in Windows' dialog, such as Notepad's for the encoding, and be told what happens there.
//! That is left out, and it goes on as if the user had not touched them. In Windows' dialog the user would find none of their files.

use super::api::*;
use super::ask::{Picked, ask};
use super::text::{Filter, Question, file_name, offsets, with_ending};
use alloc::vec;
use alloc::vec::Vec;
use core::ffi::{CStr, c_void};
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, Ordering};

/// `OPENFILENAME`, as it was from the start. Later versions of it are longer. The texts are of one kind or the other.
#[repr(C)]
pub struct Asked {
    size: u32,
    owner: Handle,
    instance: Handle,
    filter: *const c_void,
    custom_filter: *mut c_void,
    custom_filter_max: u32,
    filter_index: u32,
    file: *mut c_void,
    file_max: u32,
    title: *mut c_void,
    title_max: u32,
    folder: *const c_void,
    caption: *const c_void,
    flags: u32,
    name_offset: u16,
    ending_offset: u16,
    ending: *const c_void,
    data: isize,
    hook: *const c_void,
    template: *const c_void,
}

const READONLY: u32 = 0x1;
const NOCHANGEDIR: u32 = 0x8;
const EXTENSIONDIFFERENT: u32 = 0x400;

const BUFFERTOOSMALL: u32 = 0x3003;

/// The place in every thread for what `CommDlgExtendedError` says: 0 to ask Wine's own library, and otherwise one more than the
/// number.
static ERROR: AtomicU32 = AtomicU32::new(u32::MAX);

#[unsafe(no_mangle)]
extern "system" fn DllMain(library: Handle, why: u32, _: *const c_void) -> i32 {
    // It is loaded.
    if why == 1 {
        // SAFETY: `library` is this one.
        unsafe {
            DisableThreadLibraryCalls(library);
            ERROR.store(TlsAlloc(), Ordering::Relaxed);
        }
    }
    1
}

fn set_error(error: Option<u32>) {
    let value = error.map_or(0, |error| error.saturating_add(1));
    // SAFETY: a place that is not there does nothing.
    unsafe { TlsSetValue(ERROR.load(Ordering::Relaxed), value as usize) };
}

#[unsafe(no_mangle)]
extern "system" fn CommDlgExtendedError() -> u32 {
    // SAFETY: as above.
    let value = unsafe { TlsGetValue(ERROR.load(Ordering::Relaxed)) };
    if let Some(error) = value.checked_sub(1) {
        return error as u32;
    }
    let Some(function) = wine(c"CommDlgExtendedError") else {
        return 0;
    };
    // SAFETY: this is the function's type.
    unsafe {
        let function: extern "system" fn() -> u32 = core::mem::transmute(function);
        function()
    }
}

/// # Safety
/// As Microsoft documents it for `GetOpenFileNameW`. The same is true for the other three.
#[unsafe(no_mangle)]
unsafe extern "system" fn GetOpenFileNameW(asked: *mut Asked) -> i32 {
    // SAFETY: the caller's.
    unsafe { answer::<u16>(asked, false, c"GetOpenFileNameW") }
}

#[unsafe(no_mangle)]
unsafe extern "system" fn GetOpenFileNameA(asked: *mut Asked) -> i32 {
    // SAFETY: the caller's.
    unsafe { answer::<u8>(asked, false, c"GetOpenFileNameA") }
}

#[unsafe(no_mangle)]
unsafe extern "system" fn GetSaveFileNameW(asked: *mut Asked) -> i32 {
    // SAFETY: the caller's.
    unsafe { answer::<u16>(asked, true, c"GetSaveFileNameW") }
}

#[unsafe(no_mangle)]
unsafe extern "system" fn GetSaveFileNameA(asked: *mut Asked) -> i32 {
    // SAFETY: the caller's.
    unsafe { answer::<u8>(asked, true, c"GetSaveFileNameA") }
}

/// One of the two kinds of text.
trait Unit: Copy + Default + PartialEq {
    fn to_wide(text: Vec<Self>) -> Vec<u16>;
    fn from_wide(text: &[u16]) -> Vec<Self>;
}

impl Unit for u16 {
    fn to_wide(text: Vec<u16>) -> Vec<u16> {
        text
    }

    fn from_wide(text: &[u16]) -> Vec<u16> {
        text.into()
    }
}

impl Unit for u8 {
    fn to_wide(text: Vec<u8>) -> Vec<u16> {
        let mut wide = vec![0; text.len()];
        let len = i32::try_from(text.len()).unwrap_or(0);
        // SAFETY: both have `len` units, and no text gets longer in UTF-16. 0 is the program's code page.
        let len = unsafe { MultiByteToWideChar(0, 0, text.as_ptr(), len, wide.as_mut_ptr(), len) };
        wide.truncate(len as usize);
        wide
    }

    fn from_wide(text: &[u16]) -> Vec<u8> {
        // No code page has more bytes than UTF-8 for the same text.
        let mut narrow = vec![0; text.len().saturating_mul(3)];
        let len = i32::try_from(text.len()).unwrap_or(0);
        let max = i32::try_from(narrow.len()).unwrap_or(0);
        // SAFETY: the lengths are theirs.
        let len = unsafe {
            WideCharToMultiByte(
                0,
                0,
                text.as_ptr(),
                len,
                narrow.as_mut_ptr(),
                max,
                null(),
                null_mut(),
            )
        };
        narrow.truncate(len as usize);
        narrow
    }
}

/// The text up to a zero, or up to two zeros after each other if it `is_list`: then with the first of them.
///
/// # Safety
/// `from` is null or ends so.
unsafe fn read<U: Unit>(from: *const c_void, is_list: bool) -> Vec<u16> {
    let mut units = Vec::new();
    let mut at = from.cast::<U>();
    while !at.is_null() {
        // SAFETY: the end has not come yet.
        let unit = unsafe { *at };
        let ends = !is_list || units.last().is_none_or(|last| *last == U::default());
        if unit == U::default() && ends {
            break;
        }
        units.push(unit);
        // SAFETY: this was not the last unit.
        at = unsafe { at.add(1) };
    }
    U::to_wide(units)
}

/// Write the text and `zeros`. `false` if there is no place for it.
///
/// # Safety
/// `to` is null or has place for `max` units.
unsafe fn write<U: Unit>(to: *mut c_void, max: u32, text: &[U], zeros: usize) -> bool {
    let fits = text.len().saturating_add(zeros) <= max as usize && !to.is_null();
    if fits {
        let zeros = core::iter::repeat_n(U::default(), zeros);
        for (at, unit) in text.iter().copied().chain(zeros).enumerate() {
            // SAFETY: there is place for all of it.
            unsafe { to.cast::<U>().add(at).write(unit) };
        }
    }
    fits
}

/// `name` is the function that the program called. 1 if the user picked a file.
///
/// # Safety
/// The caller's, as for the functions above.
unsafe fn answer<U: Unit>(asked: *mut Asked, saves: bool, name: &CStr) -> i32 {
    // SAFETY: `asked` is null or points to a structure that begins with its size.
    let is_ours = !asked.is_null() && unsafe { (*asked).size as usize >= size_of::<Asked>() };
    if !is_ours {
        // SAFETY: the caller's.
        return unsafe { theirs(asked, name) };
    }
    // SAFETY: it has all the fields, and nobody else uses it during the call.
    let ask_for = unsafe { &mut *asked };
    // SAFETY: the texts are as the caller must have them.
    let (filter, ending, proposed) = unsafe {
        (
            read::<U>(ask_for.filter, true),
            read::<U>(ask_for.ending, false),
            read::<U>(ask_for.file, false),
        )
    };
    let mut question = Question {
        saves,
        filter: Filter::of_list(&filter, ask_for.filter_index),
        ..Question::default()
    };
    if saves {
        question.name = with_ending(file_name(&proposed), &ending);
    }
    let path = match ask(&question, ask_for.owner) {
        Picked::File(path) => path,
        Picked::Cancelled => {
            set_error(Some(0));
            return 0;
        }
        // SAFETY: the caller's.
        Picked::Failed => return unsafe { theirs(asked, name) },
    };
    // SAFETY: the caller's buffers have the lengths that it says.
    let error = unsafe { tell::<U>(ask_for, &path, &ending) };
    set_error(Some(error.unwrap_or(0)));
    error.is_none().into()
}

/// Write the answer, or say why not.
///
/// # Safety
/// The buffers have the lengths that `asked` says.
unsafe fn tell<U: Unit>(asked: &mut Asked, path: &[u16], ending: &[u16]) -> Option<u32> {
    let (name, after_dot) = offsets(path);
    // How long the text is up to here, in the program's own units.
    let offset = |at: usize| {
        let before = path.get(..at).unwrap_or(path);
        u16::try_from(U::from_wide(before).len()).unwrap_or(0)
    };
    asked.name_offset = offset(name);
    asked.ending_offset = offset(after_dot);
    asked.flags &= !(READONLY | EXTENSIONDIFFERENT);
    let has_other_ending = !path
        .get(after_dot..)
        .is_some_and(|end| after_dot > 0 && char_eq(end, ending));
    if !ending.is_empty() && has_other_ending {
        asked.flags |= EXTENSIONDIFFERENT;
    }
    let whole = U::from_wide(path);
    // Two zeros, since one that let the user pick several files reads a list.
    // SAFETY: the caller's.
    unsafe {
        let title = path.get(name..).unwrap_or_default();
        write(asked.title, asked.title_max, &U::from_wide(title), 1);
        if !write(asked.file, asked.file_max, &whole, 2)
            && !write(asked.file, asked.file_max, &whole, 1)
            && !asked.file.is_null()
        {
            let needed = u16::try_from(whole.len().saturating_add(1)).unwrap_or(u16::MAX);
            if (asked.file_max as usize).saturating_mul(size_of::<U>()) >= size_of::<u16>() {
                asked.file.cast::<u16>().write_unaligned(needed);
            }
            return Some(BUFFERTOOSMALL);
        }
    }
    if asked.flags & NOCHANGEDIR == 0 {
        let folder: Vec<u16> = path.iter().take(name).copied().chain([0]).collect();
        // SAFETY: it ends with a zero.
        unsafe { SetCurrentDirectoryW(folder.as_ptr()) };
    }
    None
}

/// The same text but for large and small letters.
fn char_eq(a: &[u16], b: &[u16]) -> bool {
    let lower = |text: &[u16]| alloc::string::String::from_utf16_lossy(text).to_lowercase();
    lower(a) == lower(b)
}

/// Let Wine's own library answer.
///
/// # Safety
/// The caller's.
unsafe fn theirs(asked: *mut Asked, name: &CStr) -> i32 {
    set_error(None);
    let Some(function) = wine(name) else { return 0 };
    // SAFETY: all four functions have this type.
    unsafe {
        let function: unsafe extern "system" fn(*mut Asked) -> i32 = core::mem::transmute(function);
        function(asked)
    }
}
