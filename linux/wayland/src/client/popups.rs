// SPDX-License-Identifier: MIT OR Apache-2.0

//! Menus, tooltips and the like (`xdg_popup`). Toren's windows have none, so they are drawn in the window that they
//! belong to, over all else, and nothing of them is outside of it. Programs hear how much room there is, and most
//! place their menus accordingly, or make them smaller.

use super::{Client, DISPLAY, Done, Host, Kind, NO_MEMORY, NO_METHOD, NO_OBJECT, Window, fault};
use crate::positioner::{EDGES, Positioner};
use crate::surface::{Place, Popup, State};
use crate::wire::{Arguments, event};
use alloc::vec::Vec;

/// At the same time, of all windows of a program.
const MAX_POPUPS: usize = 64;

impl<H: Host> Client<H> {
    pub(super) fn answer_positioner(
        &mut self,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        let Some(positioner) = self.positioners.get_mut(&object) else {
            return fault(DISPLAY, NO_OBJECT, "no such object");
        };
        match opcode {
            0 => {
                self.positioners.remove(&object);
                self.remove(object);
            }
            1 => {
                positioner.size = args.ints()?;
                if positioner.size.iter().any(|n| *n <= 0) {
                    return fault(object, 0, "a menu without a size");
                }
            }
            2 => {
                let area = args.ints()?;
                if area[2] < 0 || area[3] < 0 {
                    return fault(object, 0, "a size below zero");
                }
                positioner.beside = Some(area);
            }
            3 | 4 => {
                let edge = args.uint()?;
                if edge >= EDGES {
                    return fault(object, 0, "no such edge");
                }
                if opcode == 3 {
                    positioner.anchor = edge;
                } else {
                    positioner.gravity = edge;
                }
            }
            5 => positioner.changes = args.uint()?,
            6 => positioner.offset = args.ints()?,
            // It wants to hear of a better place when its window changes: it keeps the one that it has.
            7 => {}
            // The parent's size to come. The one that it has now is used.
            8 => drop(args.ints::<2>()?),
            9 => drop(args.uint()?),
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    /// `xdg_surface.get_popup`. The surface is nothing else yet.
    pub(super) fn new_popup(&mut self, object: u32, number: u32, args: &mut Arguments<'_>) -> Done {
        let (popup, parent, positioner) = (args.uint()?, args.uint()?, args.uint()?);
        let Some(Kind::ShellSurface(parent_number, _)) = self.objects.get(&parent).copied() else {
            return fault(DISPLAY, NO_OBJECT, "a menu needs a window");
        };
        let above = self.surfaces.get(&parent_number);
        if above.is_none_or(|above| above.shell.is_none() && above.popup.is_none()) {
            return fault(parent, 1, "a menu of what is no window yet");
        }
        let Some(positioner) = self.positioners.get(&positioner).copied() else {
            return fault(DISPLAY, NO_OBJECT, "no such place for a menu");
        };
        let popups = self.surfaces.values().filter(|s| s.popup.is_some());
        if popups.count() >= MAX_POPUPS {
            return fault(DISPLAY, NO_MEMORY, "too many menus");
        }
        self.add(popup, Kind::Popup(number))?;
        // What is under it has to be there when it goes away.
        self.has_parts = true;
        if let Some(surface) = self.surfaces.get_mut(&number) {
            surface.popup = Some(Popup::new(popup, parent_number, positioner));
        }
        self.place_popup(object, number, positioner).map(|_| ())
    }

    /// Where it goes, if it is in a window.
    fn place_popup(
        &self,
        object: u32,
        number: u32,
        positioner: Positioner,
    ) -> Result<Option<[i32; 4]>, super::Fault> {
        let popup = self.surfaces.get(&number).and_then(|s| s.popup.as_ref());
        let Some(popup) = popup else {
            return Ok(None);
        };
        let Some(window) = self.surfaces.get(&self.window_of(number)) else {
            return Ok(None);
        };
        // A window without a picture has no size yet, and shows no menus.
        let room = window.view.map_or([0, 0], |(view, _)| {
            [view.width, view.height].map(|n| n.checked_div(window.scale).unwrap_or(0) as i32)
        });
        let parent = self.popup_corner(popup.parent);
        match positioner.place(parent, room) {
            Some(area) => Ok(Some(area)),
            None => fault(object, 5, "a menu without a size or a place"),
        }
    }

    /// The corner of a window or a menu, without its shadow, from the one of the window.
    fn popup_corner(&self, number: u32) -> [i32; 2] {
        let mut corner = [0, 0_i32];
        let mut popup = self.surfaces.get(&number).and_then(|s| s.popup.as_ref());
        while let Some(this) = popup {
            let [x, y] = this.at;
            corner = [corner[0].saturating_add(x), corner[1].saturating_add(y)];
            popup = self
                .surfaces
                .get(&this.parent)
                .and_then(|s| s.popup.as_ref());
        }
        corner
    }

    /// Tell the program where its menu goes, and how large it is to be.
    fn configure_popup(&mut self, object: u32, number: u32, token: Option<u32>) -> Done {
        let popup = self.surfaces.get(&number).and_then(|s| s.popup.as_ref());
        let Some(positioner) = popup.map(|popup| popup.positioner) else {
            return Ok(());
        };
        let Some([x, y, width, height]) = self.place_popup(object, number, positioner)? else {
            return Ok(());
        };
        let serial = self.next_serial();
        let Some(surface) = self.surfaces.get_mut(&number) else {
            return Ok(());
        };
        let (Some(popup), Some(xdg)) = (&mut surface.popup, surface.xdg) else {
            return Ok(());
        };
        if popup.told.len() >= super::MAX_TOLD {
            popup.told.pop_front();
        }
        popup.told.push_back((serial, [x, y]));
        if let Some(token) = token {
            event(&mut self.output, popup.object, 2, |e| e.uint(token));
        }
        event(&mut self.output, popup.object, 0, |e| {
            [x, y, width, height].into_iter().for_each(|n| e.int(n));
        });
        event(&mut self.output, xdg, 0, |e| e.uint(serial));
        Ok(())
    }

    pub(super) fn answer_popup(
        &mut self,
        host: &mut H,
        object: u32,
        number: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => {
                self.close_popups(host, number);
                self.hide_popup(host, number);
                if let Some(surface) = self.surfaces.get_mut(&number) {
                    surface.popup = None;
                }
                self.remove(object);
            }
            1 => {
                let _ = args.ints::<2>()?;
                let surface = self.surfaces.get_mut(&number);
                if let Some(popup) = surface.and_then(|s| s.popup.as_mut()) {
                    if popup.state == State::Shown {
                        return fault(object, 0, "the menu is there already");
                    }
                    popup.takes_keys = true;
                }
            }
            2 => {
                let (positioner, token) = (args.uint()?, args.uint()?);
                let Some(positioner) = self.positioners.get(&positioner).copied() else {
                    return fault(DISPLAY, NO_OBJECT, "no such place for a menu");
                };
                let surface = self.surfaces.get_mut(&number);
                let Some(popup) = surface.and_then(|s| s.popup.as_mut()) else {
                    return Ok(());
                };
                popup.positioner = positioner;
                // Before that it hears its place with its first `commit`.
                if popup.state != State::New && !popup.is_dismissed {
                    self.configure_popup(object, number, Some(token))?;
                }
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    /// The program committed a menu. Returns whether it can show what came with that.
    pub(super) fn commit_popup(
        &mut self,
        host: &mut H,
        number: u32,
        picture: Option<bool>,
    ) -> Result<bool, super::Fault> {
        let window = self.window_of(number);
        let surface = self.surfaces.get_mut(&number);
        let Some((popup, xdg)) = surface.and_then(|s| Some((s.popup.as_mut()?, s.xdg?))) else {
            return Ok(false);
        };
        if popup.is_dismissed {
            return Ok(false);
        }
        match (popup.state, picture) {
            (State::New | State::Waiting, Some(true)) => {
                return fault(xdg, 3, "a picture before the menu's place was known");
            }
            (State::New, _) => {
                popup.state = State::Waiting;
                self.configure_popup(xdg, number, None)?;
            }
            (State::Shown, Some(false)) => {
                // As if it had just been made.
                popup.state = State::New;
                popup.told.clear();
                self.close_popups(host, number);
                self.hide_popup(host, number);
                return Ok(false);
            }
            (State::Ready | State::Shown, _) => {
                popup.at = popup.next_at.take().unwrap_or(popup.at);
                if popup.state == State::Shown || picture.is_none() {
                    return Ok(true);
                }
                let parent = popup.parent;
                popup.state = State::Shown;
                let root = self.surfaces.get_mut(&window);
                match root {
                    Some(root) if parent == window || root.popups.contains(&parent) => {
                        root.popups.push(number);
                    }
                    _ => {
                        // What it belongs to is not there.
                        self.dismiss(number);
                        return Ok(false);
                    }
                }
                self.move_keys();
            }
            _ => {}
        }
        Ok(true)
    }

    /// The user does not want the menus that belong to the surface any more, or it is gone.
    pub(super) fn close_popups(&mut self, host: &mut H, above: u32) {
        let mut line = Vec::from([above]);
        let mut next = 0;
        while let Some(parent) = line.get(next).copied() {
            let popups = self.surfaces.iter().filter(|(_, surface)| {
                let popup = surface.popup.as_ref();
                popup.is_some_and(|popup| popup.parent == parent && !popup.is_dismissed)
            });
            line.extend(popups.map(|(number, _)| *number));
            next = next.saturating_add(1);
        }
        // The last one that opened closes first.
        for popup in line.into_iter().skip(1).rev() {
            self.hide_popup(host, popup);
            self.dismiss(popup);
        }
    }

    /// The window has the focus no more: close the menus that wanted it.
    pub(super) fn leave_popups(&mut self, host: &mut H, window: Window) {
        let Some(root) = self.surfaces.get(&window) else {
            return;
        };
        let takes_keys = |number: &&u32| {
            let popup = self.surfaces.get(number).and_then(|s| s.popup.as_ref());
            popup.is_some_and(|popup| popup.takes_keys)
        };
        if let Some(first) = root.popups.iter().find(takes_keys).copied() {
            self.close_popups(host, first);
            self.hide_popup(host, first);
            self.dismiss(first);
        }
    }

    /// The program hears that the menu is closed. It has no window any more.
    fn dismiss(&mut self, number: u32) {
        let surface = self.surfaces.get_mut(&number);
        if let Some(popup) = surface.and_then(|s| s.popup.as_mut()) {
            popup.is_dismissed = true;
            popup.parent = 0;
            event(&mut self.output, popup.object, 1, |_| ());
        }
    }

    fn hide_popup(&mut self, host: &mut H, number: u32) {
        let window = self.window_of(number);
        if let Some(root) = self.surfaces.get_mut(&window) {
            root.popups.retain(|popup| *popup != number);
        }
        self.move_keys();
        let surface = self.surfaces.get_mut(&number);
        let held = surface.and_then(|surface| {
            surface.view = None;
            surface.held.take()
        });
        if let Some((buffer, picture)) = held {
            self.give_back_unless_in_use(buffer, &picture);
        }
        self.refresh(host, window, false);
    }

    /// The surface of the window that gets the keys: the last menu that wanted them, or the window's own.
    pub(super) fn takes_keys(&self, window: Window) -> u32 {
        let popups = self.surfaces.get(&window).map(|root| &root.popups);
        let mut popups = popups.into_iter().flatten().rev();
        let found = popups.find(|number| {
            let popup = self.surfaces.get(number).and_then(|s| s.popup.as_ref());
            popup.is_some_and(|popup| popup.takes_keys)
        });
        found.copied().unwrap_or(window)
    }

    /// The menus of the window and their parts, over the window's own.
    pub(super) fn collect_popups(&self, window: Window, places: &mut Vec<Place>) {
        let Some(root) = self.surfaces.get(&window) else {
            return;
        };
        let corner = |geometry: Option<[i32; 4]>| geometry.map_or([0, 0], |[x, y, ..]| [x, y]);
        let own = corner(root.geometry);
        for number in &root.popups {
            let Some(surface) = self.surfaces.get(number) else {
                continue;
            };
            let (at, shadow) = (self.popup_corner(*number), corner(surface.geometry));
            let at = |i: usize| at[i].saturating_add(own[i]).saturating_sub(shadow[i]);
            self.collect(*number, [at(0), at(1)], places);
        }
    }
}
