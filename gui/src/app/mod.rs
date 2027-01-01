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
//!     fn view(&self) -> Element<'_, Msg> {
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
//! # What exists
//!
//! The toolkit is built in slices (ADR-0033 section 2 has the plan). Today:
//!
//! - layout: [`column()`], [`row()`], [`grid()`]; [`Length`], padding, spacing,
//!   [`Align`];
//! - widgets: [`label`] (with [`TextSize`], a colour [`Role`], `.status()`),
//!   [`button`] (primary and secondary press), [`checkbox`], [`canvas`] (an app-drawn area
//!   with [`region`]s for keyboard and screen reader; images are drawn
//!   inside a canvas with [`Image`]), [`list`](list()) (any number of
//!   rows, built as they come into view; wheel, scroll bar and keys);
//! - input: keys through widgets and [`App::key`], pointer through widgets
//!   and [`Canvas::on_pointer`], [`App::timers`], focus with [`Task::Focus`];
//! - files the user picks: [`Task::OpenFile`], [`Task::SaveFile`],
//!   [`App::file_picked`]; the whole home for the file manager,
//!   [`Task::OpenHome`], and the system to look at, [`Task::OpenSystem`];
//! - the semantic tree ([`Ui::semantics`]), Fluent texts ([`Text`]), theme
//!   roles ([`Palette`]), logical pixels and output scale.
//!
//! - popup menus: [`Element::popup`] on a button, [`Element::context_menu`] and
//!   [`List::row_menu`] for a secondary click ([`menu`](menu()));
//!
//! Not yet: text input, scrolling anything but a list, tabs, submenus.
//!
//! # Units
//!
//! Sizes in [`WindowSpec`], layout, [`Rect`] and [`SemanticNode::bounds`]
//! are **logical pixels**. The window buffer and [`Ui::pointer`] are
//! physical: at scale `s` percent, physical = logical × s / 100 (see
//! [`Ui::to_buffer`] for the rounding). Times are [`Duration`]s on the
//! backend's monotonic clock (in Toren, `clock_get`: nanoseconds since boot).

mod canvas;
mod files;
mod header;
mod layout;
mod list;
mod menu;
mod paint;
mod scene;
mod stretch;
mod text;
mod theme;
mod timer;
mod view;

pub use canvas::{
    Canvas, CanvasPointer, Fit, Image, Paint, Path, Region, TextStyle, canvas, path, region,
};
pub use files::{
    EntryKind, FileAccess, FileError, FileFilter, Home, HomeAccess, HomeEntry, OpenFile, PickError,
    PickedFile, SaveFile, SystemLock, SystemSaved, TrashEntry, WantedPick, visible,
};
pub use header::{HEADER_HEIGHT, Header, WindowCommand};
pub use layout::{Rect, WidgetKey};
pub use list::{List, SCROLL_BAR, list};
pub use menu::{Menu, MenuItem, menu, menu_item, menu_separator};
pub use text::{Arg, Text};
pub use theme::{Palette, Role};
pub use toren_i18n::MsgId;
pub mod scancode;
pub use timer::{MIN_PERIOD, Timer, after, every, stopwatch};
pub use toren_keymap::{Key, KeyEvent, Layout, Modifiers, Named};
pub use view::{
    Align, Element, Length, SemanticRole, TextSize, button, checkbox, column, divider, grid, label,
    row,
};

use crate::{Size, WindowState};
use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;
use core::time::Duration;
use header::WindowButton;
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
    /// Focus a region of a canvas: the canvas with this [`Element::id`],
    /// the region with this id (see [`region`]). Nothing changes if either
    /// does not exist in the new view.
    FocusRegion(&'static str, u32),
    /// Scroll the [`list`](list()) with this [`Element::id`] so that this
    /// row is at the top, or as near to it as the list's end allows. An app
    /// that shows other content in a list (another folder) goes to row 0.
    /// Nothing changes if there is no such list.
    ScrollTo(&'static str, usize),
    /// Ask the user for an existing file in the system's file dialog. The
    /// answer comes to [`App::file_picked`]. Return it straight from the
    /// click or key that asked for it: the system refuses a dialog without
    /// one in the last second. While a pick is open another is ignored.
    OpenFile(OpenFile),
    /// Ask the user where to save, like [`Task::OpenFile`]. A new file
    /// exists, empty, when the answer comes: write it with
    /// [`PickedFile::replace`].
    SaveFile(SaveFile),
    /// Open the user's whole home folder, without a dialog. Only for the
    /// file manager (the manifest grant `home`, ADR-0045); any other app
    /// gets [`PickError::NotAllowed`]. The answer comes to
    /// [`App::home_opened`]. Ignored while a pick is open.
    OpenHome,
    /// Open everything that programs may see, from the root folder, only to
    /// look at. For the file manager alone, as [`Task::OpenHome`]. The answer
    /// comes to [`App::system_opened`]. Ignored while a pick is open.
    OpenSystem,
    /// Open the file at this path below the home, or with a `/` in front from
    /// the root folder, in the app for its type, which gets that one file, read only. Only for the file manager, as
    /// [`Task::OpenHome`], and straight from the click or key, as
    /// [`Task::OpenFile`]. The answer comes to [`App::opened_in_app`].
    /// Ignored while a pick is open.
    OpenInApp(String),
    /// Start the program in the file at this path, locked in: with no network
    /// and none of the user's files. The system asks the user first, and says
    /// itself how it went. Otherwise as [`Task::OpenInApp`], also the answer.
    StartFile(String),
    /// Open the file at this path in an app that the user chooses, which the system asks for and remembers for files of that
    /// type. Otherwise as [`Task::OpenInApp`], also the answer.
    OpenWith(String),
    /// Open another window of the file manager at the folder with this path below the home. Otherwise as [`Task::OpenInApp`],
    /// also the answer.
    ShowFolder(String),
    /// Start the program with this id, which a shortcut has. The system says itself if there is none. Otherwise as
    /// [`Task::OpenInApp`], also the answer.
    StartProgram(String),
    /// Have the user choose a program for a new shortcut, which comes to [`App::shortcut`] of the desktop. Otherwise as
    /// [`Task::OpenInApp`], also the answer.
    ChooseProgram,
    /// Open the system's window with what every app may do. Only for the Settings app, after a press. The answer is as for
    /// [`Task::OpenInApp`].
    ShowRights,
}

/// An application.
pub trait App {
    type Message: Clone;

    /// The window title.
    fn title(&self) -> Text;

    /// The only place the app's state changes.
    fn update(&mut self, message: Self::Message) -> Task;

    /// The widgets for the current state.
    fn view(&self) -> Element<'_, Self::Message>;

    /// The title bar, for an app that puts something in it (ADR-0070). Asked
    /// when the window opens, and then together with [`App::view`], which
    /// gets the rest of the window. The default is none: the window has the
    /// desktop's title bar.
    ///
    /// ```
    /// # use toren_gui::app::{App, Element, Header, Length, Task, Text, button, label};
    /// # struct Notes;
    /// #[derive(Clone)]
    /// enum Msg { New }
    /// # impl App for Notes {
    /// # type Message = Msg;
    /// # fn title(&self) -> Text { Text::data("Notes") } // i18n: data (example)
    /// # fn update(&mut self, _: Msg) -> Task { Task::None }
    /// # fn view(&self) -> Element<'_, Msg> { label(Text::data("")) } // i18n: data (example)
    /// fn header(&self) -> Option<Header<'_, Msg>> {
    ///     let new = button(Text::data("+")).on_press(Msg::New); // i18n: data (example)
    ///     Some(Header::new().start(vec![new.length(Length::Fixed(34))]))
    /// }
    /// # }
    /// ```
    fn header(&self) -> Option<Header<'_, Self::Message>> {
        None
    }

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
    ///
    /// Only presses come here (`pressed` is always true). A key held
    /// down repeats as more presses, about every 90 ms after half a
    /// second. An app that needs to know when a key goes up (a game's
    /// held arrow) also implements [`App::key_release`].
    fn key(&self, _event: &KeyEvent) -> Option<Self::Message> {
        None
    }

    /// A key went up whose press came to [`App::key`]. The default does
    /// nothing, so apps that only react to presses never see releases.
    ///
    /// Every press that reached [`App::key`] gets exactly one release
    /// here (`pressed` false, no `text`), even if a widget took focus
    /// meanwhile; repeats do not add releases. A key whose press a widget
    /// or the toolkit used (Tab, Enter on a focused button) has no release
    /// here. When the window loses focus, or its input is reset (a full
    /// queue, a compositor restart), the toolkit sends the releases itself,
    /// so a held key never sticks.
    ///
    /// ```
    /// # use toren_gui::app::{App, Element, Key, KeyEvent, Named, Task, Text, label};
    /// # struct Game { left: bool }
    /// #[derive(Clone)]
    /// enum Msg { Left(bool) }
    /// # impl App for Game {
    /// # type Message = Msg;
    /// # fn title(&self) -> Text { Text::data("Game") } // i18n: data (example)
    /// # fn update(&mut self, Msg::Left(down): Msg) -> Task { self.left = down; Task::None }
    /// # fn view(&self) -> Element<'_, Msg> { label(Text::data("")) } // i18n: data (example)
    /// // Held from the press until the release; repeats change nothing.
    /// fn key(&self, event: &KeyEvent) -> Option<Msg> {
    ///     (event.key == Key::Named(Named::ArrowLeft)).then_some(Msg::Left(true))
    /// }
    ///
    /// fn key_release(&self, event: &KeyEvent) -> Option<Msg> {
    ///     (event.key == Key::Named(Named::ArrowLeft)).then_some(Msg::Left(false))
    /// }
    /// # }
    /// ```
    fn key_release(&self, _event: &KeyEvent) -> Option<Self::Message> {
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
    /// # fn view(&self) -> Element<'_, Msg> { label(Text::data("")) } // i18n: data (example)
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

    /// The window is the desktop itself, with room for this many logical pixels: it lies below all others,
    /// has no frame, and shows the background where the app draws nothing. Only the system chooses the app
    /// for that. Called before the first view that is shown, and when the room changes. The default does
    /// nothing.
    fn desktop(&self, _size: Size) -> Option<Self::Message> {
        None
    }

    /// The window gained or lost keyboard focus, or was minimized or
    /// restored. A game pauses here; an editor may save. The default does
    /// nothing.
    ///
    /// Before this is called for a focus loss, every key the app still
    /// holds gets its release in [`App::key_release`], so nothing stays "held"
    /// while another window has the keyboard. A minimized window is never
    /// focused. Timers keep running in every state: an app that should
    /// rest stops listing them in [`App::timers`].
    ///
    /// ```
    /// # use toren_gui::app::{Activity, App, Element, Task, Text, label};
    /// # struct Game { paused: bool }
    /// #[derive(Clone)]
    /// enum Msg { Pause }
    /// # impl App for Game {
    /// # type Message = Msg;
    /// # fn title(&self) -> Text { Text::data("Game") } // i18n: data (example)
    /// # fn update(&mut self, _: Msg) -> Task { self.paused = true; Task::None }
    /// # fn view(&self) -> Element<'_, Msg> { label(Text::data("")) } // i18n: data (example)
    /// fn activity(&self, activity: Activity) -> Option<Msg> {
    ///     // Pause when the player looks away; resuming is their choice.
    ///     (!activity.focused).then_some(Msg::Pause)
    /// }
    /// # }
    /// ```
    fn activity(&self, _activity: Activity) -> Option<Self::Message> {
        None
    }

    /// The user opened the app for this one of its pages in the Apps menu, such as
    /// `appearance` in Settings. Called at most once, soon after the window opens. The default does
    /// nothing.
    fn page_opened(&self, _page: &str) -> Option<Self::Message> {
        None
    }

    /// The colours of the user's theme: once when the window opens, and again when they change. Only
    /// for an app that says which theme is in use; all others name a [`Role`]. The default does
    /// nothing.
    fn palette(&self, _palette: &Palette) -> Option<Self::Message> {
        None
    }

    /// How many pixels the screen has, whatever `display.resolution` draws in. Called once, soon after
    /// the window opens. The default does nothing.
    fn screen(&self, _width: u32, _height: u32) -> Option<Self::Message> {
        None
    }

    /// The app's private data folder became usable (`true`), or will not
    /// be this session (`false`: no disk, a locked disk, no file service).
    /// Called once, soon after the window opens. On Toren the folder is
    /// `toren_app::data` (`read`/`write` small files by name); an app that
    /// keeps a high score or a draft loads it here. Before this call the
    /// folder is not ready yet; after `false`, keep the state in memory.
    ///
    /// ```
    /// # use toren_gui::app::{App, Element, Task, Text, label};
    /// # struct Game { best: u32 }
    /// #[derive(Clone)]
    /// enum Msg { Load }
    /// # impl App for Game {
    /// # type Message = Msg;
    /// # fn title(&self) -> Text { Text::data("Game") } // i18n: data (example)
    /// # fn update(&mut self, _: Msg) -> Task { Task::None }
    /// # fn view(&self) -> Element<'_, Msg> { label(Text::data("")) } // i18n: data (example)
    /// fn data_ready(&self, available: bool) -> Option<Msg> {
    ///     // In `update`, Msg::Load reads the file (first launch: none yet).
    ///     available.then_some(Msg::Load)
    /// }
    /// # }
    /// ```
    fn data_ready(&self, _available: bool) -> Option<Self::Message> {
        None
    }

    /// The answer to [`Task::OpenFile`] or [`Task::SaveFile`], once per
    /// pick: the file the user chose, or why there is none. The manifest
    /// needs the grant `files` (`files-rw` to change an opened file).
    ///
    /// ```
    /// # use toren_gui::app::{App, Element, PickError, PickedFile, SaveFile, Task, Text, label};
    /// # struct Notes { text: String }
    /// #[derive(Clone)]
    /// enum Msg { Save, Picked(Result<PickedFile, PickError>) }
    /// # impl App for Notes {
    /// # type Message = Msg;
    /// # fn title(&self) -> Text { Text::data("Notes") } // i18n: data (example)
    /// # fn view(&self) -> Element<'_, Msg> { label(Text::data("")) } // i18n: data (example)
    /// fn update(&mut self, message: Msg) -> Task {
    ///     match message {
    ///         Msg::Save => return Task::SaveFile(SaveFile::new().suggested_name("notes.txt")),
    ///         Msg::Picked(Ok(file)) => {
    ///             if file.replace(self.text.as_bytes()).is_err() { /* tell the user */ }
    ///         }
    ///         Msg::Picked(Err(PickError::Cancelled)) => {}
    ///         Msg::Picked(Err(_)) => { /* tell the user */ }
    ///     }
    ///     Task::None
    /// }
    ///
    /// fn file_picked(&self, result: Result<PickedFile, PickError>) -> Option<Msg> {
    ///     Some(Msg::Picked(result))
    /// }
    /// # }
    /// ```
    fn file_picked(&self, _result: Result<PickedFile, PickError>) -> Option<Self::Message> {
        None
    }

    /// The answer to [`Task::OpenInApp`], once each time: the app for the
    /// file starts, or why not. How it went there, that app shows. Also the
    /// answer to [`Task::StartFile`]: the user is asked, or why not, and to
    /// [`Task::ShowRights`].
    fn opened_in_app(&self, _result: Result<(), PickError>) -> Option<Self::Message> {
        None
    }

    /// The user wants a shortcut to a program on the desktop: the program's name and the bytes of the file to make. Only the
    /// desktop itself gets any.
    fn shortcut(&self, _name: String, _bytes: Vec<u8>) -> Option<Self::Message> {
        None
    }

    /// What the user has copied or cut here, which the system tells the app's other windows: a path as in [`toren_gui_proto::clip`], and
    /// whether it was cut. Only an app with the home may say any.
    fn clip(&self) -> Option<(String, bool)> {
        None
    }

    /// The user has copied or cut something in another window, or there is nothing any more.
    fn clip_changed(&self, _clip: Option<(String, bool)>) -> Option<Self::Message> {
        None
    }

    /// The answer to [`Task::OpenHome`], once each time.
    fn home_opened(&self, _result: Result<Home, PickError>) -> Option<Self::Message> {
        None
    }

    /// The answer to [`Task::OpenSystem`], once each time.
    fn system_opened(&self, _result: Result<Home, PickError>) -> Option<Self::Message> {
        None
    }
}

/// What a window knows about its place on the desktop
/// ([`App::activity`], [`Ui::activity`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Activity {
    /// Keys go to this window.
    pub focused: bool,
    /// The user minimized it: it is not shown and never focused.
    pub minimized: bool,
}

impl Activity {
    /// Until the compositor says otherwise, a window counts as focused and
    /// shown: it gets keys the moment it opens.
    pub const INITIAL: Self = Self {
        focused: true,
        minimized: false,
    };
}

/// The size an app proposes for its view, in logical pixels, without the
/// title bar, whoever draws that. The compositor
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
    /// The current choice among its siblings ([`Region::selected`]).
    pub selected: bool,
    /// A [`checkbox`]'s state; `None` for everything else.
    pub checked: Option<bool>,
    /// A list row's place: its number, counted from 0, and how many rows
    /// the whole list has. For the list itself, its first row in view and
    /// the same total. `None` for everything else.
    pub position: Option<(usize, usize)>,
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

/// Pointer events as the toolkit uses them. A backend feeds them to
/// [`Ui::pointer`] in window pixels; widgets turn them into messages
/// (`on_press`, `on_secondary_press`), and a canvas hands them to its
/// [`Canvas::on_pointer`] in canvas units ([`CanvasPointer`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Pointer {
    Motion,
    Press(Button),
    Release(Button),
    /// The wheel turned this many steps, positive away from the user (up).
    /// It scrolls the [`list`](list()) under the pointer; a canvas gets it
    /// in its [`Canvas::on_pointer`].
    Wheel(i32),
    /// The pointer left the widget or the window (hovering, no button
    /// held on a canvas).
    Leave,
    /// A canvas's capture ended without a release: Esc was pressed, the
    /// pointer left the window, or the input was reset while a button was
    /// held after a press on the canvas. Only a canvas's
    /// [`Canvas::on_pointer`] sees it: undo the drag (put the card back).
    /// No click follows.
    Cancel,
}

/// How far, in logical pixels on either axis, the pointer may move between
/// a press and the release on a canvas and still make a click. Beyond it
/// the gesture is a drag: [`CanvasPointer::dragged`] turns true and the
/// release sends no region click (Windows' default drag rectangle is the
/// same 4 pixels).
pub const DRAG_DISTANCE: u32 = 4;

/// How soon a second press on the same list row must follow the first to
/// make a double click ([`List::on_activate`]).
pub const DOUBLE_CLICK: Duration = Duration::from_millis(500);

/// Everything an app needs from its environment to start.
pub struct Environment<'a> {
    /// The user's language tag (`locale.language`).
    pub language: &'a str,
    /// The program's translations: (language tag, `.ftl` source); must
    /// include `en`.
    pub translations: &'a [(&'a str, &'a str)],
    pub keyboard: Layout,
    pub palette: Palette,
    /// Font files (TrueType/OpenType), read in place. Empty means the bundled font, in a build with the feature
    /// `bundled-font`; without either no text is drawn.
    pub fonts: Vec<Cow<'static, [u8]>>,
}

/// The app's file dialog: one at a time.
enum Pick {
    None,
    /// Asked for; the backend has not seen it yet.
    Wanted(WantedPick),
    /// The backend has it and owes the app an answer.
    Open {
        home: bool,
        system: bool,
        in_app: bool,
    },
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
    /// The focused region of the focused canvas.
    region: Option<u32>,
    /// The region under the pointer when a canvas was armed.
    armed_region: Option<u32>,
    /// Where (buffer pixels) the press that armed a canvas was, the last
    /// pointer position, and whether it has since moved beyond
    /// [`DRAG_DISTANCE`].
    press_at: (i32, i32),
    pointer_at: (i32, i32),
    dragged: bool,
    /// A region that took focus because the focused one vanished; the
    /// canvas's `on_focus` is told once the current message is done.
    refocused: Option<u32>,
    /// The canvas with `on_pointer` the pointer is over, for its `Leave`.
    hover: Option<WidgetKey>,
    /// How far each list is scrolled.
    positions: list::Positions,
    /// The list whose scroll bar is being dragged, and how far below the
    /// handle's top it was taken (logical pixels).
    scrolling: Option<(WidgetKey, i32)>,
    /// The list row pressed last, or the canvas region clicked last, and when: the first half of a double click.
    clicked: Option<(WidgetKey, usize, Duration)>,
    /// The open popup menu.
    menu: Option<menu::Open>,
    /// The key that opened or closed it: its repeats are nobody's until it
    /// is released, or holding Enter would open a menu, choose from it and
    /// press what is behind it.
    menu_code: Option<u16>,
    timers: timer::Timers<A::Message>,
    /// Keys whose press went to [`App::key`] and are still down, with that
    /// press: their release goes there too, and a reset or focus loss
    /// releases them (GUI-116).
    held: Vec<(u16, KeyEvent)>,
    /// What the window last heard about itself ([`App::activity`]).
    activity: Activity,
    /// What the app's other windows know of [`App::clip`].
    clip: Option<(String, bool)>,
    pick: Pick,
    /// The toolkit's own texts, when the window has the app's title bar. An
    /// app that had one when the window opened keeps it: the desktop draws
    /// none, and without it the window could not be moved or closed.
    header: Option<Localizer>,
    state: WindowState,
    /// The window button under the pointer.
    hot: Option<WindowButton>,
    /// When the title bar was pressed: the first half of a double click.
    bar_pressed: Option<Duration>,
    command: Option<WindowCommand>,
    closed: bool,
    dirty: bool,
    /// What the last painted frame shows, and its size.
    shown: Option<(Size, Vec<scene::Piece>)>,
}

impl<A: App> Ui<A> {
    /// A window for `app`. `size` is the buffer in physical pixels, and
    /// the scale starts at 100 %, so at first logical and physical pixels
    /// are the same. At another scale, set it and give the buffer the
    /// physical size: a window of `L` logical pixels at `S` % has a buffer
    /// of `L * S / 100` pixels, which is what the compositor's `Configure`
    /// carries. A test that plays the compositor does the same:
    ///
    /// ```
    /// # use toren_gui::Size;
    /// # use toren_gui::app::*;
    /// # struct Board;
    /// # impl App for Board {
    /// #     type Message = ();
    /// #     fn title(&self) -> Text { Text::data("Board") } // i18n: data (example)
    /// #     fn update(&mut self, (): ()) -> Task { Task::None }
    /// #     fn view(&self) -> Element<'_, ()> { label(Text::data("")) } // i18n: data (example)
    /// fn window(&self) -> WindowSpec {
    ///     WindowSpec::new(480, 440) // logical pixels
    /// }
    /// # }
    /// # let environment = Environment {
    /// #     language: "en", translations: &[("en", "")], keyboard: Layout::Us,
    /// #     palette: Palette::NIGHT, fonts: Vec::new(),
    /// # };
    /// let logical = Board.window().size;
    /// let scale = 125;
    /// let buffer = Size {
    ///     width: logical.width * scale / 100,   // 600
    ///     height: logical.height * scale / 100, // 550
    /// };
    /// let mut ui = Ui::new(Board, environment, buffer).unwrap();
    /// ui.set_scale(scale as u32);
    /// // Layout and semantics are logical: the window is still 480 x 440.
    /// let root = ui.semantics()[0].bounds;
    /// assert!(root.x + root.width <= 480 && root.y + root.height <= 440);
    /// // Pointer input is physical: convert a logical point first.
    /// assert_eq!(ui.to_buffer(480, 440), (600, 550));
    /// ```
    ///
    /// Giving the logical size as the buffer instead (480 x 440 at 125 %)
    /// makes a window of only 384 x 352 logical pixels.
    pub fn new(app: A, environment: Environment<'_>, size: Size) -> Result<Self, ParseError> {
        let localizer = Localizer::select(environment.language, environment.translations)?;
        let translations = environment
            .translations
            .iter()
            .map(|(tag, source)| (String::from(*tag), String::from(*source)))
            .collect();
        let header = match app.header() {
            Some(_) => Some(Localizer::select(environment.language, header::TEXTS)?),
            None => None,
        };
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
            region: None,
            armed_region: None,
            press_at: (0, 0),
            pointer_at: (0, 0),
            dragged: false,
            refocused: None,
            hover: None,
            positions: list::Positions::default(),
            scrolling: None,
            clicked: None,
            menu: None,
            menu_code: None,
            held: Vec::new(),
            activity: Activity::INITIAL,
            timers: timer::Timers::new(),
            pick: Pick::None,
            clip: None,
            header,
            state: WindowState::Normal,
            hot: None,
            bar_pressed: None,
            command: None,
            closed: false,
            dirty: true,
            shown: None,
        };
        ui.rebuild();
        ui.tell_palette();
        Ok(ui)
    }

    pub fn app(&self) -> &A {
        &self.app
    }

    /// The app, once its window is gone (a service that shows one window
    /// after another reads the outcome from it).
    pub fn into_app(self) -> A {
        self.app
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
    /// (100-400; other values are ignored). The buffer keeps its size in
    /// physical pixels, so the logical window shrinks or grows; see
    /// [`Ui::new`] for setting up a window at a scale.
    pub fn set_scale(&mut self, scale: u32) {
        if (100..=400).contains(&scale) && scale != self.scale {
            self.scale = scale;
            self.close_menu();
            self.rebuild();
            self.refocus();
            self.tell_desktop();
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

    /// The buffer changed size, in physical pixels like [`Ui::new`]: the
    /// compositor's `Configure` width and height, as they are.
    pub fn resize(&mut self, size: Size) {
        if size != self.size {
            self.size = size;
            self.close_menu();
            self.rebuild();
            self.refocus();
            self.tell_desktop();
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
        if let Some(texts) = &mut self.header {
            *texts = Localizer::select(language, header::TEXTS)?;
        }
        self.rebuild();
        self.refocus();
        Ok(())
    }

    pub fn set_palette(&mut self, palette: Palette) {
        if palette != self.palette {
            self.palette = palette;
            self.dirty = true;
            if self.header.is_some() {
                self.rebuild();
            }
            self.tell_palette();
        }
    }

    fn tell_palette(&mut self) {
        if let Some(message) = self.app.palette(&self.palette) {
            self.send(message);
        }
    }

    /// Whether the window has the app's own title bar ([`App::header`]): the
    /// backend asks the compositor for a window without one.
    pub fn has_header(&self) -> bool {
        self.header.is_some()
    }

    /// The window's state from the compositor's `Configure`.
    pub fn set_window_state(&mut self, state: WindowState) {
        if state != self.state {
            self.state = state;
            if self.header.is_some() {
                self.rebuild();
            }
            self.tell_desktop();
        }
    }

    /// The window is the desktop, where the background shows.
    pub fn is_desktop(&self) -> bool {
        self.state == WindowState::Desktop
    }

    fn tell_desktop(&mut self) {
        let Rect { width, height, .. } = self.logical();
        let size = Size {
            width: width as usize,
            height: height as usize,
        };
        if self.is_desktop()
            && let Some(message) = self.app.desktop(size)
        {
            self.send(message);
        }
    }

    /// What the user asked for in the title bar, once.
    pub fn take_window_command(&mut self) -> Option<WindowCommand> {
        self.command.take()
    }

    fn press_window_button(&mut self, button: WindowButton) {
        match button {
            WindowButton::Minimize => self.command = Some(WindowCommand::Minimize),
            WindowButton::Maximize => self.toggle_maximized(),
            WindowButton::Close => self.closed = true,
        }
    }

    fn toggle_maximized(&mut self) {
        self.command = Some(match self.state {
            WindowState::Normal => WindowCommand::Maximize,
            _ => WindowCommand::Restore,
        });
    }

    /// A press on the title bar where no widget takes it: it moves the
    /// window, and the second of two maximizes it or puts it back.
    fn press_bar(&mut self) {
        let now = self.timers.now();
        let before = self.bar_pressed.take();
        let double = before
            .zip(now)
            .is_some_and(|(before, now)| now.saturating_sub(before) <= DOUBLE_CLICK);
        if double {
            self.toggle_maximized();
        } else {
            self.bar_pressed = now;
            self.command = Some(WindowCommand::Move);
        }
    }

    pub fn set_keyboard(&mut self, layout: Layout) {
        self.keyboard.set_layout(layout);
    }

    fn rebuild(&mut self) {
        // Where the focused region was, to hand focus to the nearest one
        // if it vanishes.
        let focused_at = self
            .region
            .and_then(|id| self.focused_canvas()?.find(id))
            .map(|r| r.area.center());
        self.title = self.app.title().resolve(&self.localizer);
        let mut area = self.logical();
        let mut bar = None;
        if let Some(texts) = self.header.as_ref().filter(|_| !self.is_desktop()) {
            let look = header::Look {
                palette: &self.palette,
                texts,
                title: &self.title,
                title_width: self.text.width(&self.title, TextSize::Body.metrics(), true),
                focused: self.activity.focused,
                state: self.state,
                hot: self.hot,
            };
            let own = self.app.header().unwrap_or_default();
            bar = Some(header::place(own, area, &look));
            area.y = HEADER_HEIGHT.min(area.height);
            area.height -= area.y;
        }
        self.placed = layout::place(self.app.view(), area, &mut self.positions);
        if let Some((mut before, after)) = bar {
            before.append(&mut self.placed);
            before.extend(after);
            self.placed = before;
        }
        if self.is_desktop() {
            for placed in &mut self.placed {
                placed.clear = true;
            }
        }
        self.texts = self
            .placed
            .iter()
            .map(|p| p.text.resolve(&self.localizer))
            .collect();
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
            self.armed_region = None;
        }
        // A focused region survives only in the focused canvas; if it
        // vanished, the nearest region there takes focus.
        if let Some(id) = self.region
            && self.focused_canvas().is_none_or(|c| c.find(id).is_none())
        {
            self.region = focused_at.and_then(|(x, y)| self.focused_canvas()?.nearest(x, y));
            self.refocused = self.region;
        }
        if !alive(&self.hover) {
            self.hover = None;
        }
        if !alive(&self.scrolling.as_ref().map(|(key, _)| key.clone())) {
            self.scrolling = None;
        }
        self.arrange_menu();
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
                    self.set_focus(Some(key));
                }
            }
            Task::FocusRegion(id, region) => {
                let key = WidgetKey::Id(id);
                let exists = self
                    .placed
                    .iter()
                    .any(|p| p.key == key && p.canvas().is_some_and(|c| c.find(region).is_some()));
                if exists {
                    self.set_focus(Some(key));
                    self.region = Some(region);
                    // The app chose it: no `on_focus` for it.
                    self.refocused = None;
                }
            }
            Task::Unfocus => self.set_focus(None),
            Task::ScrollTo(id, row) => self.scroll(&WidgetKey::Id(id), row),
            Task::OpenFile(open) => self.ask_file(false, open.write, String::new(), open.filter),
            Task::SaveFile(save) => self.ask_file(true, true, save.name, save.filter),
            Task::OpenInApp(name) => self.ask(WantedPick {
                in_app: true,
                name,
                ..WantedPick::NONE
            }),
            Task::StartFile(name) => self.ask(WantedPick {
                start: true,
                name,
                ..WantedPick::NONE
            }),
            Task::OpenWith(name) => self.ask(WantedPick {
                choose: true,
                name,
                ..WantedPick::NONE
            }),
            Task::ShowFolder(name) => self.ask(WantedPick {
                show: true,
                name,
                ..WantedPick::NONE
            }),
            Task::StartProgram(name) => self.ask(WantedPick {
                program: true,
                name,
                ..WantedPick::NONE
            }),
            Task::ChooseProgram => self.ask(WantedPick {
                choose_program: true,
                ..WantedPick::NONE
            }),
            Task::ShowRights => self.ask(WantedPick {
                rights: true,
                ..WantedPick::NONE
            }),
            task @ (Task::OpenHome | Task::OpenSystem) => self.ask(WantedPick {
                home: matches!(task, Task::OpenHome),
                system: matches!(task, Task::OpenSystem),
                ..WantedPick::NONE
            }),
            Task::None => {}
        }
        self.refocus();
    }

    fn ask_file(&mut self, save: bool, write: bool, name: String, filter: Option<FileFilter>) {
        let (label, extensions) = filter.map_or((String::new(), &[][..]), |filter| {
            (filter.label.resolve(&self.localizer), filter.extensions)
        });
        self.ask(WantedPick {
            save,
            write,
            name,
            label,
            extensions,
            ..WantedPick::NONE
        });
    }

    fn ask(&mut self, wanted: WantedPick) {
        if matches!(self.pick, Pick::None) {
            self.pick = Pick::Wanted(wanted);
        }
    }

    /// The pick the app asked for, once: the backend (or a test) shows the
    /// dialog and answers with [`Ui::set_file_picked`], or for the home with
    /// [`Ui::set_home_opened`].
    pub fn take_pick(&mut self) -> Option<WantedPick> {
        match core::mem::replace(&mut self.pick, Pick::None) {
            Pick::Wanted(wanted) => {
                self.pick = Pick::Open {
                    home: wanted.home,
                    system: wanted.system,
                    in_app: wanted.is_order(),
                };
                Some(wanted)
            }
            other => {
                self.pick = other;
                None
            }
        }
    }

    /// The answer to the pick from [`Ui::take_pick`] ([`App::file_picked`]).
    /// Ignored if none is open. An error may also be the home's, so that a
    /// backend can end any pick without knowing which it was.
    pub fn set_file_picked(&mut self, result: Result<PickedFile, PickError>) {
        let Pick::Open {
            home,
            system,
            in_app,
        } = self.pick
        else {
            return;
        };
        let failed =
            |result: Result<PickedFile, PickError>| result.err().unwrap_or(PickError::Failed);
        if home || system {
            return self.set_home_opened(Err(failed(result)));
        }
        if in_app {
            return self.set_opened_in_app(Err(failed(result)));
        }
        // Before the app hears it, so that it may ask again.
        self.pick = Pick::None;
        if let Some(message) = self.app.file_picked(result) {
            self.send(message);
        }
    }

    /// A file the user opened in Files with this app (`opens` in its
    /// manifest): [`App::file_picked`] hears it, though it did not ask.
    pub fn set_file_opened(&mut self, result: Result<PickedFile, PickError>) {
        if let Some(message) = self.app.file_picked(result) {
            self.send(message);
        }
    }

    /// The user wants a shortcut to a program ([`App::shortcut`]).
    pub fn set_shortcut(&mut self, name: String, bytes: Vec<u8>) {
        if let Some(message) = self.app.shortcut(name, bytes) {
            self.send(message);
        }
    }

    /// What the app's other windows are to hear: `Some(None)` if there is nothing any more.
    #[allow(clippy::option_option, reason = "nothing new, and nothing any more")]
    pub fn take_clip(&mut self) -> Option<Option<(String, bool)>> {
        let clip = self.app.clip();
        if clip == self.clip {
            return None;
        }
        self.clip.clone_from(&clip);
        Some(clip)
    }

    /// What another window of the app has ([`App::clip_changed`]).
    pub fn set_clip(&mut self, clip: Option<(String, bool)>) {
        if let Some(message) = self.app.clip_changed(clip) {
            self.send(message);
        }
        // They know it.
        self.clip = self.app.clip();
    }

    /// The answer to [`Task::OpenInApp`] ([`App::opened_in_app`]). Ignored
    /// if the app does not wait for it.
    pub fn set_opened_in_app(&mut self, result: Result<(), PickError>) {
        if !matches!(self.pick, Pick::Open { in_app: true, .. }) {
            return;
        }
        self.pick = Pick::None;
        if let Some(message) = self.app.opened_in_app(result) {
            self.send(message);
        }
    }

    /// The answer to [`Task::OpenHome`] ([`App::home_opened`]) or
    /// [`Task::OpenSystem`] ([`App::system_opened`]), whichever was asked.
    /// Ignored if the app does not wait for one.
    pub fn set_home_opened(&mut self, result: Result<Home, PickError>) {
        let Pick::Open { home, system, .. } = self.pick else {
            return;
        };
        if !home && !system {
            return;
        }
        self.pick = Pick::None;
        let message = match system {
            true => self.app.system_opened(result),
            false => self.app.home_opened(result),
        };
        if let Some(message) = message {
            self.send(message);
        }
    }

    /// Tell the canvas's `on_focus` about a region that took focus because
    /// the focused one vanished (see [`Canvas`]'s "Overlapping regions").
    fn refocus(&mut self) {
        if let Some(id) = self.refocused.take()
            && self.region == Some(id)
        {
            let message = self
                .focused_canvas()
                .and_then(|c| c.on_focus.as_ref())
                .map(|f| f(id));
            if let Some(message) = message {
                self.send(message);
            }
        }
    }

    /// The identity of the widget that has keyboard focus, if any.
    pub fn focused(&self) -> Option<&WidgetKey> {
        self.focus.as_ref()
    }

    /// The focused region of the focused canvas, if any.
    pub fn focused_region(&self) -> Option<u32> {
        self.region
    }

    /// Move focus (a press in progress is cancelled when it moves away).
    fn set_focus(&mut self, key: Option<WidgetKey>) {
        if key != self.focus {
            self.region = None;
            self.refocused = None;
            if self.armed.as_ref().map(|(k, _)| k) != key.as_ref() {
                self.armed = None;
                self.armed_region = None;
            }
        }
        self.focus = key;
        self.dirty = true;
    }

    fn placed(&self, key: &WidgetKey) -> Option<&Placed<A::Message>> {
        self.placed.iter().find(|p| p.key == *key)
    }

    fn focused_canvas(&self) -> Option<&canvas::Canvas<A::Message>> {
        self.focus
            .as_ref()
            .and_then(|key| self.placed(key))
            .and_then(Placed::canvas)
    }

    /// Focus a region of the focused canvas and tell the app.
    fn focus_region(&mut self, id: u32) {
        if self.region == Some(id) {
            return;
        }
        self.region = Some(id);
        self.dirty = true;
        let message = self
            .focused_canvas()
            .and_then(|c| c.on_focus.as_ref())
            .map(|f| f(id));
        if let Some(message) = message {
            self.send(message);
        }
    }

    /// The message of a region of the focused canvas for a button.
    fn region_message(&self, id: u32, button: Button) -> Option<A::Message> {
        self.focused_canvas()
            .and_then(|c| c.find(id))
            .and_then(|r| r.message(button))
            .cloned()
    }

    /// What a region of the focused canvas does on a double click.
    fn activation(&self, id: u32) -> Option<A::Message> {
        let region = self.focused_canvas()?.find(id)?;
        region.on_activate.clone().filter(|_| !region.disabled)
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
    /// A timer starts at the last time given here when it appears in
    /// [`App::timers`]. Before the first `tick` there is no time yet, so a
    /// timer that appears then (at start, or from a key or click) starts at
    /// the first `tick` and fires one period later. A headless test ticks
    /// once at its origin before it acts:
    ///
    /// ```
    /// # use core::time::Duration;
    /// # use toren_gui::Size;
    /// # use toren_gui::app::*;
    /// #[derive(Default)]
    /// struct Clock { shown: Duration }
    /// #[derive(Clone)]
    /// enum Msg { Elapsed(Duration) }
    /// impl App for Clock {
    ///     type Message = Msg;
    ///     fn title(&self) -> Text { Text::data("Clock") } // i18n: data (example)
    ///     fn update(&mut self, Msg::Elapsed(time): Msg) -> Task {
    ///         self.shown = time;
    ///         Task::None
    ///     }
    ///     fn view(&self) -> Element<'_, Msg> { label(Text::data("")) } // i18n: data (example)
    ///     fn timers(&self) -> Vec<Timer<Msg>> {
    ///         vec![stopwatch("clock", Duration::from_millis(100), Msg::Elapsed)]
    ///     }
    /// }
    /// # let environment = Environment {
    /// #     language: "en", translations: &[("en", "")], keyboard: Layout::Us,
    /// #     palette: Palette::NIGHT, fonts: Vec::new(),
    /// # };
    /// let mut ui = Ui::new(Clock::default(), environment, Size { width: 100, height: 40 }).unwrap();
    /// let ms = Duration::from_millis;
    /// ui.tick(ms(0)); // the origin: the stopwatch starts here
    /// ui.tick(ms(99));
    /// assert_eq!(ui.app().shown, ms(0)); // not due yet
    /// ui.tick(ms(100));
    /// assert_eq!(ui.app().shown, ms(100)); // first message: one period
    /// ui.tick(ms(350)); // late: delivered once, with the real time
    /// assert_eq!(ui.app().shown, ms(350));
    /// assert_eq!(ui.next_timer(), Some(ms(400)));
    /// ```
    ///
    /// Without the first `tick(ms(0))`, the stopwatch would start at
    /// `tick(ms(99))` and its first message would come at 199 ms.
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
        self.set_focus(Some(order[next].clone()));
        // A canvas is entered at its first region, so a screen reader has
        // something to read at once.
        let first = self
            .focused_canvas()
            .and_then(|c| c.regions.first())
            .map(|r| r.id);
        if let Some(first) = first {
            self.focus_region(first);
        }
    }

    /// What the focused widget (or the focused region of a focused canvas)
    /// sends for a button.
    fn focused_message(&self, button: Button) -> Option<A::Message> {
        let focus = self.focus.as_ref()?;
        if self.focused_canvas().is_some() {
            self.region.and_then(|id| self.region_message(id, button))
        } else {
            self.message_of(focus, button)
        }
    }

    /// The keyboard's click on what has focus: its message, then its menu.
    /// True if it had either.
    fn press_focused(&mut self, button: Button) -> bool {
        let Some(key) = self.focus.clone() else {
            return false;
        };
        if button == Button::Primary
            && let Some(window) = WindowButton::of(&key)
        {
            self.press_window_button(window);
            return true;
        }
        let activate = (button == Button::Primary)
            .then(|| self.activation(self.region?))
            .flatten();
        let message = activate.or_else(|| self.focused_message(button));
        let used = message.is_some() || self.has_menu(&key, button);
        if let Some(message) = message {
            self.send(message);
        }
        self.click_menu(&key, button, None);
        used
    }

    /// Show row `first` of a list at its top, or as near as it gets.
    fn scroll(&mut self, key: &WidgetKey, first: usize) {
        if self
            .placed(key)
            .and_then(Placed::list)
            .is_some_and(|list| list.view.first != first)
        {
            self.positions.set(key, first);
            self.rebuild();
        }
    }

    /// Send a list's message about one of its rows.
    fn list_message(&mut self, key: &WidgetKey, row: usize, on: ListEvent) {
        let message = self.placed(key).and_then(Placed::list).and_then(|list| {
            let handler = match on {
                ListEvent::Select => &list.state.on_select,
                ListEvent::Activate => &list.state.on_activate,
                ListEvent::Secondary => &list.state.on_secondary,
            };
            // A message before this one may have made the list shorter.
            (row < list.view.count).then_some(())?;
            handler.as_ref().map(|handler| handler(row))
        });
        if let Some(message) = message {
            self.send(message);
        }
    }

    /// A key in a focused list. True if the list used it.
    fn list_key(&mut self, event: &KeyEvent) -> bool {
        let Some(key) = self.focus.clone() else {
            return false;
        };
        let Some(list) = self.placed(&key).and_then(Placed::list) else {
            return false;
        };
        let (count, fits, selected) = (list.view.count, list.view.fits, list.state.selected);
        let (activates, menus) = (
            list.state.on_activate.is_some(),
            list.state.on_secondary.is_some()
                || list.state.menu.is_some()
                || self.has_menu(&key, Button::Secondary),
        );
        let shift = event.modifiers.contains(Modifiers::SHIFT);
        let last = count.saturating_sub(1);
        let step = |to: fn(usize, usize) -> usize, by| selected.map_or(0, |row| to(row, by));
        let wanted = match event.key {
            Key::Named(Named::Enter) if !shift && activates => {
                if let Some(row) = selected {
                    self.list_message(&key, row, ListEvent::Activate);
                }
                return selected.is_some();
            }
            Key::Named(Named::ContextMenu) if !shift && menus => {
                return self.list_secondary(&key, selected, None);
            }
            Key::Named(Named::F(10)) if shift && menus => {
                return self.list_secondary(&key, selected, None);
            }
            _ if shift => return false,
            Key::Named(Named::ArrowUp) => step(usize::saturating_sub, 1),
            Key::Named(Named::ArrowDown) => step(usize::saturating_add, 1),
            Key::Named(Named::PageUp) => step(usize::saturating_sub, fits),
            Key::Named(Named::PageDown) => step(usize::saturating_add, fits),
            Key::Named(Named::Home) => 0,
            Key::Named(Named::End) => last,
            _ => return false,
        };
        let wanted = wanted.min(last);
        if count > 0 && selected != Some(wanted) {
            self.list_message(&key, wanted, ListEvent::Select);
        }
        true
    }

    /// A pointer event over the list `key`, at a logical point.
    fn list_pointer(&mut self, key: &WidgetKey, x: i32, y: i32, event: Pointer) {
        let Some(placed) = self.placed(key) else {
            return;
        };
        let (rect, Some(list)) = (placed.rect, placed.list()) else {
            return;
        };
        let view = list.view;
        let button = match event {
            Pointer::Wheel(steps) => {
                let by = steps.unsigned_abs() as usize * list::WHEEL_ROWS;
                let first = if steps > 0 {
                    view.first.saturating_sub(by)
                } else {
                    view.first.saturating_add(by)
                };
                self.scroll(key, first);
                return;
            }
            Pointer::Press(button @ (Button::Primary | Button::Secondary)) => button,
            _ => return,
        };
        if self.armed.is_some() {
            return;
        }
        self.set_focus(Some(key.clone()));
        let before = self.clicked.take();
        if let Some(row) = view.row_at(rect, x, y) {
            let now = self.timers.now();
            self.list_message(key, row, ListEvent::Select);
            if button == Button::Secondary {
                self.list_secondary(key, Some(row), Some((x, y)));
                return;
            }
            let double = before.is_some_and(|(list, at, when)| {
                list == *key
                    && at == row
                    && now.is_some_and(|now| now.saturating_sub(when) <= DOUBLE_CLICK)
            });
            if double {
                self.list_message(key, row, ListEvent::Activate);
            } else {
                self.clicked = now.map(|now| (key.clone(), row, now));
            }
        } else if button == Button::Primary
            && let Some(handle) = view.handle(rect)
            && x >= rect.x.saturating_add(rect.width).saturating_sub(SCROLL_BAR) as i32
        {
            // On the handle: drag it from there. Beside it: it comes there.
            let grip = if handle.contains(handle.x as i32, y) {
                y - handle.y as i32
            } else {
                (handle.height / 2) as i32
            };
            self.scrolling = Some((key.clone(), grip));
            self.drag_scroll_bar(y);
        } else if button == Button::Secondary {
            self.list_secondary(key, None, Some((x, y)));
        }
    }

    /// A secondary click on a list, on a row or below them; `at` is the
    /// pointer, if it was not the keyboard. True if the list used it.
    fn list_secondary(
        &mut self,
        key: &WidgetKey,
        row: Option<usize>,
        at: Option<(i32, i32)>,
    ) -> bool {
        if let Some(row) = row {
            self.list_message(key, row, ListEvent::Secondary);
        }
        self.list_menu(key, row.is_some(), at);
        row.is_some() || self.menu.is_some()
    }

    /// The scroll bar that is being dragged follows the pointer.
    fn drag_scroll_bar(&mut self, y: i32) {
        let Some((key, grip)) = self.scrolling.clone() else {
            return;
        };
        let first = self.placed(&key).and_then(|placed| {
            let top = y.saturating_sub(grip).saturating_sub(placed.rect.y as i32);
            Some(placed.list()?.view.dragged(placed.rect, top))
        });
        if let Some(first) = first {
            self.scroll(&key, first);
        }
    }

    /// An arrow key in a focused canvas with regions: move to the nearest
    /// region that way (from nothing: the first region). True if used: a
    /// canvas that is one button leaves the arrows to the app.
    fn arrow(&mut self, key: &Key) -> bool {
        let (dx, dy) = match key {
            Key::Named(Named::ArrowLeft) => (-1.0, 0.0),
            Key::Named(Named::ArrowRight) => (1.0, 0.0),
            Key::Named(Named::ArrowUp) => (0.0, -1.0),
            Key::Named(Named::ArrowDown) => (0.0, 1.0),
            _ => return false,
        };
        let Some(canvas) = self.focused_canvas() else {
            return false;
        };
        let target = match self.region {
            None => canvas.regions.first().map(|r| r.id),
            Some(from) => canvas.neighbour(from, dx, dy),
        };
        if canvas.regions.is_empty() || (canvas.regions.len() == 1 && self.region.is_some()) {
            return false;
        }
        if let Some(target) = target {
            self.focus_region(target);
        }
        true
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
    /// Menu key and Shift+F10 are its secondary click. A release goes to
    /// [`App::key_release`] exactly when its press went to [`App::key`];
    /// the reset sends the releases of every key the app still holds.
    pub fn key(&mut self, code: u16, pressed: bool) {
        let Some(event) = self.keyboard.key(code, pressed) else {
            if code == 0 {
                self.menu_code = None;
                self.cancel_capture();
                self.release_held();
            }
            self.armed = None;
            return;
        };
        if self.menu_code == Some(code) {
            if !event.pressed {
                self.menu_code = None;
            }
            return;
        }
        if event.pressed {
            self.menu_code = None;
        }
        if !event.pressed {
            // A release goes where its press went: to the app if the app
            // heard the press, nowhere if a widget or the toolkit used it.
            // The app gets its own press back (GUI-126): a modifier changed
            // since the press (Shift, Caps Lock) must not turn the release of
            // `a` into `A`, or a key the app matched would stay held.
            if let Some(index) = self.held.iter().position(|(held, _)| *held == code) {
                let (_, press) = self.held.swap_remove(index);
                let release = KeyEvent {
                    pressed: false,
                    text: None,
                    ..press
                };
                if let Some(message) = self.app.key_release(&release) {
                    self.send(message);
                }
            }
            return;
        }
        if self.menu.is_some() {
            if self.menu_key(&event) {
                self.menu_code = Some(code);
            }
            return;
        }
        // Esc ends a drag on a canvas (the app hears `Pointer::Cancel`).
        if event.key == Key::Named(Named::Escape) && self.cancel_capture() {
            return;
        }
        let plain = !event.modifiers.contains(Modifiers::CONTROL)
            && !event.modifiers.contains(Modifiers::ALT);
        let shift = event.modifiers.contains(Modifiers::SHIFT);
        if plain && self.list_key(&event) {
            self.menu_code = self.menu.is_some().then_some(code);
            return;
        }
        match event.key {
            Key::Named(Named::Tab) if plain => {
                self.move_focus(shift);
                return;
            }
            Key::Named(
                Named::ArrowLeft | Named::ArrowRight | Named::ArrowUp | Named::ArrowDown,
            ) if plain && !shift && self.arrow(&event.key) => return,
            Key::Named(Named::Enter) | Key::Character(' ')
                if plain && event.location != toren_keymap::Location::Keypad =>
            {
                if self.press_focused(Button::Primary) {
                    self.menu_code = self.menu.is_some().then_some(code);
                    return;
                }
            }
            // The keyboard's secondary click: the Menu key or Shift+F10.
            Key::Named(Named::ContextMenu) | Key::Named(Named::F(10))
                if plain && shift == (event.key == Key::Named(Named::F(10))) =>
            {
                if self.press_focused(Button::Secondary) {
                    self.menu_code = self.menu.is_some().then_some(code);
                    return;
                }
            }
            _ => {}
        }
        // A repeat is another press of a key already down: one entry.
        if !self.held.iter().any(|(held, _)| *held == code) {
            self.held.push((code, event));
        }
        if let Some(message) = self.app.key(&event) {
            self.send(message);
        }
    }

    /// The window's focus and minimized state, as the compositor last
    /// told it ([`Activity::INITIAL`] until then).
    pub fn activity(&self) -> Activity {
        self.activity
    }

    /// The compositor says the window gained or lost focus, or was
    /// minimized or restored (the backend calls this; tests call it to act
    /// out a focus change). On a focus loss the app first hears the release
    /// of every key it holds, then [`App::activity`]. Nothing happens if
    /// the state is unchanged.
    pub fn set_activity(&mut self, focused: bool, minimized: bool) {
        let activity = Activity {
            focused: focused && !minimized,
            minimized,
        };
        if activity == self.activity {
            return;
        }
        if !activity.focused {
            self.close_menu();
            self.menu_code = None;
            self.release_held();
        }
        self.activity = activity;
        if self.header.is_some() {
            self.rebuild();
        }
        if let Some(message) = self.app.activity(activity) {
            self.send(message);
        }
    }

    /// The page the user opened the app for ([`App::page_opened`]), or empty.
    pub fn set_page(&mut self, page: &str) {
        if !page.is_empty()
            && let Some(message) = self.app.page_opened(page)
        {
            self.send(message);
        }
    }

    /// How many pixels the screen has ([`App::screen`]).
    pub fn set_screen(&mut self, width: u32, height: u32) {
        if let Some(message) = self.app.screen(width, height) {
            self.send(message);
        }
    }

    /// The backend's answer about the app's data folder ([`App::data_ready`];
    /// tests call it to act out the first launch).
    pub fn set_data_ready(&mut self, available: bool) {
        if let Some(message) = self.app.data_ready(available) {
            self.send(message);
        }
    }

    /// Tell the app every key it holds is up: after the reset (code 0) or
    /// when the window loses focus. The events are its presses with
    /// `pressed` false and no text.
    fn release_held(&mut self) {
        for (_, press) in core::mem::take(&mut self.held) {
            let release = KeyEvent {
                pressed: false,
                text: None,
                ..press
            };
            if let Some(message) = self.app.key_release(&release) {
                self.send(message);
            }
        }
    }

    /// A pointer event at buffer pixel (x, y): physical pixels, unlike
    /// layout and semantics (see [`Ui::to_buffer`]). A click is a press and a
    /// release of the same button on the same widget: the primary button
    /// sends the widget's `on_press` message, the secondary button its
    /// `on_secondary_press` message. Other buttons pressed during a click
    /// are ignored.
    ///
    /// Over a canvas, the event also goes to its [`Canvas::on_pointer`] in
    /// canvas units; a press on a canvas focuses it (and the region under
    /// the pointer) and captures the pointer until the button is released.
    pub fn pointer(&mut self, x: i32, y: i32, event: Pointer) {
        let logical = |physical: i32| (i64::from(physical) * 100 / i64::from(self.scale)) as i32;
        let (lx, ly) = (logical(x), logical(y));
        if self.menu_pointer(lx, ly, event) {
            return;
        }
        let hit = self
            .placed
            .iter()
            .find(|p| p.focusable() && p.rect.contains(lx, ly))
            .map(|p| p.key.clone());
        let over = hit.as_ref().and_then(WindowButton::of);
        let hot = over.filter(|_| event != Pointer::Leave);
        if hot != self.hot {
            self.hot = hot;
            self.rebuild();
        }
        if event == Pointer::Press(Button::Primary)
            && hit.is_none()
            && self.header.is_some()
            && !self.is_desktop()
            && self.armed.is_none()
            && (0..HEADER_HEIGHT as i32).contains(&ly)
        {
            self.press_bar();
            return;
        }
        if self.scrolling.is_some() {
            match event {
                Pointer::Motion => self.drag_scroll_bar(ly),
                Pointer::Release(Button::Primary) | Pointer::Leave | Pointer::Cancel => {
                    self.scrolling = None;
                }
                _ => {}
            }
            return;
        }
        let is_canvas =
            |ui: &Self, key: &WidgetKey| ui.placed(key).and_then(Placed::canvas).is_some();
        // A canvas that was pressed keeps the pointer until the release.
        let captured = self
            .armed
            .as_ref()
            .map(|(key, _)| key.clone())
            .filter(|key| is_canvas(self, key));
        if captured.is_some() && event == Pointer::Leave {
            // The pointer left the window during a drag: it is over.
            self.cancel_capture();
            return;
        }
        if captured.is_none() {
            // Hovering: the canvas the pointer left hears about it.
            let over = hit.clone().filter(|key| {
                self.placed(key)
                    .and_then(Placed::canvas)
                    .is_some_and(|c| c.on_pointer.is_some())
            });
            if over != self.hover
                && let Some(left) = self.hover.take()
            {
                self.canvas_pointer(&left, x, y, Pointer::Leave);
            }
            self.hover = if event == Pointer::Leave { None } else { over };
        }
        if let Some(key) = captured.or_else(|| hit.clone().filter(|k| is_canvas(self, k))) {
            self.canvas_pointer(&key, x, y, event);
            return;
        }
        if let Some(key) = &hit
            && self.placed(key).and_then(Placed::list).is_some()
            && matches!(event, Pointer::Wheel(_) | Pointer::Press(_))
        {
            self.list_pointer(key, lx, ly, event);
            return;
        }
        match event {
            Pointer::Press(Button::Middle) | Pointer::Release(Button::Middle) => {}
            Pointer::Press(button) => {
                if self.armed.is_some() {
                    return;
                }
                let target = hit.filter(|key| {
                    self.message_of(key, button).is_some() || self.has_menu(key, button)
                });
                if target.is_some() {
                    self.set_focus(target.clone());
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
                if let Some(key) = armed.filter(|k| hit.as_ref() == Some(k)) {
                    if let Some(message) = self.message_of(&key, button) {
                        self.send(message);
                    }
                    self.click_menu(&key, button, Some((lx, ly)));
                }
            }
            Pointer::Leave | Pointer::Cancel => {
                if self.armed.take().is_some() {
                    self.dirty = true;
                }
            }
            Pointer::Motion | Pointer::Wheel(_) => {}
        }
    }

    /// End a canvas's capture without a release: its `on_pointer` gets
    /// [`Pointer::Cancel`] at the last position. True if there was one.
    fn cancel_capture(&mut self) -> bool {
        let Some((key, _)) = self
            .armed
            .clone()
            .filter(|(key, _)| self.placed(key).and_then(Placed::canvas).is_some())
        else {
            return false;
        };
        let (x, y) = self.pointer_at;
        self.canvas_pointer(&key, x, y, Pointer::Cancel);
        true
    }

    /// A pointer event for the canvas `key` at buffer pixel (x, y).
    fn canvas_pointer(&mut self, key: &WidgetKey, x: i32, y: i32, event: Pointer) {
        let scale = self.scale;
        let capturing = self.armed.as_ref().is_some_and(|(k, _)| k == key);
        if capturing {
            self.pointer_at = (x, y);
            let limit = i64::from(DRAG_DISTANCE) * i64::from(scale) / 100;
            let far = |a: i32, b: i32| (i64::from(a) - i64::from(b)).abs() > limit;
            if far(x, self.press_at.0) || far(y, self.press_at.1) {
                self.dragged = true;
            }
        }
        let Some(placed) = self.placed(key) else {
            return;
        };
        let Some(canvas) = placed.canvas() else {
            return;
        };
        let mapping = canvas::Mapping::new(canvas, paint::scaled_rect(placed.rect, scale));
        // The middle of the pixel, so that a click lands inside small regions.
        let (cx, cy) = mapping.to_canvas(x as f32 + 0.5, y as f32 + 0.5);
        let region = canvas.region_at(cx, cy).map(|r| r.id);
        let starts = matches!(event, Pointer::Press(Button::Primary | Button::Secondary))
            && self.armed.is_none();
        let handled = canvas.on_pointer.as_ref().and_then(|handler| {
            handler(CanvasPointer {
                x: cx,
                y: cy,
                event,
                region,
                origin: if starts {
                    region
                } else if capturing {
                    self.armed_region
                } else {
                    None
                },
                dragged: capturing && self.dragged,
            })
        });
        let mut click = None;
        let mut menu = None;
        match event {
            Pointer::Press(Button::Middle)
            | Pointer::Release(Button::Middle)
            | Pointer::Motion
            | Pointer::Wheel(_) => {}
            Pointer::Press(button) => {
                if self.armed.is_none() {
                    // A click on a window button leaves the focus in the app.
                    if WindowButton::of(key).is_none() {
                        self.set_focus(Some(key.clone()));
                    }
                    self.armed = Some((key.clone(), button));
                    self.armed_region = region;
                    self.press_at = (x, y);
                    self.pointer_at = (x, y);
                    self.dragged = false;
                }
            }
            Pointer::Release(button) => {
                if self
                    .armed
                    .as_ref()
                    .is_some_and(|(k, b)| k == key && *b == button)
                {
                    self.armed = None;
                    self.dirty = true;
                    let pressed = self.armed_region.take();
                    menu = (!self.dragged).then_some(button);
                    // A click: press and release on the same region,
                    // without dragging in between.
                    if region.is_some() && region == pressed && !self.dragged {
                        click = region.map(|id| (id, button));
                    }
                }
            }
            Pointer::Leave | Pointer::Cancel => {
                if capturing {
                    self.armed = None;
                    self.armed_region = None;
                    self.dirty = true;
                }
            }
        }
        if let Some(message) = handled {
            self.send(message);
        }
        // The region under a press gets focus (after the handler's message,
        // which may have changed the view).
        if let (Pointer::Press(Button::Primary | Button::Secondary), Some(id)) = (event, region)
            && self.focus.as_ref() == Some(key)
            && self.focused_canvas().is_some_and(|c| c.find(id).is_some())
        {
            self.focus_region(id);
        }
        if let Some((_, Button::Primary)) = click
            && let Some(window) = WindowButton::of(key)
        {
            self.press_window_button(window);
        } else if let Some((id, button)) = click {
            let before = self.clicked.take();
            let now = self.timers.now();
            if let Some(message) = self.region_message(id, button) {
                self.send(message);
            }
            let double = before.is_some_and(|(canvas, at, when)| {
                canvas == *key
                    && at == id as usize
                    && now.is_some_and(|now| now.saturating_sub(when) <= DOUBLE_CLICK)
            });
            if button == Button::Primary {
                match self.activation(id) {
                    Some(message) if double => self.send(message),
                    Some(_) => self.clicked = now.map(|now| (key.clone(), id as usize, now)),
                    None => {}
                }
            }
        }
        if let Some(button) = menu {
            let logical = |physical: i32| (i64::from(physical) * 100 / i64::from(scale)) as i32;
            self.click_menu(key, button, Some((logical(x), logical(y))));
        }
    }

    /// Paint the whole window into `pixels` (premultiplied RGBA, row-major,
    /// `size` from the last resize).
    pub fn paint(&mut self, pixels: &mut [[u8; 4]]) {
        self.shown = None;
        self.repaint(pixels);
    }

    /// Paint only what changed since the last paint, for a window that
    /// keeps its buffer: the rectangle returned holds the new frame, and
    /// every other pixel is left as it is and still right. The caller may
    /// have converted the pixels meanwhile (nothing reads them), but not
    /// used another buffer: that one needs [`Ui::paint`]. `None` if both
    /// frames look the same.
    pub fn repaint(&mut self, pixels: &mut [[u8; 4]]) -> Option<Rect> {
        self.dirty = false;
        let window = Rect {
            x: 0,
            y: 0,
            width: self.size.width as u32,
            height: self.size.height as u32,
        };
        let mut pieces = self.scene(window);
        let before = self.shown.take().filter(|(size, _)| *size == self.size);
        let changed = match &before {
            None => window,
            Some((_, old)) => {
                let (gone, fresh) = scene::differ(old, &mut pieces);
                // How far does new text reach? Drawing nowhere tells.
                self.draw(&mut paint::Canvas::new(&mut [], self.size), &mut pieces);
                let gone = old.iter().zip(gone);
                let fresh = pieces.iter().zip(fresh);
                gone.chain(fresh)
                    .filter(|(_, alone)| *alone)
                    .map(|(piece, _)| piece.bounds.unwrap_or(window))
                    .fold(Rect::default(), scene::union)
            }
        };
        let changed = scene::intersect(changed, window);
        if let Some(changed) = changed {
            let mut canvas = paint::Canvas::new(pixels, self.size);
            self.draw(&mut canvas.clipped(changed), &mut pieces);
        }
        self.shown = Some((self.size, pieces));
        changed
    }

    /// The pieces of the frame, in the order [`Ui::draw`] draws them.
    fn scene(&self, window: Rect) -> Vec<scene::Piece> {
        let look = scene::Look {
            scale: self.scale,
            palette: &self.palette,
            localizer: &self.localizer,
            window,
            see_through: self.is_desktop(),
        };
        let mut pieces = alloc::vec![scene::background(&look)];
        for (placed, text) in self.placed.iter().zip(&self.texts) {
            let focused = self.focus.as_ref() == Some(&placed.key);
            if placed.canvas().is_some() {
                scene::canvas(&look, placed, focused.then_some(self.region), &mut pieces);
            } else if placed.list().is_some() {
                pieces.extend(scene::list(&look, placed, focused));
            } else {
                let pressed = self.pressed(&placed.key);
                pieces.push(scene::widget(&look, placed, text, focused, pressed));
            }
        }
        if let Some(menu) = &self.menu {
            scene::menu(&look, menu, &mut pieces);
        }
        pieces
    }

    fn pressed(&self, key: &WidgetKey) -> bool {
        self.armed.as_ref().is_some_and(|(armed, _)| armed == key)
    }

    /// Draw the pieces that reach the canvas's clip, or whose bounds are
    /// not known: those are known afterwards.
    fn draw(&mut self, canvas: &mut paint::Canvas<'_>, pieces: &mut [scene::Piece]) {
        let clip = canvas.clip();
        let see_through = self.is_desktop();
        match see_through {
            true => canvas.clear(clip),
            false => canvas.fill(clip, self.palette.background),
        }
        let mut at = 1;
        for (placed, text) in self.placed.iter().zip(&self.texts) {
            let focused = self.focus.as_ref() == Some(&placed.key);
            if let Some(drawing) = placed.canvas() {
                let ring = focused && (self.region.is_some() || !see_through);
                let count = 1 + drawing.shapes.len() + usize::from(ring);
                paint::canvas(
                    self.scale,
                    canvas,
                    &mut self.text,
                    &self.palette,
                    placed,
                    focused.then_some(self.region),
                    see_through,
                    &mut pieces[at..at + count],
                );
                at += count;
                continue;
            }
            if placed.list().is_some() {
                if let Some(own) = pieces[at..].first_chunk() {
                    paint::list(self.scale, canvas, &self.palette, placed, focused, own);
                }
                at += paint::LIST_PIECES;
                continue;
            }
            let piece = &mut pieces[at];
            at += 1;
            if !piece.touches(clip) {
                continue;
            }
            let pressed = self.armed.as_ref().is_some_and(|(k, _)| *k == placed.key);
            piece.bounds = Some(paint::widget(
                self.scale,
                canvas,
                &mut self.text,
                &self.palette,
                placed,
                text,
                focused,
                pressed,
            ));
        }
        if let Some(menu) = &self.menu {
            paint::menu(
                self.scale,
                canvas,
                &mut self.text,
                &self.palette,
                menu,
                &pieces[at..],
            );
        }
    }

    /// The semantic tree: the window, then every widget in reading order.
    /// A canvas is followed by its regions, in the order the app added them.
    pub fn semantics(&self) -> Vec<SemanticNode> {
        let mut nodes = Vec::with_capacity(self.placed.len() + 1);
        nodes.push(SemanticNode {
            role: SemanticRole::Window,
            name: self.title.clone(),
            focused: false,
            disabled: false,
            selected: false,
            checked: None,
            position: None,
            bounds: self.logical(),
        });
        for (index, (p, text)) in self.placed.iter().zip(&self.texts).enumerate() {
            // Told as part of its row, below.
            if p.row.is_some() || header::is_face(&p.key) {
                continue;
            }
            let focused = self.menu.is_none() && self.focus.as_ref() == Some(&p.key);
            let (role, disabled, selected, checked) = match &p.widget {
                Widget::Label { role } => (*role, false, false, None),
                Widget::Button {
                    selected, checked, ..
                } => {
                    let role = if checked.is_some() {
                        SemanticRole::CheckBox
                    } else {
                        SemanticRole::Button
                    };
                    (role, !p.focusable(), *selected, *checked)
                }
                Widget::Canvas(_) => (SemanticRole::Canvas, false, false, None),
                Widget::List(_) => (SemanticRole::List, false, false, None),
                Widget::Panel => continue,
            };
            nodes.push(SemanticNode {
                role,
                name: text.clone(),
                focused: focused && self.region.is_none(),
                disabled,
                selected,
                checked,
                position: p.list().map(|list| (list.view.first, list.view.count)),
                bounds: p.rect,
            });
            if let Widget::List(list) = &p.widget {
                self.row_semantics(index, list, p.rect, focused, &mut nodes);
            }
            if let Widget::Canvas(canvas) = &p.widget {
                let mapping = canvas::Mapping::new(canvas, p.rect);
                for region in &canvas.regions {
                    nodes.push(SemanticNode {
                        role: region.role,
                        name: region.name.resolve(&self.localizer),
                        focused: focused && self.region == Some(region.id),
                        disabled: region.disabled,
                        selected: region.selected,
                        checked: None,
                        position: None,
                        bounds: mapping.to_pixels(region.area, p.rect),
                    });
                }
            }
        }
        self.menu_semantics(&mut nodes);
        nodes
    }

    /// The rows in view of the list at `index` of the placed widgets, each
    /// named by the texts in it.
    fn row_semantics(
        &self,
        index: usize,
        list: &list::PlacedList<A::Message>,
        rect: Rect,
        focused: bool,
        nodes: &mut Vec<SemanticNode>,
    ) {
        let mut parts = self.placed[index + 1..]
            .iter()
            .zip(&self.texts[index + 1..])
            .map_while(|(p, text)| Some((p.row?, text)))
            .peekable();
        for row in list.view.rows() {
            let mut name = String::new();
            while let Some((_, text)) = parts.next_if(|(at, _)| *at == row) {
                if !name.is_empty() && !text.is_empty() {
                    name.push_str(", ");
                }
                name.push_str(text);
            }
            let selected = list.state.selected == Some(row);
            nodes.push(SemanticNode {
                role: SemanticRole::ListItem,
                name,
                focused: focused && selected,
                disabled: false,
                selected,
                checked: None,
                position: Some((row, list.view.count)),
                bounds: list.view.row_rect(rect, row).unwrap_or_default(),
            });
        }
    }
}

/// What the user did with a list row.
#[derive(Clone, Copy)]
enum ListEvent {
    Select,
    Activate,
    Secondary,
}
