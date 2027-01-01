// SPDX-License-Identifier: MIT OR Apache-2.0

//! Parts of a window with pictures of their own (`wl_subcompositor`), which programs use for bars, overlays and
//! video. The host gets a window's pictures together, from the lowest to the highest.
//!
//! A program that binds `wl_subcompositor` gets its pictures back when it has sent the next one, and not as soon as
//! they are copied: what is under a part has to be shown again when the part changes.

use super::{Client, DISPLAY, Done, Host, Kind, NO_MEMORY, NO_METHOD, NO_OBJECT, Window, fault};
use crate::surface::{Area, Buffer, Fit, Next, Place, State, Sub, Surface, both_ends, pixels};
use crate::wire::Arguments;
use crate::{Content, Layer, PIXEL, Rect};
use alloc::rc::Rc;
use alloc::vec::Vec;

/// How deep parts can have parts of their own. No program needs that many, and each takes some of the stack.
const MAX_DEPTH: usize = 8;

impl<H: Host> Client<H> {
    pub(super) fn answer_parts(
        &mut self,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        match opcode {
            0 => self.remove(object),
            1 => {
                let (sub, number, parent) = (args.uint()?, args.uint()?, args.uint()?);
                let (Some(surface), true) = (
                    self.surfaces.get(&number),
                    self.surfaces.contains_key(&parent),
                ) else {
                    return fault(DISPLAY, NO_OBJECT, "no such surface");
                };
                if surface.xdg.is_some() || surface.is_cursor || surface.sub.is_some() {
                    return fault(object, 0, "the surface is something else already");
                }
                let above = self.line(parent);
                if above.contains(&number) {
                    return fault(object, 1, "a surface cannot be a part of itself");
                }
                if above.len().saturating_add(self.depth(number)) > MAX_DEPTH {
                    return fault(DISPLAY, NO_MEMORY, "parts of parts, too deep");
                }
                self.add(sub, Kind::Subsurface(number))?;
                if let Some(surface) = self.surfaces.get_mut(&number) {
                    surface.sub = Some(Sub::new(sub, parent));
                }
                let parent_number = parent;
                if let Some(parent) = self.surfaces.get_mut(&parent_number) {
                    parent.coming_order(parent_number).push(number);
                }
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    pub(super) fn answer_part(
        &mut self,
        host: &mut H,
        object: u32,
        number: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        let sub = self.surfaces.get_mut(&number).and_then(|s| s.sub.as_mut());
        // Without its surface, or the one that it is a part of, nothing is left to do.
        let sub = sub.filter(|sub| sub.object == object);
        match opcode {
            0 => {
                if sub.is_some() {
                    self.take_out(host, number);
                }
                self.remove(object);
            }
            1 => {
                let place = args.ints()?;
                if let Some(sub) = sub {
                    sub.next_at = Some(place);
                }
            }
            2 | 3 => {
                let other = args.uint()?;
                let Some(parent) = sub.map(|sub| sub.parent) else {
                    return Ok(());
                };
                let Some(surface) = self.surfaces.get_mut(&parent) else {
                    return Ok(());
                };
                let order = surface.coming_order(parent);
                if other == number || !order.contains(&other) {
                    return fault(object, 0, "not a part of the same window");
                }
                order.retain(|surface| *surface != number);
                let place = order.iter().position(|surface| *surface == other);
                let place = place.unwrap_or(0).saturating_add(usize::from(opcode == 2));
                order.insert(place, number);
            }
            4 => {
                if let Some(sub) = sub {
                    sub.waits = true;
                }
            }
            5 => {
                if let Some(sub) = sub {
                    sub.waits = false;
                    if !self.waits(number) {
                        self.apply_cached(host, number)?;
                        self.refresh(host, number, false);
                    }
                }
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    /// The surface, the one that it is a part of, and so on up to the window.
    fn line(&self, surface: u32) -> Vec<u32> {
        let above = |number: &u32| {
            let sub = self.surfaces.get(number)?.sub.as_ref();
            sub.map(|sub| sub.parent)
        };
        core::iter::successors(Some(surface), above).collect()
    }

    fn depth(&self, surface: u32) -> usize {
        let parts = self.surfaces.get(&surface).into_iter();
        let parts = parts.flat_map(|s| s.next_order.as_ref().unwrap_or(&s.order));
        let parts = parts.filter(|part| **part != surface);
        let deepest = parts.map(|part| self.depth(*part)).max();
        deepest.unwrap_or(0).saturating_add(1)
    }

    /// The window that shows the surface, also if it is a menu or a part of one. A surface in none is its own.
    pub(super) fn window_of(&self, surface: u32) -> Window {
        let mut window = surface;
        loop {
            window = self.line(window).last().copied().unwrap_or(window);
            let popup = self.surfaces.get(&window).and_then(|s| s.popup.as_ref());
            match popup {
                Some(popup) if !popup.is_dismissed => window = popup.parent,
                _ => return window,
            }
        }
    }

    /// Whether what the program commits for the surface waits for the one that it is a part of.
    pub(super) fn waits(&self, surface: u32) -> bool {
        let mut line = self.line(surface).into_iter();
        line.any(|number| {
            let sub = self.surfaces.get(&number).and_then(|s| s.sub.as_ref());
            sub.is_some_and(|sub| sub.waits)
        })
    }

    /// Keep it for later.
    pub(super) fn cache(&mut self, number: u32, next: Next<H::Memory>) {
        let surface = self.surfaces.get_mut(&number);
        let Some(sub) = surface.and_then(|surface| surface.sub.as_mut()) else {
            return;
        };
        let unused = sub
            .cached
            .get_or_insert_with(Default::default)
            .add_later(next);
        if let Some((buffer, picture)) = unused {
            self.give_back_unless_in_use(buffer, &picture);
        }
    }

    fn apply_cached(&mut self, host: &mut H, number: u32) -> Done {
        let sub = self.surfaces.get_mut(&number).and_then(|s| s.sub.as_mut());
        let next = sub.and_then(|sub| sub.cached.take()).unwrap_or_default();
        self.apply(host, number, next)
    }

    /// The surface has its new state, and now its parts get theirs.
    pub(super) fn apply_parts(&mut self, host: &mut H, number: u32) -> Done {
        let Some(surface) = self.surfaces.get_mut(&number) else {
            return Ok(());
        };
        if let Some(order) = surface.next_order.take() {
            surface.order = order;
        }
        for part in surface.order.clone() {
            let surface = self.surfaces.get_mut(&part);
            let Some(sub) = surface.and_then(|s| s.sub.as_mut()) else {
                continue;
            };
            if part == number {
                continue;
            }
            sub.at = sub.next_at.take().unwrap_or(sub.at);
            if sub.cached.is_some() || self.waits(part) {
                self.apply_cached(host, part)?;
            }
        }
        Ok(())
    }

    /// The surface is no part of a window any more, and is not shown.
    pub(super) fn take_out(&mut self, host: &mut H, number: u32) {
        let window = self.window_of(number);
        let Some(surface) = self.surfaces.get_mut(&number) else {
            return;
        };
        let Some(sub) = surface.sub.take() else {
            return;
        };
        let held = surface.held.take();
        let cached = sub.cached.unwrap_or_default();
        surface.frames.extend(cached.frames);
        if let Some(parent) = self.surfaces.get_mut(&sub.parent) {
            parent.order.retain(|part| *part != number);
            if let Some(order) = &mut parent.next_order {
                order.retain(|part| *part != number);
            }
        }
        for (buffer, picture) in held.into_iter().chain(cached.attached.flatten()) {
            self.give_back_unless_in_use(buffer, &picture);
        }
        self.refresh(host, window, false);
    }

    /// Show what changed in the window that the surface belongs to. With `drawn` the host hears of it also if
    /// nothing did.
    pub(super) fn refresh(&mut self, host: &mut H, surface: u32, drawn: bool) {
        let window = self.window_of(surface);
        let Some(root) = self.surfaces.get(&window) else {
            return;
        };
        let is_shown = root
            .shell
            .as_ref()
            .is_some_and(|shell| shell.state == State::Shown);
        let (Some((view, _)), true, true) = (root.view, is_shown, root.held.is_some()) else {
            return;
        };
        // A program that can draw for any scale can have parts that do, and others that do not: GTK's own part of
        // Firefox's window. Then the window has the screen's pixels, and each part finds its own.
        let scale = if self.has_fractions {
            self.screen.scale
        } else {
            root.scale
        };
        let (own, whole) = (root.scale, view);
        let in_window = move |n: u32| {
            let parts = u64::from(n).saturating_mul(scale.into());
            let parts = parts.saturating_add(u64::from(own >> 1));
            parts.checked_div(own.into()).unwrap_or(0) as u32
        };
        let view = Rect {
            x: in_window(whole.x),
            y: in_window(whole.y),
            width: in_window(whole.width).max(1),
            height: in_window(whole.height).max(1),
        };
        let mut places = Vec::new();
        self.collect(window, [0, 0], &mut places);
        self.collect_popups(window, &mut places);
        let everything = Rect { x: 0, y: 0, ..view };
        let areas: Vec<_> = places
            .iter()
            .filter_map(|place| Some((place, self.area(place, view, scale)?)))
            .collect();

        // Where they are the same surfaces in the same order, only what each of them changed is new.
        let before = &root.shown;
        let is_in = |list: &[(Place, Area)], surface: u32| {
            list.iter().any(|(place, _)| place.surface == surface)
        };
        let areas: Vec<_> = areas.into_iter().map(|(p, area)| (*p, area)).collect();
        let old = before.iter().filter(|(old, _)| is_in(&areas, old.surface));
        let kept = areas.iter().filter(|(new, _)| is_in(before, new.surface));
        let same = old.map(|(p, _)| p.surface).eq(kept.map(|(p, _)| p.surface));
        let mut changed: Vec<Rect> = Vec::new();
        for (place, area) in &areas {
            let old = before.iter().find(|(old, _)| old.surface == place.surface);
            match old {
                Some((_, old)) if old == area => {
                    let surface = self.surfaces.get(&place.surface);
                    let Some((surface, (_, fit))) = surface.and_then(|s| Some((s, s.view?))) else {
                        continue;
                    };
                    let layer = layer_of(area, &fit);
                    let parts = surface.damage.iter();
                    changed.extend(parts.filter_map(|part| layer.shown(*part, scale, everything)));
                }
                old => {
                    // For the window itself this is everything.
                    let both = [old.map(|(_, old)| *old), Some(*area)];
                    let both = both.into_iter().flatten();
                    changed.extend(both.filter_map(|area| cut(area, everything)));
                }
            }
        }
        let gone = before.iter().filter(|(old, _)| !is_in(&areas, old.surface));
        changed.extend(gone.filter_map(|(_, area)| cut(*area, everything)));
        if !same || changed.contains(&everything) {
            changed = [everything].into();
        }

        if drawn || !changed.is_empty() {
            let pictures = areas.iter().filter_map(|(place, area)| {
                let surface = self.surfaces.get(&place.surface)?;
                let (_, buffer) = surface.held.as_ref()?;
                Some((
                    place.surface == window,
                    area,
                    buffer,
                    buffer.pool.borrow(),
                    surface.view?.1,
                ))
            });
            let pictures: Vec<_> = pictures.collect();
            let layers = pictures
                .iter()
                .filter_map(|(is_window, area, buffer, pool, fit)| {
                    let [x, y, ..] = **area;
                    // Of the window itself only the part without the program's own shadows.
                    let part = if *is_window { whole } else { fit.whole() };
                    let picture = fit.picture(buffer, &pool.memory, part)?;
                    Some(Layer { picture, x, y })
                });
            let layers: Vec<_> = layers.collect();
            let content = Content {
                width: view.width,
                height: view.height,
                scale,
                layers: &layers,
            };
            host.show(window, &content, &changed);
        }

        let new = areas.iter().map(|(place, _)| place.surface);
        let new: Vec<u32> = new
            .filter(|new| !before.iter().any(|(old, _)| old.surface == *new))
            .collect();
        for (place, _) in &areas {
            if let Some(surface) = self.surfaces.get_mut(&place.surface) {
                surface.damage.clear();
            }
        }
        let over = self.pointer.over_part(window);
        let is_gone = |part: &u32| areas.iter().all(|(place, _)| place.surface != *part);
        let gone = over.filter(is_gone);
        if let Some(root) = self.surfaces.get_mut(&window) {
            root.shown = areas;
        }
        if gone.is_some() {
            self.pointer_leaves(window);
        }
        for surface in new {
            self.enter_screen(surface);
        }
    }

    /// The surface and its parts that have a picture, from the lowest.
    pub(super) fn collect(&self, number: u32, at: [i32; 2], places: &mut Vec<Place>) {
        let Some(surface) = self.surfaces.get(&number) else {
            return;
        };
        if surface.held.is_none() {
            return;
        }
        let own = [number];
        let order = if surface.order.is_empty() {
            &own[..]
        } else {
            &surface.order
        };
        for part in order {
            if *part == number {
                places.push(Place {
                    surface: number,
                    at,
                });
            } else if let Some(sub) = self.surfaces.get(part).and_then(|s| s.sub.as_ref()) {
                let [x, y] = sub.at;
                self.collect(
                    *part,
                    [at[0].saturating_add(x), at[1].saturating_add(y)],
                    places,
                );
            }
        }
    }

    /// Where it is in the window, in the window's pixels: `x`, `y`, `width` and `height`.
    fn area(&self, place: &Place, view: Rect, scale: u32) -> Option<[i32; 4]> {
        let surface = self.surfaces.get(&place.surface)?;
        surface.held.as_ref()?;
        let (_, fit) = surface.view?;
        if surface.shell.is_some() {
            return Some([0, 0, view.width as i32, view.height as i32]);
        }
        let start = |at: i32, corner: u32| clamp(pixels(at, scale).saturating_sub(corner.into()));
        let size = |pixels: u32| both_ends(0, pixels, fit.scale, scale).1;
        Some([
            start(place.at[0], view.x),
            start(place.at[1], view.y),
            clamp(size(fit.width)),
            clamp(size(fit.height)),
        ])
    }

    /// The program can draw on the picture again when no surface shows it, or will.
    pub(super) fn give_back_unless_in_use(&mut self, number: u32, buffer: &Rc<Buffer<H::Memory>>) {
        let uses = |picture: Option<&(u32, Rc<Buffer<H::Memory>>)>| {
            picture.is_some_and(|(_, picture)| Rc::ptr_eq(picture, buffer))
        };
        let in_use = self.surfaces.values().any(|surface: &Surface<_>| {
            let cached = surface.sub.as_ref().and_then(|sub| sub.cached.as_ref());
            uses(surface.held.as_ref())
                || uses(cached.and_then(|next| next.attached.as_ref()?.as_ref()))
        });
        if !in_use {
            self.give_back(number, buffer);
        }
    }
}

fn clamp(n: i64) -> i32 {
    n.clamp(i32::MIN.into(), i32::MAX.into()) as i32
}

/// The part of `area` that is inside.
fn cut(area: [i32; 4], inside: Rect) -> Option<Rect> {
    crate::surface::clip(area, PIXEL, inside)
}

/// Only to compute with.
fn layer_of(area: &[i32; 4], fit: &Fit) -> Layer<'static, ()> {
    let [x, y, ..] = *area;
    Layer {
        picture: crate::Picture {
            memory: &(),
            offset: 0,
            stride: 0,
            width: fit.width,
            height: fit.height,
            opaque: false,
            scale: fit.scale,
            stretch: None,
        },
        x,
        y,
    }
}
