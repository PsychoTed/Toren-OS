// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app-facing toolkit (ADR-0033): an app is state, messages and a view.
//!
//! [`Ui`] runs one app in one window independently of any backend: feed it
//! keys, pointer events, the time, a size, a language and a palette; it
//! calls the app's `update`, rebuilds the view, paints into a pixel buffer
//! and keeps the semantic tree. The headless tests and the Toren backend
//! (`apps/toren-app`) drive it the same way.
//!
//! # A whole app
//!
//! This example is compiled and run by `cargo test` (it is the checked
//! version of the sketch in ADR-0033 section 1):
//!
//! ```
//! use core::time::Duration;
//! use toren_gui::Size;
//! use toren_gui::app::{
//!     App, Element, Environment, Layout, MsgId, Palette, Pointer, Button, Task, Text, Timer,
//!     Ui, WindowSpec, button, column, label, scancode, stopwatch,
//! };
//!
//! // Normally generated from i18n/en.ftl by the app's build script
//! // (`toren_i18n::ids_rs`, see apps/calculator/build.rs).
//! const TITLE: MsgId = MsgId("title");
//! const TAPS: MsgId = MsgId("taps");
//! const TAP: MsgId = MsgId("tap");
//! const EN: &str = "title = Tapper\ntap = Tap\ntaps = { $n } taps in { $s } s\n";
//!
//! #[derive(Default)]
//! struct Tapper { taps: i64, seconds: u64 }
//!
//! #[derive(Clone, Debug)]
//! enum Msg { Tap, Untap, Elapsed(Duration) }
//!
//! impl App for Tapper {
//!     type Message = Msg;
//!
//!     fn title(&self) -> Text { Text::id(TITLE) }
//!
//!     fn update(&mut self, message: Msg) -> Task {
//!         match message {
//!             Msg::Tap => self.taps += 1,
//!             Msg::Untap => self.taps -= 1,
//!             Msg::Elapsed(time) => self.seconds = time.as_secs(),
//!         }
//!         Task::None
//!     }
//!
//!     fn view(&self) -> Element<Msg> {
//!         column(vec![
//!             label(Text::id(TAPS).with("n", self.taps).with("s", self.seconds as i64)).status(),
//!             // Primary click (or Enter/Space) taps, secondary click
//!             // (or the Menu key/Shift+F10) takes one back.
//!             button(Text::id(TAP)).on_press(Msg::Tap).on_secondary_press(Msg::Untap).fill(),
//!         ])
//!     }
//!
//!     // The clock runs from the first tap.
//!     fn timers(&self) -> Vec<Timer<Msg>> {
//!         if self.taps > 0 {
//!             vec![stopwatch("clock", Duration::from_secs(1), Msg::Elapsed)]
//!         } else {
//!             Vec::new()
//!         }
//!     }
//!
//!     // Logical pixels, width x height (ADR-0033 section 8).
//!     fn window(&self) -> WindowSpec { WindowSpec::new(240, 160).min(160, 120) }
//! }
//!
//! // Headless, as a test drives it. In Toren, `toren_app::run(start,
//! // "tapper", Tapper::default(), &TRANSLATIONS)` does all of this.
//! let environment = Environment {
//!     language: "en",
//!     translations: &[("en", EN)],
//!     keyboard: Layout::Us,
//!     palette: Palette::NIGHT,
//!     fonts: Vec::new(),
//! };
//! // A 125 % output: the buffer is 300 x 200 for 240 x 160 logical pixels.
//! let mut ui = Ui::new(Tapper::default(), environment, Size { width: 300, height: 200 }).unwrap();
//! ui.set_scale(125);
//! ui.tick(Duration::from_secs(7)); // the backend's monotonic clock
//!
//! // Bounds are logical; the pointer takes buffer pixels.
//! let tap = ui.semantics()[2].bounds;
//! let (x, y) = tap.center();
//! let (x, y) = ui.to_buffer(x, y);
//! ui.pointer(x, y, Pointer::Press(Button::Primary));
//! ui.pointer(x, y, Pointer::Release(Button::Primary));
//! ui.tick(Duration::from_secs(9));
//! assert_eq!(ui.semantics()[1].name, "1 taps in 2 s");
//!
//! // Keyboard: Tab focuses the button, Enter presses it.
//! for code in [scancode::TAB, scancode::ENTER] {
//!     ui.key(code, true);
//!     ui.key(code, false);
//! }
//! assert_eq!(ui.app().taps, 2);
//! ```
//!
//! # Units
//!
//! Sizes in [`WindowSpec`], layout, [`Rect`] and [`SemanticNode::bounds`]
//! are **logical pixels**. The window buffer and [`Ui::pointer`] are
//! physical: at scale `s` percent, physical = logical × s / 100 (see
//! [`Ui::to_buffer`] for the rounding). Times are [`Duration`]s on the
//! backend's monotonic clock (in Toren, `clock_get`: nanoseconds since boot).

mod layout;
mod paint;
mod text;
mod theme;
mod timer;
mod view;

pub use layout::{Rect, WidgetKey};
pub use text::{Arg, Text};
pub use theme::{Palette, Role};
pub use toren_i18n::MsgId;
pub mod scancode;
pub use timer::{MIN_PERIOD, Timer, after, every, stopwatch};
pub use toren_keymap::{Key, KeyEvent, Layout, Modifiers, Named};
pub use view::{Align, Element, Length, SemanticRole, TextSize, button, column, grid, label, row};

use crate::Size;
use alloc::string::String;
use alloc::vec::Vec;
use core::time::Duration;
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
    /// Move keyboard focus to the element with this [`Element::id`] once
    /// the new view is built (for example back to a game board after a
    /// click on a toolbar button). Nothing changes if no element in the
    /// new view has that id or it cannot take focus (a label, a button
    /// without messages).
    Focus(&'static str),
    /// Take keyboard focus away from every widget: from now on every key
    /// goes to [`App::key`] until Tab or a click focuses a widget again.
    Unfocus,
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
    ///
    /// # Where a key goes
    ///
    /// 1. Tab and Shift+Tab (without Ctrl or Alt) always move focus.
    /// 2. If a widget has focus and uses the key, it takes it: Enter and
    ///    Space press a focused button, the Menu key and Shift+F10 are its
    ///    secondary click.
    /// 3. Every other key comes here, whether or not a widget has focus.
    ///
    /// A widget gets focus from Tab, Shift+Tab or a click, and keeps it
    /// across views while its identity stays (its path in the tree, or its
    /// [`Element::id`]). So after a click on a button, Enter presses that
    /// button again instead of reaching this method. An app that wants
    /// Enter or Space for itself after a click (a game's board) returns
    /// [`Task::Focus`] or [`Task::Unfocus`] from `update`.
    fn key(&self, _event: &KeyEvent) -> Option<Self::Message> {
        None
    }

    /// The timers the current state needs (a game clock, a delayed
    /// message), built with [`every`], [`stopwatch`] or [`after`]. The
    /// toolkit asks again after every `update`: a timer runs while it is in
    /// the list and stops when it is left out, so cancelling one is a state
    /// change. The default is none.
    ///
    /// ```
    /// # use core::time::Duration;
    /// # use toren_gui::app::{App, Element, Task, Text, Timer, label, stopwatch};
    /// # struct Game { playing: bool, seconds: u64 }
    /// #[derive(Clone)]
    /// enum Msg { Elapsed(Duration) }
    /// # impl App for Game {
    /// # type Message = Msg;
    /// # fn title(&self) -> Text { Text::data("Game") } // i18n: data (example)
    /// fn update(&mut self, message: Msg) -> Task {
    ///     match message {
    ///         Msg::Elapsed(time) => self.seconds = time.as_secs(),
    ///     }
    ///     Task::None
    /// }
    /// # fn view(&self) -> Element<Msg> { label(Text::data("")) } // i18n: data (example)
    ///
    /// fn timers(&self) -> Vec<Timer<Msg>> {
    ///     if self.playing {
    ///         // Starts when play starts, stops when it ends.
    ///         vec![stopwatch("clock", Duration::from_secs(1), Msg::Elapsed)]
    ///     } else {
    ///         Vec::new()
    ///     }
    /// }
    /// # }
    /// ```
    fn timers(&self) -> Vec<Timer<Self::Message>> {
        Vec::new()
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
    /// Where it is, in logical pixels (see [`Rect`]). At a scale other than
    /// 100 % the buffer is larger; use [`Ui::to_buffer`] before passing a
    /// point to [`Ui::pointer`].
    pub bounds: Rect,
}

/// A pointer button. Primary is the left button for most users (the
/// compositor may swap it for left-handed use), secondary the right one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Button {
    Primary,
    Secondary,
    Middle,
}

/// Pointer events as the toolkit uses them, in window pixels. Apps do not
/// see these: a backend feeds them to [`Ui::pointer`], and widgets turn
/// them into messages (`on_press`, `on_secondary_press`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Pointer {
    Motion,
    Press(Button),
    Release(Button),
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
    /// The widget the pointer pressed and with which button, until release.
    armed: Option<(WidgetKey, Button)>,
    timers: timer::Timers<A::Message>,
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
            timers: timer::Timers::new(),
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

    /// A logical point (as in [`SemanticNode::bounds`]) in buffer pixels,
    /// for [`Ui::pointer`]: `physical = ceil(logical * scale / 100)`. The
    /// result maps back to the same logical pixel, so a test that clicks the
    /// [`Rect::center`] of a widget hits that widget at every scale.
    pub fn to_buffer(&self, x: i32, y: i32) -> (i32, i32) {
        let scale = i64::from(self.scale);
        let physical = |logical: i32| (i64::from(logical) * scale + 99).div_euclid(100) as i32;
        (physical(x), physical(y))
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
        if !alive(&self.armed.as_ref().map(|(key, _)| key.clone())) {
            self.armed = None;
        }
        self.timers.sync(self.app.timers());
        self.dirty = true;
    }

    fn send(&mut self, message: A::Message) {
        let task = self.app.update(message);
        self.rebuild();
        match task {
            Task::Close => self.closed = true,
            Task::Focus(id) => {
                let key = WidgetKey::Id(id);
                if self.placed.iter().any(|p| p.key == key && p.focusable()) {
                    self.focus = Some(key);
                    self.armed = None;
                }
            }
            Task::Unfocus => {
                self.focus = None;
                self.armed = None;
            }
            Task::None => {}
        }
    }

    /// The identity of the widget that has keyboard focus, if any.
    pub fn focused(&self) -> Option<&WidgetKey> {
        self.focus.as_ref()
    }

    fn message_of(&self, key: &WidgetKey, button: Button) -> Option<A::Message> {
        self.placed
            .iter()
            .find(|p| p.key == *key)
            .and_then(|p| match (&p.widget, button) {
                (Widget::Button { on_press, .. }, Button::Primary) => on_press.clone(),
                (Widget::Button { on_secondary, .. }, Button::Secondary) => on_secondary.clone(),
                _ => None,
            })
    }

    /// Tell the toolkit the time on a monotonic clock (any origin, never
    /// going back) and deliver the timers that are due. A backend calls it
    /// on every pass of its loop and sleeps no longer than [`next_timer`].
    ///
    /// [`next_timer`]: Self::next_timer
    pub fn tick(&mut self, now: Duration) {
        self.timers.set_time(now);
        // Each timer fires at most once per tick; a message may change
        // which timers exist, so they are looked up again every time.
        for _ in 0..self.timers.count() {
            let Some(message) = self.timers.take_due() else {
                break;
            };
            self.send(message);
        }
    }

    /// When the next timer is due, on the clock given to [`tick`]; `None`
    /// when the app has no timer running.
    ///
    /// [`tick`]: Self::tick
    pub fn next_timer(&self) -> Option<Duration> {
        self.timers.next()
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

    /// A key from the window's input queue: a PC set-1 make code, with
    /// `0x100` added for keys sent after an `0xE0` prefix (the arrows,
    /// Insert, Delete, Home, End, the Menu key, right Ctrl and Alt). Code 0
    /// is the reset: every key counts as released. [`scancode`] names the
    /// common ones for tests:
    ///
    /// ```
    /// # use toren_gui::app::scancode;
    /// assert_eq!(scancode::ARROW_RIGHT, 0x14d); // 0xE0 0x4D
    /// assert_eq!(scancode::SPACE, 0x39); // arrives as Key::Character(' ')
    /// ```
    ///
    /// A key the focused widget does not use goes to [`App::key`]: Tab and
    /// Shift+Tab move focus; Enter and Space press the focused button; the
    /// Menu key and Shift+F10 are its secondary click.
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
        let shift = event.modifiers.contains(Modifiers::SHIFT);
        match event.key {
            Key::Named(Named::Tab) if plain => {
                self.move_focus(shift);
                return;
            }
            Key::Named(Named::Enter) | Key::Character(' ')
                if plain && event.location != toren_keymap::Location::Keypad =>
            {
                if let Some(message) = self
                    .focus
                    .clone()
                    .and_then(|f| self.message_of(&f, Button::Primary))
                {
                    self.send(message);
                    return;
                }
            }
            // The keyboard's secondary click: the Menu key or Shift+F10.
            Key::Named(Named::ContextMenu) | Key::Named(Named::F(10))
                if plain && shift == (event.key == Key::Named(Named::F(10))) =>
            {
                if let Some(message) = self
                    .focus
                    .clone()
                    .and_then(|f| self.message_of(&f, Button::Secondary))
                {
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

    /// A pointer event at buffer pixel (x, y): physical pixels, unlike
    /// layout and semantics (see [`Ui::to_buffer`]). A click is a press and a
    /// release of the same button on the same widget: the primary button
    /// sends the widget's `on_press` message, the secondary button its
    /// `on_secondary_press` message. Other buttons pressed during a click
    /// are ignored.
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
            Pointer::Press(Button::Middle) | Pointer::Release(Button::Middle) => {}
            Pointer::Press(button) => {
                if self.armed.is_some() {
                    return;
                }
                let target = hit().filter(|key| self.message_of(key, button).is_some());
                if target.is_some() {
                    self.focus = target.clone();
                    self.dirty = true;
                }
                self.armed = target.map(|key| (key, button));
            }
            Pointer::Release(button) => {
                if self.armed.as_ref().is_none_or(|(_, b)| *b != button) {
                    return;
                }
                let armed = self.armed.take().map(|(key, _)| key);
                self.dirty = true;
                // A click: press and release on the same widget.
                if let Some(key) = armed.filter(|k| hit().as_ref() == Some(k))
                    && let Some(message) = self.message_of(&key, button)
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
            let pressed = self
                .armed
                .as_ref()
                .is_some_and(|(key, _)| *key == placed.key);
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
                    Widget::Button { .. } => (SemanticRole::Button, !p.focusable()),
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
