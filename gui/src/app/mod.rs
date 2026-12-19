// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app-facing toolkit (ADR-0033): an app is state, messages and a view.
//!
//! [`Ui`] runs one app in one window independently of any backend: feed it
//! keys, pointer events, a size, a language and a palette; it calls the
//! app's `update`, rebuilds the view, paints into a pixel buffer and keeps
//! the semantic tree. The headless tests and the Toren backend drive it the
//! same way.

mod layout;
mod paint;
mod text;
mod theme;
mod view;

pub use layout::{Rect, WidgetKey};
pub use text::{Arg, Text};
pub use theme::{Palette, Role};
pub use toren_i18n::MsgId;
pub use toren_keymap::{Key, KeyEvent, Layout, Modifiers, Named};
pub use view::{Align, Element, Length, SemanticRole, TextSize, button, column, grid, label, row};

use crate::Size;
use alloc::string::String;
use alloc::vec::Vec;
use layout::{Placed, Widget};
use toren_i18n::{Localizer, ParseError};
use toren_keymap::Keyboard;

/// Work an app asks for besides changing its state.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Task {
    None,
    /// Close the window (after the app saved what it had to).
    Close,
}

/// An application.
pub trait App {
    type Message: Clone;

    /// The window title.
    fn title(&self) -> Text;

    /// The only place the app's state changes.
    fn update(&mut self, message: Self::Message) -> Task;

    /// The widgets for the current state.
    fn view(&self) -> Element<Self::Message>;

    /// A key no widget used (shortcuts, typing into a calculator).
    fn key(&self, _event: &KeyEvent) -> Option<Self::Message> {
        None
    }

    /// The size the window asks for when it opens (ADR-0033 section 8).
    fn window(&self) -> WindowSpec {
        WindowSpec::DEFAULT
    }
}

/// The window size an app proposes, in logical pixels. The compositor
/// clamps it to `min`/`max` and the work area, and the user can always
/// resize within those limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowSpec {
    pub size: Size,
    pub min: Option<Size>,
    pub max: Option<Size>,
    /// The app handles Esc itself, so Esc does not leave fullscreen (F11
    /// always does).
    pub uses_escape: bool,
}

impl WindowSpec {
    /// 600 x 400 (width x height), no limits.
    pub const DEFAULT: Self = Self::new(600, 400);

    pub const fn new(width: usize, height: usize) -> Self {
        Self {
            size: Size { width, height },
            min: None,
            max: None,
            uses_escape: false,
        }
    }

    pub const fn min(mut self, width: usize, height: usize) -> Self {
        self.min = Some(Size { width, height });
        self
    }

    pub const fn max(mut self, width: usize, height: usize) -> Self {
        self.max = Some(Size { width, height });
        self
    }

    pub const fn uses_escape(mut self) -> Self {
        self.uses_escape = true;
        self
    }
}

impl Default for WindowSpec {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// One node of the semantic tree (ADR-0019: role, name, state).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemanticNode {
    pub role: SemanticRole,
    pub name: String,
    pub focused: bool,
    pub disabled: bool,
    pub bounds: Rect,
}

/// Pointer events as the toolkit uses them, in window pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    Motion,
    Press,
    Release,
    Leave,
}

/// Everything an app needs from its environment to start.
pub struct Environment<'a> {
    /// The user's language tag (`locale.language`).
    pub language: &'a str,
    /// The program's translations: (language tag, `.ftl` source); must
    /// include `en`.
    pub translations: &'a [(&'a str, &'a str)],
    pub keyboard: Layout,
    pub palette: Palette,
    /// Font files (TrueType/OpenType). Empty means the bundled font.
    pub fonts: Vec<Vec<u8>>,
}

/// One app in one window.
pub struct Ui<A: App> {
    app: A,
    translations: Vec<(String, String)>,
    localizer: Localizer,
    keyboard: Keyboard,
    palette: Palette,
    text: paint::TextEngine,
    /// The window's buffer, in physical pixels.
    size: Size,
    /// Output scale in percent (ADR-0033 section 8): layout, hit tests and
    /// semantics are logical, painting is physical.
    scale: u32,
    placed: Vec<Placed<A::Message>>,
    /// Resolved texts of `placed`, same order.
    texts: Vec<String>,
    title: String,
    focus: Option<WidgetKey>,
    /// The button the pointer pressed, until release.
    armed: Option<WidgetKey>,
    closed: bool,
    dirty: bool,
}

impl<A: App> Ui<A> {
    pub fn new(app: A, environment: Environment<'_>, size: Size) -> Result<Self, ParseError> {
        let localizer = Localizer::select(environment.language, environment.translations)?;
        let translations = environment
            .translations
            .iter()
            .map(|(tag, source)| (String::from(*tag), String::from(*source)))
            .collect();
        let mut ui = Self {
            app,
            translations,
            localizer,
            keyboard: Keyboard::new(environment.keyboard),
            palette: environment.palette,
            text: paint::TextEngine::new(environment.fonts),
            size,
            scale: 100,
            placed: Vec::new(),
            texts: Vec::new(),
            title: String::new(),
            focus: None,
            armed: None,
            closed: false,
            dirty: true,
        };
        ui.rebuild();
        Ok(ui)
    }

    pub fn app(&self) -> &A {
        &self.app
    }

    /// The window title in the current language.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The language the window shows (the user's, or English).
    pub fn language(&self) -> &str {
        self.localizer.language()
    }

    /// The app asked to close its window.
    pub fn closed(&self) -> bool {
        self.closed
    }

    /// Something changed since the last paint.
    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// The output scale in percent from the compositor's `Configure`
    /// (100-400; other values are ignored).
    pub fn set_scale(&mut self, scale: u32) {
        if (100..=400).contains(&scale) && scale != self.scale {
            self.scale = scale;
            self.rebuild();
        }
    }

    pub fn scale(&self) -> u32 {
        self.scale
    }

    /// The window in logical pixels.
    fn logical(&self) -> Rect {
        let length = |physical: usize| (physical as u64 * 100 / u64::from(self.scale)) as u32;
        Rect {
            x: 0,
            y: 0,
            width: length(self.size.width),
            height: length(self.size.height),
        }
    }

    pub fn resize(&mut self, size: Size) {
        if size != self.size {
            self.size = size;
            self.rebuild();
        }
    }

    /// The user picked another language: every text follows at once.
    pub fn set_language(&mut self, language: &str) -> Result<(), ParseError> {
        let files: Vec<(&str, &str)> = self
            .translations
            .iter()
            .map(|(tag, source)| (tag.as_str(), source.as_str()))
            .collect();
        self.localizer = Localizer::select(language, &files)?;
        self.rebuild();
        Ok(())
    }

    pub fn set_palette(&mut self, palette: Palette) {
        if palette != self.palette {
            self.palette = palette;
            self.dirty = true;
        }
    }

    pub fn set_keyboard(&mut self, layout: Layout) {
        self.keyboard.set_layout(layout);
    }

    fn rebuild(&mut self) {
        let area = self.logical();
        self.placed = layout::place(self.app.view(), area);
        self.texts = self
            .placed
            .iter()
            .map(|p| p.text.resolve(&self.localizer))
            .collect();
        self.title = self.app.title().resolve(&self.localizer);
        // Focus and an armed press survive only if their widget still
        // exists and can still take them.
        let alive = |key: &Option<WidgetKey>| {
            key.as_ref()
                .is_some_and(|k| self.placed.iter().any(|p| p.key == *k && p.focusable()))
        };
        if !alive(&self.focus) {
            self.focus = None;
        }
        if !alive(&self.armed) {
            self.armed = None;
        }
        self.dirty = true;
    }

    fn send(&mut self, message: A::Message) {
        if self.app.update(message) == Task::Close {
            self.closed = true;
        }
        self.rebuild();
    }

    fn message_of(&self, key: &WidgetKey) -> Option<A::Message> {
        self.placed
            .iter()
            .find(|p| p.key == *key)
            .and_then(|p| match &p.widget {
                Widget::Button { on_press } => on_press.clone(),
                Widget::Label { .. } => None,
            })
    }

    fn move_focus(&mut self, backwards: bool) {
        let order: Vec<&WidgetKey> = self
            .placed
            .iter()
            .filter(|p| p.focusable())
            .map(|p| &p.key)
            .collect();
        if order.is_empty() {
            return;
        }
        let current = self
            .focus
            .as_ref()
            .and_then(|f| order.iter().position(|k| *k == f));
        let next = match (current, backwards) {
            (None, false) => 0,
            (None, true) => order.len() - 1,
            (Some(i), false) => (i + 1) % order.len(),
            (Some(i), true) => (i + order.len() - 1) % order.len(),
        };
        self.focus = Some(order[next].clone());
        self.dirty = true;
    }

    /// A scancode from the window's input queue (code 0 is the reset).
    pub fn key(&mut self, code: u16, pressed: bool) {
        let Some(event) = self.keyboard.key(code, pressed) else {
            self.armed = None;
            return;
        };
        if !event.pressed {
            return;
        }
        let plain = !event.modifiers.contains(Modifiers::CONTROL)
            && !event.modifiers.contains(Modifiers::ALT);
        match event.key {
            Key::Named(Named::Tab) if plain => {
                self.move_focus(event.modifiers.contains(Modifiers::SHIFT));
                return;
            }
            Key::Named(Named::Enter) | Key::Character(' ')
                if plain && event.location != toren_keymap::Location::Keypad =>
            {
                if let Some(message) = self.focus.clone().and_then(|f| self.message_of(&f)) {
                    self.send(message);
                    return;
                }
            }
            _ => {}
        }
        if let Some(message) = self.app.key(&event) {
            self.send(message);
        }
    }

    /// A pointer event at buffer pixel (x, y); left button only for now.
    pub fn pointer(&mut self, x: i32, y: i32, event: Pointer) {
        let logical = |physical: i32| (i64::from(physical) * 100 / i64::from(self.scale)) as i32;
        let (x, y) = (logical(x), logical(y));
        let hit = || {
            self.placed
                .iter()
                .find(|p| p.focusable() && p.rect.contains(x, y))
                .map(|p| p.key.clone())
        };
        match event {
            Pointer::Press => {
                let target = hit();
                if target.is_some() {
                    self.focus = target.clone();
                }
                self.armed = target;
                self.dirty = true;
            }
            Pointer::Release => {
                let armed = self.armed.take();
                self.dirty = true;
                // A click: press and release on the same button.
                if let Some(key) = armed.filter(|k| hit().as_ref() == Some(k))
                    && let Some(message) = self.message_of(&key)
                {
                    self.send(message);
                }
            }
            Pointer::Leave => {
                if self.armed.take().is_some() {
                    self.dirty = true;
                }
            }
            Pointer::Motion => {}
        }
    }

    /// Paint the whole window into `pixels` (premultiplied RGBA, row-major,
    /// `size` from the last resize).
    pub fn paint(&mut self, pixels: &mut [[u8; 4]]) {
        let mut canvas = paint::Canvas::new(pixels, self.size);
        canvas.fill(
            Rect {
                x: 0,
                y: 0,
                width: self.size.width as u32,
                height: self.size.height as u32,
            },
            self.palette.background,
        );
        for (placed, text) in self.placed.iter().zip(&self.texts) {
            let focused = self.focus.as_ref() == Some(&placed.key);
            let pressed = self.armed.as_ref() == Some(&placed.key);
            paint::widget(
                self.scale,
                &mut canvas,
                &mut self.text,
                &self.palette,
                placed,
                text,
                focused,
                pressed,
            );
        }
        self.dirty = false;
    }

    /// The semantic tree: the window, then every widget in reading order.
    pub fn semantics(&self) -> Vec<SemanticNode> {
        let window = SemanticNode {
            role: SemanticRole::Window,
            name: self.title.clone(),
            focused: false,
            disabled: false,
            bounds: self.logical(),
        };
        core::iter::once(window)
            .chain(self.placed.iter().zip(&self.texts).map(|(p, text)| {
                let (role, disabled) = match &p.widget {
                    Widget::Label { role } => (*role, false),
                    Widget::Button { on_press } => (SemanticRole::Button, on_press.is_none()),
                };
                SemanticNode {
                    role,
                    name: text.clone(),
                    focused: self.focus.as_ref() == Some(&p.key),
                    disabled,
                    bounds: p.rect,
                }
            }))
            .collect()
    }
}
