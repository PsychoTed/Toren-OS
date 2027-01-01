# ADR-0033: The app toolkit API for 0.7: declarative views, what is stable, and the first app

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Implementation:** Partly built (2026-12-29): the toolkit, and Toren's own apps with it. **Not built:** `tabs`, a stand-alone `image` widget and `stack`. **The API is not frozen as stable yet.**
- **Type:** Architecture
- **Supplements:** [ADR-0019](0019-gui-in-user-mode.md), [ADR-0020](0020-surface-contract-lifecycle-and-recovery.md), [ADR-0024](0024-window-decorations.md), [ADR-0028](0028-settings-storage-and-themes.md), [ADR-0029](0029-app-facing-rust-api.md), [ADR-0011](0011-rhai-user-mode.md)
- **Builds on:** [PROPOSAL-GUI-API.md](../PROPOSAL-GUI-API.md) (window, close and resize flows), [research/gui-components.md](../research/gui-components.md) (measured component candidates)
- **Date:** 2026-12-18

## Context

Release 0.7 "Apps" promises a stable toolkit API and the first apps ([APPS.md](../APPS.md)): the three
games, then calculator, notes with tabs, Settings and Usage. ADR-0029 puts the toolkit at layer L3
(`toren-gui`) and sets the versioning rules; ADR-0019 requires the toolkit to be an ordinary library in
the app's process, CPU rendering first, theme colours as roles, message IDs, and a semantic tree from
the start. [PROPOSAL-GUI-API.md](../PROPOSAL-GUI-API.md) already specifies the window, close and
resize flows against the control protocol.

What exists on 2026-12-18:

- `gui/` (`toren-gui` 0.1, about 1,160 lines) holds the surface lifecycle, the headless backend and a
  two-button demo. It has no widgets, no layout and a four-key input enum.
- The terminal draws its own window: it runs its own event loop (`user/terminal/src/window.rs`) and
  translates scancodes with its own Swedish layout (`keys.rs`). Every new app would copy that.
- The control protocol (version 8) gave clients only scancodes. Pointer input for clients is protocol
  version 9 (PR 431).
- Text is a 16 px monospace bitmap font with Latin-1 only.
- The component spike measured tiny-skia (+255 KB), Taffy (+80 KB), AccessKit core (+6 KB) and Cosmic
  Text with Swash (+2.67 MB per binary, +0.56 ms per text-heavy 800 × 600 frame).

John decided on 2026-12-18: **a declarative view model**, **Cosmic Text from the start** ("users must
be able to create"), **the calculator as the first app**, and **Rust first, Rhai later on top of the
same API** (not both at once).

## Decision

### 1. Programming model: state, messages, view

An app is a value with three parts, in the style of Elm and iced. As shipped in `toren_gui::app`
(the toolkit's rustdoc has the whole app as an example that `cargo test` compiles and runs; when this
section and the rustdoc differ, the rustdoc is right; `make app-docs` builds it, see
[apps/README.md](../../apps/README.md) "Documentation"):

```rust
use toren_gui::app::{App, Element, Task, Text, Timer, WindowSpec, button, column, grid, label};

struct Calculator { entry: Entry }

#[derive(Clone)]
enum Msg { Digit(u8), Operator(Op), Equals, Clear }

impl App for Calculator {
    type Message = Msg;

    fn title(&self) -> Text { Text::id(ids::TITLE) }

    fn update(&mut self, message: Msg) -> Task {
        self.entry.apply(message);
        Task::None
    }

    fn view(&self) -> Element<'_, Msg> {
        column(vec![
            label(self.entry.display()).status(),
            grid(4, KEYS.iter().map(|k| button(k.text()).on_press(k.message())).collect()),
        ])
        .padding(8)
    }

    // Optional: window size in logical pixels (section 8), timers, keys.
    fn window(&self) -> WindowSpec { WindowSpec::new(320, 440).min(240, 320) }
}

// In the program's entry point (see apps/calculator/src/main.rs):
// toren_app::run(start, "calculator", Calculator::default(), &TRANSLATIONS)
```

- `view` rebuilds a tree of `Element`s from the state; the toolkit compares it with the previous tree,
  keeps focus, scroll position and text-edit state by **widget identity** (position in the tree, or an
  explicit `.id(..)` where items move), lays out, paints, and rebuilds the semantic tree. *Today it
  repaints the whole window each frame* (about 2.4 ms for a 480 × 440 game canvas in a host release
  build, GUI-113); painting only what changed waits until a measurement on hardware asks for it.
- Input becomes messages through widgets (`on_press` for the primary button, Enter and Space;
  `on_secondary_press` for the secondary button, the Menu key and Shift+F10; later `on_input`,
  `on_toggle`), through `App::key` for keys no widget used (presses and repeats) and
  `App::key_release` for their releases (a release goes where its press went; on focus loss or input
  reset the toolkit releases every key the app holds, GUI-116), through `App::activity` when the
  window gains or loses focus or is minimized or restored (protocol 13, GUI-112), or through
  **timers**. `update` is the only place state changes.
- **Timers** are declared like the view: `App::timers` returns the timers the current state needs
  (`every` for a fixed message, `stopwatch` for a message carrying the time since the timer started,
  `after` for one delayed message). A timer starts when it first appears in the list and stops when it
  is left out, so cancelling is a state change; the same id with the same kind and duration keeps
  running across updates. Late ticks are delivered once, never queued; the clock is the backend's
  monotonic clock (`clock_get` in Toren). A timer starts at the last clock reading, or at the first one
  if it appears before any (a headless test ticks once at its origin first, GUI-117). This replaces the `subscription` of the first draft
  (GUI-087).
- `Task` is how an app asks for work outside `update`: closing the window, moving keyboard focus
  (`Task::Focus(id)` to the element with that `.id(..)`, `Task::Unfocus` so that every key reaches
  `App::key`, GUI-093), a file read through a capability later. Work never blocks the event loop; it ends as a message.
- Why this model: it fits Rust ownership (no shared mutable widget objects, no callbacks holding
  references into the app), it gives keyboard focus and the semantic tree for free because the toolkit
  owns the tree, it makes golden-image tests deterministic (state in, pixels and tree out), and **Rhai
  becomes a thin layer**: a script returns the same tree description and receives the same messages, so
  there is one API surface, not two.

### 2. What is in the 0.7 API

This table is the **plan** for 0.7. Shipped so far (December 2026): `App` with `title`, `update`,
`view`, `key`, `key_release`, `activity`, `timers` and `window`; `column`, `row`, `grid`, `label`, `button` (`on_press`,
`on_secondary_press`); `checkbox`; `list` with its scroll bar and the wheel (ADR-0041); `canvas` with regions (GUI-086; images are drawn inside a canvas); theme roles;
Fluent texts; the semantic tree. Everything else here (`text_input`, `scroll` for other content,
`tabs`, a stand-alone `image` widget, `stack`) is not built yet. The toolkit's rustdoc lists
exactly what exists (the "What exists" list in `toren_gui::app`).

| Area | 0.7 contents |
|---|---|
| App and window | `App`, `run`, `Window` settings (title, minimum and preferred size, resizable), close request with "keep open" for unsaved work (the close flow of PROPOSAL-GUI-API) |
| Widgets | `label`, `button`, `text_input` (one line), `checkbox`, `list` with `scroll`, `tabs`, `image`, `canvas` |
| Layout | `row`, `column`, `grid`, `stack`; padding, spacing, alignment, `fill`/`shrink`/fixed lengths; sizes in logical pixels with a scale factor |
| Input | logical keys (`Key::Character`, `Key::Named(Enter, Escape, Backspace, arrows, ...)`) with modifiers and the text they produce under the user's keyboard layout; pointer motion, press, release, wheel and leave (protocol 9) with the button (primary, secondary, middle); focus moves with Tab/Shift+Tab and pointer press |
| Timers | `App::timers` with `every`, `stopwatch` and `after` (section 1) |
| Theme | colour **roles** only (`Role::Background`, `Surface`, `Text`, `Accent`, `Danger`, ...) from the ADR-0028 theme record, plus spacing steps and text sizes. Apps never name colour values, except inside `canvas` |
| Text | Cosmic Text with Swash: shaping, bidirectional text, fallback, selection and editing in `text_input`. Strings come from message IDs (ADR-0006) or are passed as plain text where the content is data (a file name, a number) |
| Language | `Text::id(..)` with arguments, resolved from the app's `.ftl` files in the user's language (section 6); `locale()` for the current language tag; number formatting per language |
| Accessibility | every widget has a role, a name and a state (pressed, checked, selected, disabled, value). The tree is built for every frame and can be read in tests. The roles are our own enum, modelled on AccessKit's schema so a later adapter is a mapping, not a redesign |
| Canvas | an app-drawn area for games and charts, in **canvas units** the app chooses, scaled to the room it gets (`Fit::Contain` keeps the aspect, `Fit::Stretch` fills): fill and stroke rectangles, rounded rectangles, lines, circles, paths, translated text and images, painted with theme roles (with opacity) or explicit colours; pointer events in canvas units with capture during a drag. **Regions** make a drawing accessible from the start: each region is a semantic node (role such as `Cell`, a translated name that states its state, selected, disabled), the arrow keys move between regions, Enter/Space and the Menu key send its messages, a click does the same, and the toolkit draws the focus ring in the accent role. tiny-skia draws it, behind our own types. Gesture and overlap rules (GUI-101, GUI-102): a pointer that moves more than `DRAG_DISTANCE` (4 logical pixels) after a press is a drag and never a click; `CanvasPointer` carries the drag source (`origin`) and `dragged`; Esc, leaving the window or an input reset end a capture with `Pointer::Cancel`; the last added region is on top for the pointer, arrows pick by centre (ties to the topmost, coincident centres are not reachable by arrows), and when the focused region vanishes the nearest one takes focus and `on_focus` says so |

`tabs` is in 0.7 because the notes app needs it and because tab strips need the same keyboard and
semantic-tree rules as everything else.

### 3. What stays unstable

Behind `unstable-<name>` Cargo features, outside the stability promise (ADR-0029 section 2):

- custom widgets (the `Widget` trait itself), animations and transitions
- multi-line text editing (`text_editor`) until the notes app has used it
- the transport of the semantic tree to a screen reader (GUI-043; needs a capability design)
- clipboard, drag and drop, the powerbox file dialog (ADR-0027), notifications
- several windows per app, popups and menus, client-side decorations (ADR-0024); until popups exist, a region's actions are a row of ordinary buttons shown in the view, the pattern "Contextual actions" in the `Canvas` rustdoc (GUI-104)
- the Rhai binding
- GPU rendering (the API does not change when it arrives, ADR-0019)

### 4. Versioning and what "frozen" means

The answer to ROADMAP's open question "how much must be frozen before outside apps are written":

- `toren-gui` follows SemVer as a `0.x` crate. **Within 0.7.x nothing in section 2 breaks.** 0.8 may
  break it, with a migration note in [API.md](../API.md) and a changelog fragment.
- Public enums (`Key`, `Role`, events, errors) are `#[non_exhaustive]`.
- The crate states the minimum control-protocol version it needs and checks it at connect; protocol
  version, ABI version and crate version stay separate numbers (ADR-0029).
- **1.0 is not promised in 0.7.** The API is frozen at 1.0 only after at least three real apps
  have used it without escaping into unstable features, and **one of them was built only from the
  public documentation**: [API.md](../API.md), this ADR and the toolkit's rustdoc. Its builder (for
  example Codex or a local model) never reads the toolkit source. Every place where that builder got
  stuck is logged as a finding and fixed in the API or the documentation before the freeze. An app
  written by an outside contributor also fills this slot; the project does not wait for one. The
  point is the same either way: the API must be learnable from the docs alone.

### 5. Crates, linking and fonts

- `gui/` stays the toolkit crate `toren-gui`. Its core is `no_std` + `alloc` with
  `#![forbid(unsafe_code)]` (ADR-0019 section 6). Backends are features: `headless` (tests, golden
  images), `linux` (developing on a host) and `toren` (the control protocol over IPC). The core never
  depends on a backend.
- Third-party crates sit **behind our own types**: Taffy computes layout but no Taffy type appears in
  the API; the same for tiny-skia, Cosmic Text and AccessKit. Any of them can be replaced in a minor
  release.
- The keyboard layout table moves out of the terminal into a small shared crate (`toren-keymap`) used by
  the toolkit and the terminal. The layout comes from settings (ADR-0028 `boot.conf` keymap).
- Apps are **statically linked**. Rust has no stable ABI and Toren has no dynamic linker; shared
  libraries are revisited when there are enough apps to measure what they would save. Cosmic Text and
  Swash therefore cost about 2.7 MB in every app binary (measured on Linux; to be measured on Toren).
- **Font files are shared, not copied:** the font service (or, until it exists, the session) hands
  each app a read-only memory object with the system fonts; Cosmic Text reads them in place. Since
  ABI `shared-font` that is `font-regular`, one object that all apps and the powerbox map (#920). The
  toolkit embeds the font only with its feature `bundled-font`, for tests on a host.
- Apps live in their own workspace `apps/`, separate from system services in `user/`.

### 6. Language: translation files every app and the desktop use

John asked on 2026-12-18 that apps and the desktop follow the language the user picked ("Settings"
becomes "Inställningar"), and that writing a language file be easy.

- **Format: Project Fluent `.ftl` files**, one per language, next to the program:
  `apps/calculator/i18n/en.ftl`, `apps/calculator/i18n/sv.ftl`. A translator writes one line per text:

  ```ftl
  # sv.ftl
  title = Kalkylator
  clear = Rensa
  open-windows = { $count ->
      [one] Ett fönster öppet
     *[other] { $count } fönster öppna
  }
  ```

  Fluent is a plain text format built for translators (variables, plural and gender choices written
  by the translator, not the programmer), dual Apache-2.0/MIT in Rust (`fluent-bundle` 0.16.0), and
  translation platforms read it directly (for example [Weblate](https://docs.weblate.org/en/latest/formats/fluent.html)),
  so outside translators need no Toren tools.
- **This is ADR-0006, not a replacement:** the Fluent key (`clear`) *is* the message ID. A build step
  turns `en.ftl` into Rust constants, so `Text::id(msg::CLEAR)` for a key that does not exist is a
  compile error, and no app hardcodes a visible string. The test suite reports keys missing from other
  languages.
- **Our own small reader in 0.7, the full library later.** `fluent-bundle` and `fluent-syntax` do not
  build for `x86_64-unknown-none` (checked 2026-12-18: `rustc-hash` and `memchr` pull in `std`), and the
  `std` port is not there yet. A small `no_std` crate `toren-i18n` reads the subset above: plain
  messages, `{ $variable }`, select expressions on plural categories and on strings, comments, and
  multi-line values. Anything outside the subset fails **at build time**, so a file never silently shows
  the wrong text. The files stay valid Fluent, so switching to `fluent-bundle` after the `std` port
  changes no translation.
- **Fallback:** the user's language, then English. English is the source language and must be complete.
- **Following the user's choice live:** the toolkit reads `locale.language` from the settings service
  (ADR-0028) at start and listens for its change notification, the same way the compositor follows the
  theme today. On a change it reloads the bundle and rebuilds every view; nothing in the app changes,
  because views refer to IDs, not strings.
- **Numbers and plurals follow the language too:** the calculator shows `0,3` in Swedish and `0.3` in
  English. `toren-i18n` carries the plural rules and decimal and grouping separators for the languages
  we ship, taken from CLDR data.
- **The desktop is translated the same way:** the compositor's own texts (Apps, Settings, Restart,
  Shut down, the close prompt) move into `.ftl` files, and the compositor switches language live like
  the theme. The shell's existing English and Swedish table (`user/shell/src/text.rs`) moves to `.ftl`
  files in a later PR.
- **Adding a language must not need code:** the settings value `locale.language` becomes a language
  tag (`en`, `sv`, `de`, ...) instead of the two-value enum it is today; a language exists for a program
  when that program has a file for it.
- Apps that bring their own translation system (games usually do) can keep it, and only read the
  user's language tag from the toolkit.

**Rule (John, 2026-12-18): every user-visible text goes through Fluent from the first commit.**

- No text a user can see is written in code: not in apps, not in the desktop, not in system dialogs.
  A new text is added to the program's `en.ftl` (English is the source) and `sv.ftl` in the same PR.
- The languages shipped are **English, Swedish, German and French**. German and French are
  machine-translated by Claude or Codex in the same PR and marked as unreviewed until a fluent speaker
  checks them: such a file starts with the line `# status: machine-translated`, and the marker is
  removed per file (or a reviewed message moves above a `# reviewed above this line` comment) when a
  person has checked it.
- The toolkit makes the rule hard to break: a widget's text is a `Text`, built from a message ID
  (`Text::id`) or, for content that is data and never translated (a file name, a number, what the
  user typed), explicitly with `Text::data`. There is no conversion from a string literal.
- **CI checks it** (`tools/check-i18n.py`, added with `toren-i18n`): every program with an `en.ftl`
  has `sv.ftl`, `de.ftl` and `fr.ftl` with exactly the same message IDs and each file parses with the
  subset reader; and a string literal passed to `Text::data` in `apps/` or to the compositor's text
  drawing fails the check unless the line carries `// i18n: data` with a reason.

### 7. The first vertical slice: the calculator

In small PRs, each with tests:

1. **Pointer input for clients** (protocol 9, PR 431).
2. **This ADR**, and `toren-keymap` extracted from the terminal, with the terminal using it.
3. **`toren-i18n`**: the Fluent subset reader, the build step that turns `en.ftl` into IDs, plural
   rules and number separators for the shipped languages, the `locale.language` tag, and the CI
   check `tools/check-i18n.py`. The desktop's
   own texts move to `.ftl` files and follow a language change live.
4. **Toolkit core**: `App`, view tree and diff, `row`/`column`/`grid`, `label`, `button`, focus and
   Tab order, theme roles, the semantic tree, Cosmic Text for labels. Tested headless: golden images,
   tree snapshots, scripted keyboard and pointer input.
5. **Toren backend**: the window loop on one wait call (ADR-0029 `WaitSet`), buffers, configure,
   close and resize from PROPOSAL-GUI-API, and a protocol request for the app's preferred window size
   (section 8). The backend shipped in PR 441 (`apps/toren-app`); it still polls, and the size
   request follows with section 8.
6. **The calculator** in `apps/calculator`: digits, the four operations, percent, sign, clear, keyboard
   entry, decimal arithmetic without binary floating-point surprises (0.1 + 0.2 shows 0.3). It is
   started from the Apps menu, ships `en.ftl`, `sv.ftl`, `de.ftl` and `fr.ftl`, and a QEMU case clicks its buttons, reads
   the result from the screen and from the semantic tree, switches the language to Swedish and checks
   that the title and the decimal separator change without a restart.

After the calculator: mine finder (canvas, right button), solitaire (drag), then notes with tabs
(`tabs`, `text_editor`, powerbox). The terminal moves onto the toolkit's window loop when the backend
is stable, so the old hand-written loop goes away.

### 8. Window size, maximize and fullscreen

Decided by John on 2026-12-18 so the rules exist before the next app: every window has its own size
from the start, the app proposes it and the user has the last word.

* **The app declares a default size** in its `App` (`fn window(&self) -> WindowSpec`): the default
  size, and optionally a minimum and a maximum. Without one, a window opens at **600 × 400** (width ×
  height). The toolkit sends the spec in the first request after `Connect` (protocol op 31,
  `RequestSize`, protocol version 10).
* **Logical pixels.** Every size in the API and on the wire is in logical pixels. The compositor
  multiplies by the output's scale (`display.scale`, ADR-0028: `auto` or 100-200 %, sent in every
  `Configure` since protocol 11) and
  configures the buffer in physical pixels; the toolkit lays out and draws at that scale. In the
  toolkit API everything is logical (`WindowSpec`, layout, `Rect`, `SemanticNode::bounds`) except the
  window buffer and `Ui::pointer`, which are physical: physical = logical × scale / 100, and
  `Ui::to_buffer` rounds up so the point lands back in the same logical pixel (GUI-092).
* **A new scale applies at once.** Desktop, title bars and windows are drawn at it in the next
  frame. Every window keeps its logical size when there is room, and its place on the screen, and gets a
  new `Configure`.
  Until its app has drawn at the new scale, its last picture is shown stretched. A Linux program
  gets the nearest whole scale through `wl_output`. A scale that leaves less than 480 × 320 logical
  pixels of the screen is not used: the desktop takes the largest step that leaves that much, so the
  way back can always be read.
* **The desktop can draw fewer pixels than the screen has** (`display.resolution`: 100, 67 or 50 %,
  since protocol 20). The compositor then draws everything at that size and enlarges the finished
  picture to the whole screen, also in the secure attention view. "Physical" above means these drawn
  pixels; no app needs to know. An app that wants to name the sizes asks for the screen's own with
  op 53 (`AskScreen`). This is not a screen mode: the firmware sets that before the kernel starts,
  and it cannot be changed later without a driver for the graphics card. A resolution that leaves
  too few logical pixels lowers the scale, as above. One is not used if it would leave too few even
  at 100 %.
* **What a lower resolution costs.** Whole 3840 × 2160 frames, drawing one window and copying to the
  screen, in a host build with ordinary memory instead of a real framebuffer (2026-12-25): 10.8 ms
  at 100 %, 14.3 ms at 67 % and 8.1 ms at 50 %. The Settings app's own drawing took 4.1, 1.2 and
  0.8 ms. So half is faster, and two thirds is about even. Three quarters took 20.1 ms and is
  therefore not offered.
* **The compositor decides.** It clamps the request to the app's minimum and maximum and to the work
  area (between the desktop's top and bottom rows). A request is a wish, never a command: the
  compositor may give less, and an app that gets a smaller size than it asked for still has to draw.
* **The user can always resize** a normal window by its edges, within the app's minimum and maximum.
  After the user has resized a window, a later `RequestSize` from the app no longer changes it (no
  window that jumps on its own). Remembering the user's size per app across restarts is a later
  ADR-0028 setting.
* **Maximize** fills the work area. It is reached from the title bar (a button and a double click),
  with Super+Up, and Super+Down restores the previous size and place. The app is told through
  `Configure` with `WindowState::Maximized` and cannot refuse it.
* **Half screen.** Super+Left and Super+Right tile a resizable window on that half of the work area
  (`WindowState::Tiled`); Super+Right on a window tiled left (and the other way round) or Super+Down
  restores it, and Super+Up maximizes it. Added by John on 2026-12-19: full, half, default and the
  user's own size are what every system offers. An app with a maximum gets at most that, against the
  side's edge; one whose minimum is wider than half the output stays as it is.
* **An app without a maximum gets the whole area.** Its buffer follows the window, so maximize, half
  screen and fullscreen fill their area; the terminal sizes its buffer to the window like a toolkit
  app (up to the buffer limit: 16 MiB, 48 MiB since GUI-123, a whole 4K screen), and shows the background past its largest text grid.
* **Fullscreen** covers the whole output without decorations, with ADR-0024's indicator that the app
  cannot cover. The user enters it with **F11**, an app can ask for it (op 32, `RequestState`), only
  in answer to a user action (a key or click the app received in the last five seconds: a busy Firefox
  takes its time). Leaving it: **F11 always** (the
  compositor's key, as ADR-0024 requires), and **Esc** unless the app declares in its `WindowSpec`
  that it uses Esc itself (games, editors); then the indicator names F11. The secure attention key
  (ADR-0025) works in every state.
* **Several apps at once.** Every window has its own size and its own buffers within the per-client
  budget of ADR-0020; the kernel starts each app from the Apps menu as its own process, not one
  launched app at a time.

## Alternatives considered

- **Retained widget objects with callbacks (GTK/Qt style).** Familiar, but in Rust it means shared
  mutable state (`Rc<RefCell<..>>`) or callbacks that cannot borrow the app, and a script binding has
  to mirror a whole object graph. Rejected.
- **Immediate mode (egui style).** The least code, but focus, stable widget identity and the semantic
  tree have to be reconstructed every frame, and PROPOSAL-GUI-API already rejected it for that reason.
  An immediate-mode `canvas` covers the cases where it shines (games, charts).
- **Adopt iced or egui as-is.** Both assume `std`, a windowing crate and (for iced) a GPU renderer, and
  their APIs would become our stability promise. We borrow iced's shape, not its code.
- **Bitmap font first, Cosmic Text later.** Smaller apps now, but a second text path to remove later
  and no non-Latin text in 0.7. John chose Cosmic Text from the start.
- **Our own translation format (TOML or a Rust table like the shell's).** Simpler to read, but it
  has no plural or gender rules a translator can write, and no translation platform reads it. Fluent
  costs a small reader now and nothing later.
- **gettext `.po` files.** Widely known, but plurals are one formula per file and messages are keyed by
  the English text, which breaks ADR-0006's stable IDs when the English wording changes.
- **Build the Rhai binding alongside.** Every change to an unfrozen API would be made twice. Rhai comes
  after the Rust API has carried real apps.

## Consequences and accepted drawbacks

- About 2.7 MB of text code in every app until shared libraries exist; acceptable for 0.7, measured on
  Toren before the 0.7 release.
- The diff and identity rules are toolkit code we own and must test well; a wrong identity loses focus
  or text being edited.
- The compositor needed a per-window size (section 8) before the calculator was usable; PR 441 shipped
  it in a shared 192 × 80 window, and per-window sizes followed in PR 451.
- `canvas` with explicit colours is the one place apps can ignore the theme; high-contrast themes rely on
  canvas apps using roles.
