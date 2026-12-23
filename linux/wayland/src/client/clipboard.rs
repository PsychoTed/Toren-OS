// SPDX-License-Identifier: MIT OR Apache-2.0

//! The clipboard (`wl_data_device_manager`). A program that has something in it is asked for it when another one
//! wants it: the data goes from one to the other through a file that the reader made, and never comes here.
//!
//! Only a program whose window has the focus can put something there, or hears what there is. So one in the
//! background cannot watch it. Dragging between programs is not supported: it ends as soon as it begins.

use super::{
    Client, DISPLAY, Done, Host, Kind, MAX_OBJECTS, MAX_OUTPUT, NO_METHOD, NO_OBJECT, SERVERS,
    fault,
};
use crate::wire::{Arguments, event};
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

/// Forms of the same data that a program can offer. More are left out.
const MAX_TYPES: usize = 256;
/// No action: nothing can be dragged.
const NONE: u32 = 0;

/// The forms in which there is something, as MIME types.
pub type Types = Rc<[String]>;

#[derive(Default)]
pub struct Clipboard {
    /// What the program could put there. The numbers are of its `wl_data_source`s.
    sources: BTreeMap<u32, Vec<String>>,
    /// The one that is there.
    own: Option<u32>,
    /// What there is, from whichever program.
    now: Option<Types>,
    /// The `wl_data_offer`s that stand for it.
    offers: Vec<u32>,
}

impl Clipboard {
    pub fn has_own(&self) -> bool {
        self.own.is_some()
    }
}

impl<H: Host> Client<H> {
    /// Something else is in the clipboard, or nothing: tell every program, also the one that it comes from.
    pub fn set_clipboard(&mut self, types: Option<Types>) {
        self.clipboard.now = types;
        self.clipboard.offers.clear();
        if self.keys.focus.is_some() {
            self.offer_clipboard();
        }
    }

    /// What the program had in the clipboard is not there any more.
    pub fn lose_clipboard(&mut self) {
        if let Some(source) = self.clipboard.own.take() {
            event(&mut self.output, source, 2, |_| ());
        }
    }

    /// Another program wants what this one has in the clipboard: let it write that to `file`. If it has nothing, the
    /// file is closed.
    pub fn write_clipboard(&mut self, form: &str, file: H::File) {
        if let Some(source) = self.clipboard.own
            && self.output.len() <= MAX_OUTPUT
            && self.output_files.len() < super::MAX_OUTPUT_FILES
        {
            self.output_files.push(file);
            event(&mut self.output, source, 1, |e| e.string(form));
        }
    }

    /// The program is to know what there is.
    pub(super) fn offer_clipboard(&mut self) {
        let devices = self.objects.iter();
        let devices = devices.filter(|(_, kind)| **kind == Kind::DataDevice);
        let devices: Vec<u32> = devices.map(|(object, _)| *object).collect();
        for device in devices {
            self.offer_to(device);
        }
    }

    fn offer_to(&mut self, device: u32) {
        let mut offer = 0;
        // One that is so far behind hears it the next time.
        let behind = self.objects.len() >= MAX_OBJECTS || self.output.len() > MAX_OUTPUT;
        if let Some(types) = self.clipboard.now.clone().filter(|_| !behind) {
            let mut numbers = SERVERS..=u32::MAX;
            offer = numbers
                .find(|number| !self.objects.contains_key(number))
                .unwrap_or(SERVERS);
            self.objects.insert(offer, Kind::DataOffer);
            self.clipboard.offers.push(offer);
            event(&mut self.output, device, 0, |e| e.uint(offer));
            for form in types.iter() {
                event(&mut self.output, offer, 0, |e| e.string(form));
            }
        }
        event(&mut self.output, device, 5, |e| e.uint(offer));
    }

    pub(super) fn answer_data_manager(
        &mut self,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => {
                let source = args.uint()?;
                self.add(source, Kind::DataSource)?;
                self.clipboard.sources.insert(source, Vec::new());
            }
            1 => {
                let (device, _) = (args.uint()?, args.uint()?);
                self.add(device, Kind::DataDevice)?;
                if self.keys.focus.is_some() {
                    self.offer_to(device);
                }
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    pub(super) fn answer_data_source(
        &mut self,
        host: &mut H,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => {
                let form = args.string()?;
                if let Some(types) = self.clipboard.sources.get_mut(&object)
                    && types.len() < MAX_TYPES
                {
                    types.push(form.into());
                }
            }
            1 => {
                self.clipboard.sources.remove(&object);
                self.remove(object);
                if self.clipboard.own == Some(object) {
                    self.clipboard.own = None;
                    host.copy(None);
                }
            }
            // What can be done with it when it is dragged.
            2 => drop(args.uint()?),
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    pub(super) fn answer_data_device(
        &mut self,
        host: &mut H,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => {
                let (source, _, icon, _) = (args.uint()?, args.uint()?, args.uint()?, args.uint()?);
                if icon != 0 {
                    match self.surfaces.get_mut(&icon) {
                        Some(surface) if surface.xdg.is_none() && surface.sub.is_none() => {
                            surface.is_cursor = true;
                        }
                        Some(_) => return fault(object, 0, "a part of a window cannot be dragged"),
                        None => return fault(DISPLAY, NO_OBJECT, "no such surface"),
                    }
                }
                if self.clipboard.sources.contains_key(&source) {
                    event(&mut self.output, source, 2, |_| ());
                }
            }
            1 => {
                let (source, _) = (args.uint()?, args.uint()?);
                if source != 0 && !self.clipboard.sources.contains_key(&source) {
                    return fault(DISPLAY, NO_OBJECT, "nothing to put in the clipboard");
                }
                if self.keys.focus.is_none() {
                    if source != 0 {
                        event(&mut self.output, source, 2, |_| ());
                    }
                    return Ok(());
                }
                if self.clipboard.own == Some(source) {
                    return Ok(());
                }
                self.lose_clipboard();
                let types = self.clipboard.sources.get(&source);
                self.clipboard.own = types.map(|_| source);
                host.copy(types.map(|types| types.as_slice().into()));
            }
            2 => self.remove(object),
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    pub(super) fn answer_data_offer(
        &mut self,
        host: &mut H,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => drop((args.uint()?, args.string()?)),
            1 => {
                let form = args.string()?;
                let Some(file) = self.files.pop_front() else {
                    return fault(DISPLAY, NO_METHOD, "no open file to write to");
                };
                let now = self.clipboard.now.as_ref();
                let is_there = now.is_some_and(|types| types.iter().any(|known| known == form));
                // Otherwise the file is closed, and the program sees that there is nothing.
                if is_there && self.clipboard.offers.contains(&object) {
                    host.paste(form, file);
                }
            }
            2 => {
                self.clipboard.offers.retain(|offer| *offer != object);
                self.remove(object);
            }
            3 => return fault(object, 0, "nothing was dropped"),
            4 => {
                let _ = args.ints::<2>()?;
                event(&mut self.output, object, 2, |e| e.uint(NONE));
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }
}
