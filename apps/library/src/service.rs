// SPDX-License-Identifier: MIT OR Apache-2.0
//! The package service, asked over the capability that only this app has. It answers at once, whatever it is doing.

use crate::library::{Now, System};
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;
use libtoren::{Deadline, Endpoint, Message, OwnedHandle, clock_get, mem_map_object, mem_unmap};
use toren_gui_proto::library::{MAX_ENCODED, Request, State};
use toren_shelf::icons::{self, FRONT, Icon};

const PAGE: u64 = 4096;
/// Between the settings watcher's stack (0x2302_1000) and the powerbox's (0x2401_0000), where nothing else is.
const TEXT_AT: u64 = 0x2310_0000;
/// The list of apps is 5 MB (2026-12-25). There is room for 13 before the powerbox's stack.
const TEXT_MAX: u64 = 13 << 20;
/// The apps' pictures, between that stack and the heap (0x4000_0000). They have 12 MB (2026-12-25), and stay there to be read one
/// at a time.
const ICONS_AT: u64 = 0x2800_0000;
const ICONS_MAX: u64 = 64 << 20;
/// The first question waits until the service has started.
const TIME: u64 = 5_000_000_000;

pub struct Service {
    /// `None` if the kernel did not give the app the service.
    pub endpoint: Option<Endpoint>,
    /// What is at [`ICONS_AT`].
    pub icons: Option<Pictures>,
}

/// A file of pictures, as long as it is mapped.
pub struct Pictures {
    _object: OwnedHandle,
    pages: u64,
    size: usize,
    icons: Vec<Icon>,
}

impl Pictures {
    fn map(object: OwnedHandle, len: u64) -> Option<Self> {
        if len > ICONS_MAX {
            return None;
        }
        // SAFETY: there is one of these at a time (`take_icons`), and nothing else uses the place.
        let pages =
            unsafe { mem_map_object(object.handle(), libtoren::window(ICONS_AT), false) }.ok()?;
        let mut all = Self {
            _object: object,
            pages,
            size: usize::try_from(len).ok()?,
            icons: Vec::new(),
        };
        if len > pages.saturating_mul(PAGE) {
            return None;
        }
        let end = FRONT.checked_add(icons::head(&all.read(0..FRONT)?)?)?;
        all.icons = icons::icons(&all.read(FRONT..end)?, all.size)?;
        Some(all)
    }

    /// A copy of a part of it.
    fn read(&self, place: Range<usize>) -> Option<Vec<u8>> {
        let len = place.end.checked_sub(place.start)?;
        if place.end > self.size {
            return None;
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).ok()?;
        let from = libtoren::window(ICONS_AT).checked_add(place.start as u64)?;
        // SAFETY: the place is within the file, which is mapped until this is dropped, and there is room for the copy. The service
        // does not write in it any more; if it did, these would be other bytes.
        unsafe {
            core::ptr::copy_nonoverlapping(from as *const u8, bytes.as_mut_ptr(), len);
            bytes.set_len(len);
        }
        Some(bytes)
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        let len = self.pages.saturating_mul(PAGE);
        // SAFETY: `map` put it there, and [`Self::read`] gives out copies only.
        let _ = unsafe { mem_unmap(libtoren::window(ICONS_AT), len) };
    }
}

impl Service {
    /// The answer, in `buf`, and what came with it.
    fn ask<'b>(
        &self,
        request: Request<'_>,
        buf: &'b mut [u8; MAX_ENCODED],
    ) -> Option<(&'b [u8], Option<OwnedHandle>)> {
        let len = request.encode(buf).ok()?;
        let mut message = Message::new(buf).ok()?;
        message.set_len(len).ok()?;
        let until = clock_get().ok()?.saturating_add(TIME);
        self.endpoint?
            .call(&mut message, Deadline::At(until))
            .ok()?;
        let with = message.caps().map(OwnedHandle::from_received).last();
        let len = message.bytes().len();
        Some((buf.get(..len)?, with))
    }
}

impl System for Service {
    fn now(&mut self) -> Option<Now> {
        let mut buf = [0; MAX_ENCODED];
        let (answer, _) = self.ask(Request::State, &mut buf)?;
        Some(State::decode(answer).ok()?.into())
    }

    fn text(&mut self, request: Request<'_>) -> Option<String> {
        let mut buf = [0; MAX_ENCODED];
        let (answer, object) = self.ask(request, &mut buf)?;
        let len = request.decode_text(answer).ok()??;
        if len > TEXT_MAX {
            return None;
        }
        let bytes = usize::try_from(len).ok()?;
        let object = object?;
        let mut text = Vec::new();
        text.try_reserve_exact(bytes).ok()?;
        let at = libtoren::window(TEXT_AT);
        // SAFETY: only this function uses the place, on the window's one thread. The service makes objects as long as the
        // text, which is looked at below; what it writes there meanwhile is copied as bytes, and read only in the copy.
        unsafe {
            let pages = mem_map_object(object.handle(), at, false).ok()?;
            let is_whole = len <= pages.saturating_mul(PAGE);
            if is_whole {
                core::ptr::copy_nonoverlapping(at as *const u8, text.as_mut_ptr(), bytes);
                text.set_len(bytes);
            }
            mem_unmap(at, pages.saturating_mul(PAGE)).ok()?;
            if !is_whole {
                return None;
            }
        }
        String::from_utf8(text).ok()
    }

    fn take_icons(&mut self) -> bool {
        let mut buf = [0; MAX_ENCODED];
        let Some((answer, Some(object))) = self.ask(Request::Icons, &mut buf) else {
            return false;
        };
        let Ok(Some(len)) = Request::Icons.decode_text(answer) else {
            return false;
        };
        // The old ones make room first.
        self.icons = None;
        self.icons = Pictures::map(object, len);
        self.icons.is_some()
    }

    fn icon(&self, id: &str) -> Option<Vec<u8>> {
        let all = self.icons.as_ref()?;
        all.read(icons::icon(&all.icons, id)?.place.clone())
    }

    fn order(&mut self, request: Request<'_>) -> bool {
        let mut buf = [0; MAX_ENCODED];
        let answer = self.ask(request, &mut buf);
        answer.is_some_and(|(answer, _)| request.decode_yes(answer) == Ok(true))
    }

    fn language(&self) -> &'static str {
        toren_app::language()
    }
}
