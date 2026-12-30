// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pictures that the graphics card has drawn (`linux-dmabuf`, version 4). They are shown as those in shared memory are: the
//! host reads them. So only rows of pixels one after the other are offered, which every card can write.
//!
//! The protocol says nothing about when the card has finished. Mesa says it to the memory of the picture instead, before it shows
//! that, and the library waits there (`linux/src/cards.rs`).

use super::{
    ARGB, Client, DISPLAY, Done, Host, Kind, MAX_FILES, MAX_OBJECTS, NO_MEMORY, NO_METHOD,
    NO_OBJECT, SERVERS, XRGB, fault,
};
use crate::surface::{Buffer, Pool};
use crate::wire::{Arguments, event};
use alloc::rc::Rc;
use core::cell::RefCell;

/// `DRM_FORMAT_ARGB8888` and `DRM_FORMAT_XRGB8888`, with what `wl_shm` calls them.
const FORMATS: [(u32, u32); 2] = [(0x3432_5241, ARGB), (0x3432_5258, XRGB)];
/// `DRM_FORMAT_MOD_LINEAR`: rows of pixels.
const LINEAR: u64 = 0;
/// `DRM_FORMAT_MOD_INVALID`: the driver does not say. Venus does this with a renderer that cannot name the order, and then
/// makes rows as well.
const UNNAMED: u64 = 0x00ff_ffff_ffff_ffff;
/// The program is told of all formats at once.
const LISTED: usize = FORMATS.len() * 16;

// Codes of `zwp_linux_buffer_params_v1.error`.
const ALREADY_USED: u32 = 0;
const PLANE_INDEX: u32 = 1;
const PLANE_SET: u32 = 2;
const INCOMPLETE: u32 = 3;
const INVALID_FORMAT: u32 = 4;
const INVALID_SIZE: u32 = 5;
const OUT_OF_BOUNDS: u32 = 6;
const INVALID_PICTURE: u32 = 7;

/// What a picture is made of. Each can become one picture.
pub(super) enum Parts<F> {
    None,
    Memory { file: F, offset: u32, stride: u32 },
    Used,
}

/// The device's number as an array of bytes.
fn words(device: u64) -> [u32; 2] {
    [device as u32, (device >> 32) as u32]
}

impl<H: Host> Client<H> {
    /// For programs from before version 4, which hear the formats at once.
    pub(super) fn describe_formats(&mut self, object: u32, version: u32) {
        for (format, _) in FORMATS {
            match version {
                ..3 => event(&mut self.output, object, 0, |e| e.uint(format)),
                3 => event(&mut self.output, object, 1, |e| {
                    let [low, high] = words(LINEAR);
                    [format, high, low].into_iter().for_each(|n| e.uint(n));
                }),
                _ => {}
            }
        }
    }

    pub(super) fn answer_drawn(
        &mut self,
        host: &mut H,
        object: u32,
        version: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => self.remove(object),
            1 => {
                let parts = args.uint()?;
                self.add(parts, Kind::Parts)?;
                self.parts.insert(parts, Parts::None);
            }
            2 | 3 if version >= 4 => {
                let feedback = args.uint()?;
                // The same for all windows: there is one card, and one way to show its pictures.
                if opcode == 3 && !matches!(self.objects.get(&args.uint()?), Some(Kind::Surface)) {
                    return fault(DISPLAY, NO_OBJECT, "no such surface");
                }
                self.describe_card(host, feedback)?;
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    fn describe_card(&mut self, host: &mut H, feedback: u32) -> Done {
        self.add(feedback, Kind::Feedback)?;
        let mut table = [0; LISTED];
        for (entry, (format, _)) in table.as_chunks_mut::<16>().0.iter_mut().zip(FORMATS) {
            let [a, b, c, d] = format.to_le_bytes();
            // Then four bytes without a meaning, and the modifier, which is 0.
            *entry = [a, b, c, d, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        }
        let Some(file) = host.new_file(&table) else {
            return fault(DISPLAY, NO_MEMORY, "there is no memory for the formats");
        };
        self.output_files.push(file);
        let device = words(self.screen.card.unwrap_or(0));
        let out = &mut self.output;
        event(out, feedback, 1, |e| e.uint(LISTED as u32));
        event(out, feedback, 2, |e| e.words(device));
        event(out, feedback, 4, |e| e.words(device));
        event(out, feedback, 6, |e| e.uint(0));
        // The first and the second of the table, as numbers of 16 bits.
        event(out, feedback, 5, |e| e.words([1 << 16]));
        event(out, feedback, 3, |_| ());
        event(out, feedback, 0, |_| ());
        Ok(())
    }

    pub(super) fn answer_picture_parts(
        &mut self,
        host: &mut H,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => {
                self.parts.remove(&object);
                self.remove(object);
            }
            1 => self.add_memory(object, args)?,
            2 => {
                let made = self.make_picture(host, object, args)?;
                let is_full = self.objects.len() >= MAX_OBJECTS;
                match made.filter(|_| !is_full) {
                    Some(picture) => {
                        let number = self.free_number();
                        self.objects.insert(number, Kind::Buffer);
                        self.buffers.insert(number, Rc::new(picture));
                        event(&mut self.output, object, 0, |e| e.uint(number));
                    }
                    None => event(&mut self.output, object, 1, |_| ()),
                }
            }
            3 => {
                let number = args.uint()?;
                self.add(number, Kind::Buffer)?;
                let Some(picture) = self.make_picture(host, object, args)? else {
                    return fault(object, INVALID_PICTURE, "a picture that cannot be used");
                };
                self.buffers.insert(number, Rc::new(picture));
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    fn add_memory(&mut self, object: u32, args: &mut Arguments<'_>) -> Done {
        let (plane, offset, stride) = (args.uint()?, args.uint()?, args.uint()?);
        let modifier = u64::from(args.uint()?) << 32 | u64::from(args.uint()?);
        let Some(file) = self.files.pop_front() else {
            return fault(DISPLAY, NO_METHOD, "no open file came with the memory");
        };
        // The formats that are offered have all of a pixel in one place.
        if plane != 0 {
            return fault(object, PLANE_INDEX, "a format with several parts");
        }
        if !matches!(modifier, LINEAR | UNNAMED) {
            return fault(object, INVALID_FORMAT, "an order that was not offered");
        }
        // Each keeps a file open.
        if self.parts.len() > MAX_FILES {
            return fault(DISPLAY, NO_MEMORY, "too many pictures that are not made");
        }
        match self.parts.get_mut(&object) {
            Some(parts @ Parts::None) => {
                *parts = Parts::Memory {
                    file,
                    offset,
                    stride,
                };
                Ok(())
            }
            Some(Parts::Memory { .. }) => fault(object, PLANE_SET, "memory that is there already"),
            _ => fault(object, ALREADY_USED, "the picture is made already"),
        }
    }

    /// `None`: it breaks no rule, but it cannot be shown.
    fn make_picture(
        &mut self,
        host: &mut H,
        object: u32,
        args: &mut Arguments<'_>,
    ) -> Result<Option<Buffer<H::Memory>>, super::Fault> {
        let [width, height] = args.ints()?;
        let (format, flags) = (args.uint()?, args.uint()?);
        let parts = self.parts.get_mut(&object);
        let parts = parts.map(|parts| core::mem::replace(parts, Parts::Used));
        let (file, offset, stride) = match parts {
            Some(Parts::Memory {
                file,
                offset,
                stride,
            }) => (file, offset, stride),
            Some(Parts::None) => return fault(object, INCOMPLETE, "a picture without memory"),
            _ => return fault(object, ALREADY_USED, "the picture is made already"),
        };
        let Some((_, format)) = FORMATS.into_iter().find(|(known, _)| *known == format) else {
            return fault(object, INVALID_FORMAT, "a format that was not offered");
        };
        if width < 1 || height < 1 {
            return fault(object, INVALID_SIZE, "a picture without a size");
        }
        let size = (width, height, stride);
        let Some(end) = Buffer::<H::Memory>::end(offset, size) else {
            return fault(
                object,
                OUT_OF_BOUNDS,
                "a picture that is not inside its memory",
            );
        };
        // Upside down, or in two halves: no driver asks for that any more.
        if flags != 0 {
            return Ok(None);
        }
        Ok(host.map(file, end).map(|memory| {
            let pool = Rc::new(RefCell::new(Pool { memory, len: end }));
            Buffer::new(pool, offset, size, format == XRGB)
        }))
    }

    /// For an object that the server makes. There has to be room for one.
    pub(super) fn free_number(&self) -> u32 {
        let mut numbers = SERVERS..=u32::MAX;
        numbers
            .find(|number| !self.objects.contains_key(number))
            .unwrap_or(SERVERS)
    }
}
