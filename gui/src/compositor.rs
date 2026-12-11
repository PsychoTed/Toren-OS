// SPDX-License-Identifier: MIT OR Apache-2.0
//! Stacking, clipping and input routing for two independent app surfaces.

use crate::{Error, Size};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SurfaceId {
    First,
    Second,
}

impl SurfaceId {
    pub const fn index(self) -> usize {
        match self {
            Self::First => 0,
            Self::Second => 1,
        }
    }

    fn other(self) -> Self {
        match self {
            Self::First => Self::Second,
            Self::Second => Self::First,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Hit {
    pub surface: SurfaceId,
    pub x: usize,
    pub y: usize,
}

/// The compositor owns both surface positions and their order. App clients
/// supply only pixels. Both app surfaces have the same size in this prototype.
pub struct Desktop {
    viewport: Size,
    surface_size: Size,
    positions: [Point; 2],
    front: SurfaceId,
    focus: Option<SurfaceId>,
    pressed: Option<SurfaceId>,
    drag: Option<Hit>,
}

impl Desktop {
    pub fn new(viewport: Size, surface_size: Size, positions: [Point; 2]) -> Result<Self, Error> {
        for size in [viewport, surface_size] {
            size.pixel_count()?;
            i32::try_from(size.width).map_err(|_| Error::InvalidSize)?;
            i32::try_from(size.height).map_err(|_| Error::InvalidSize)?;
        }
        Ok(Self {
            viewport,
            surface_size,
            positions,
            front: SurfaceId::Second,
            focus: Some(SurfaceId::Second),
            pressed: None,
            drag: None,
        })
    }

    pub fn focused(&self) -> Option<SurfaceId> {
        self.focus
    }

    pub fn position(&self, id: SurfaceId) -> Point {
        self.positions[id.index()]
    }

    pub fn move_surface(&mut self, id: SurfaceId, position: Point) {
        self.positions[id.index()] = position;
    }

    fn coordinates(&self, id: SurfaceId, point: Point) -> Option<Hit> {
        let local = |absolute: i32, origin: i32, extent| {
            let value = usize::try_from(i64::from(absolute) - i64::from(origin)).ok()?;
            (value < extent).then_some(value)
        };
        let position = self.position(id);
        Some(Hit {
            surface: id,
            x: local(point.x, position.x, self.surface_size.width)?,
            y: local(point.y, position.y, self.surface_size.height)?,
        })
    }

    pub fn hit_test(&self, point: Point) -> Option<Hit> {
        if !self.in_viewport(point) {
            return None;
        }
        self.coordinates(self.front, point)
            .or_else(|| self.coordinates(self.front.other(), point))
    }

    fn in_viewport(&self, point: Point) -> bool {
        point.x >= 0
            && point.y >= 0
            && (point.x as usize) < self.viewport.width
            && (point.y as usize) < self.viewport.height
    }

    fn focus_at(&mut self, point: Point) -> Option<Hit> {
        let hit = self.hit_test(point);
        self.focus = hit.map(|hit| hit.surface);
        if let Some(hit) = hit {
            self.front = hit.surface;
        }
        hit
    }

    pub fn pointer_down(&mut self, point: Point) -> Option<Hit> {
        if self.drag.is_some() {
            return None;
        }
        let hit = self.focus_at(point);
        self.pressed = self.focus;
        hit
    }

    /// Take ownership of the gesture and raise the surface under the pointer.
    pub fn begin_drag(&mut self, point: Point) -> Option<SurfaceId> {
        if self.drag.is_some() {
            return None;
        }
        self.pressed = None;
        let grab = self.focus_at(point)?;
        self.drag = Some(grab);
        Some(grab.surface)
    }

    /// Retain the original grab offset even when movement clips the app.
    pub fn drag_to(&mut self, point: Point) {
        let Some(drag) = &self.drag else { return };
        let position = Point {
            x: point.x.saturating_sub(drag.x as i32),
            y: point.y.saturating_sub(drag.y as i32),
        };
        self.move_visible(drag.surface, position);
    }

    pub fn end_drag(&mut self, point: Point) {
        self.drag_to(point);
        self.drag = None;
    }

    /// Keep a strip of the app accessible when moving it past a viewport edge.
    pub fn move_visible(&mut self, id: SurfaceId, position: Point) {
        fn clamp_axis(position: i32, viewport: usize, surface: usize) -> i32 {
            let strip = viewport.min(surface).min(24) as i32;
            position.clamp(strip - surface as i32, viewport as i32 - strip)
        }
        self.move_surface(
            id,
            Point {
                x: clamp_axis(position.x, self.viewport.width, self.surface_size.width),
                y: clamp_axis(position.y, self.viewport.height, self.surface_size.height),
            },
        );
    }

    /// Keep a click with the app that received the press. Outside releases
    /// return no hit and the caller cancels the app's pending click.
    pub fn pointer_up(&mut self, point: Point) -> Option<Hit> {
        let id = self.pressed.take()?;
        if self.in_viewport(point) {
            self.coordinates(id, point)
        } else {
            None
        }
    }

    pub fn cancel_pointer(&mut self) {
        self.pressed = None;
        self.drag = None;
    }

    /// App pixels are premultiplied RGBA. The composed desktop is opaque.
    pub fn compose(
        &self,
        output: &mut [[u8; 4]],
        surfaces: [&[[u8; 4]]; 2],
        background: [u8; 3],
    ) -> Result<(), Error> {
        if output.len() != self.viewport.pixel_count()?
            || surfaces
                .iter()
                .any(|pixels| pixels.len() != self.surface_size.width * self.surface_size.height)
        {
            return Err(Error::InvalidSize);
        }

        let [r, g, b] = background;
        output.fill([r, g, b, 255]);
        for id in [self.front.other(), self.front] {
            let position = self.position(id);
            let x = i64::from(position.x);
            let y = i64::from(position.y);
            let left = x.max(0);
            let top = y.max(0);
            let right = (x + self.surface_size.width as i64).min(self.viewport.width as i64);
            let bottom = (y + self.surface_size.height as i64).min(self.viewport.height as i64);
            if right <= left || bottom <= top {
                continue;
            }

            let width = (right - left) as usize;
            let source = surfaces[id.index()];
            for row in top..bottom {
                let src = (row - y) as usize * self.surface_size.width + (left - x) as usize;
                let dst = row as usize * self.viewport.width + left as usize;
                for (target, &pixel) in output[dst..dst + width]
                    .iter_mut()
                    .zip(&source[src..src + width])
                {
                    match pixel[3] {
                        0 => {}
                        255 => *target = pixel,
                        alpha => {
                            for channel in 0..3 {
                                let behind = (u16::from(target[channel]) * u16::from(255 - alpha)
                                    + 127)
                                    / 255;
                                target[channel] = pixel[channel].saturating_add(behind as u8);
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
