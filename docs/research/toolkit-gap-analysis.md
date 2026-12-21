# Toolkit gap analysis: what `toren-gui` needs before 1.0

Status: research note (2026-12-21). Nothing here is built or decided; it is input for the 1.0 plan in
[ADR-0033](../adr/0033-app-toolkit-api.md) section 4. Its purpose is to find the missing pieces up front
instead of discovering them one app at a time.

## Method

- **Toren side:** only the public surface: the `toren_gui::app` rustdoc ("What exists"),
  [API.md](../API.md) ("GUI and input") and ADR-0033 sections 2 and 3, on `main` as of 2026-12-21.
- **Other toolkits:** their current public documentation, read on 2026-12-21, not memory:
  - **iced 0.14.0** (latest on docs.rs; release notes add IME, `Animation`, `table`, headless tests),
  - **egui 0.36.0** (latest release; widgets in `egui`, tables and date picker in `egui_extras`),
  - **Slint** "latest" docs (1.17 released June 2026: `DragArea`/`DropArea`, `Tooltip`, `RadioGroup`).
  GTK4 and Qt widget catalogues were used only as a sanity check of what a desktop expects; no GPL or
  LGPL code was read.
- Only what ships **in the toolkit itself** counts as "yes". Third-party add-ons (iced_aw, egui_dock,
  egui_dnd) are noted as "add-on", because Toren apps cannot assume a crate ecosystem.

Legend: **yes** = in the toolkit; **partial** = exists with a limit that matters; **add-on** = only in a
separate crate; **no** = not offered. Priority is for Toren 1.0: **must** = an ordinary app
(notes, files, settings, mail, a game) gets stuck without it, or adding it later would break the API;
**should** = expected by 1.0 but can be added without breaking anything; **later** = after 1.0 or stays
behind an `unstable-` feature.

## Widgets

| Item | iced 0.14 | egui 0.36 | Slint | Toren today | 1.0 |
|---|---|---|---|---|---|
| Single-line text input | yes `text_input` | yes `TextEdit::singleline` | yes `LineEdit` | no (planned 0.7) | must |
| Multi-line text editor (selection, undo/redo) | yes `text_editor` | yes `TextEdit::multiline` | yes `TextEdit` | no (`unstable`, notes app) | must |
| Scroll container + wheel | yes `scrollable` | yes `ScrollArea` | yes `ScrollView` | no (wheel not delivered to widgets) | must |
| List with virtualisation (only visible rows built) | partial (`lazy`, `keyed_column`; no virtual list) | yes `ScrollArea::show_rows` | yes `ListView` | no | must |
| Tabs | add-on | add-on (egui_dock) | yes `TabWidget` | no (planned 0.7) | must |
| Menu bar | add-on | yes `menu` | yes `MenuBar` | no (`unstable` popups) | must |
| Context menu | add-on | yes `context_menu` | yes `ContextMenuArea` | partial: `on_secondary_press` message only, no popup | must |
| Drop-down / combo box | yes `pick_list`, `combo_box` | yes `ComboBox` | yes `ComboBox` | no | must |
| Overlay / stack (base for popups and dialogs) | yes `stack`, `float`, `pin` | yes (`Area`, layers) | yes (`PopupWindow`) | no (planned `stack`) | must |
| Radio group / toggle switch | yes `radio`, `toggler` | yes `radio`, checkbox | yes `RadioGroup`, `Switch` | partial: `checkbox` only | should |
| Slider | yes `slider`, `vertical_slider` | yes `Slider` | yes `Slider` | no | should |
| Progress bar / spinner | yes `progress_bar` | yes `ProgressBar`, `Spinner` | yes `ProgressIndicator`, `Spinner` | no | should |
| Spin box (numeric input) | add-on | yes `DragValue` | yes `SpinBox` | no | should |
| Tooltip | yes `tooltip` | yes `on_hover_text` | yes `Tooltip` (1.17) | no | should |
| Image widget (outside canvas) | yes `image`, `svg` | yes `Image` | yes `Image` | partial: only inside `canvas` | should |
| Table (columns, header, sort, resize) | yes `table` (new in 0.14) | yes `egui_extras::TableBuilder` | yes `StandardTableView` | no (canvas `Cell` role only) | should |
| Split pane (resizable) | yes `pane_grid` | yes (resizable panels) | no | no | should |
| Tree view | no | partial (`CollapsingHeader`) | no | no | should (files, settings) |
| Group box / separator | partial (`container`, `rule`) | yes (`group`, `separator`) | yes `GroupBox` | no | should |
| Date / time picker | add-on | yes (`egui_extras::DatePickerButton`) | yes `DatePickerPopup`, `TimePickerPopup` | no | later (needs full wall clock, API.md gap 4) |
| Rich text / markdown | yes `markdown`, rich text | yes `LayoutJob` | yes `StyledText` | no | later |
| Custom widget trait | yes (`advanced::Widget`) | yes (`Widget`, `BoxedWidget`) | yes (components) | no (`canvas` instead; trait `unstable`) | later, but see API risk below |

## Non-widget essentials

| Item | iced 0.14 | egui 0.36 | Slint | Toren today | 1.0 |
|---|---|---|---|---|---|
| Focus and keyboard navigation | partial (focus operations) | yes (Tab) | yes (`FocusScope`, Tab) | yes: Tab/Shift+Tab, arrows in canvas regions, `Task::Focus` | must: define order inside lists, tabs, menus and dialogs (focus trap, Esc) |
| Keyboard shortcuts shown in menus (accelerators) | partial (subscriptions) | yes (`KeyboardShortcut`) | partial | partial: raw `App::key` | should |
| IME (pre-edit, commit, candidate position) | yes (`InputMethod`, new in 0.14) | yes | yes | no (service missing) | must in the API (pre-edit events in `text_input`), the IME service may come later |
| Clipboard | yes (`clipboard::read/write`, primary) | yes (text, images) | partial (inside text widgets) | no (service missing) | must (text); other formats should |
| Drag and drop inside the app | partial (no generic DnD) | yes (`dnd_drag_source`, `dnd_drop_zone`) | yes `DragArea`/`DropArea` (1.17, in-app only) | partial: pointer capture inside one `canvas` | should |
| Drag and drop between apps / files | partial (file drop events) | yes (dropped files) | no (waits on winit) | no | later (needs a powerbox-style capability grant) |
| Accessibility roles and tree | no (not in 0.14 docs) | yes (AccessKit) | yes (AccessKit) | partial: own `SemanticRole` (9 roles), tree readable in tests; no transport (GUI-043) | must: a role and state for every 1.0 widget; transport should |
| Theming | yes (`Theme`, `Palette`) | yes (`Visuals`, `Style`) | yes (styles, `Palette`) | yes: theme roles, live update | should: high-contrast and text-size scaling |
| Animations / transitions | yes (`Animation`, easing) | yes (`animate_bool`, `animate_value`) | yes (declarative `animate`) | partial: `App::timers` only | later (`unstable`); respect a reduced-motion setting |
| Timers | yes (`time::every`) | yes (`request_repaint_after`) | yes (`Timer`) | yes: `every`, `stopwatch`, `after` | done |
| Background work (result arrives as a message) | yes (`Task::perform`) | partial (threads + repaint) | yes (`invoke_from_event_loop`) | no: `Task` has no async/command variant | must (API shape); needs async IPC or threads (API.md kernel gaps 2 and 7) |
| Modal dialogs (confirm, message, error) | partial (build with `stack`) | yes (`Modal`) | yes (`Dialog`, `StandardButton`) | no; close-with-unsaved-work exists, file dialogs via powerbox exist | must |
| Desktop notifications | no | no | no | no (service missing) | should (service + small API) |
| Multiple windows per app | yes (`daemon`, `window::Id`) | yes (viewports) | yes | no (`unstable`) | later; popups drawn inside the window are enough for 1.0 |
| DPI / scale | yes | yes | yes | yes: logical pixels, scale in percent | done; per-output change while running should |
| Pointer cursor shape (I-beam, resize, hand) | yes (`mouse::Interaction`) | yes (`CursorIcon`) | yes (`mouse-cursor`) | no (needs protocol op) | should |
| Headless / golden tests | yes (headless mode, new in 0.14) | partial (egui_kittest) | yes (testing backend, MCP inspector) | yes: headless `Ui`, semantic tree, golden images | done |

## API risks (things that break the API if added late)

These matter more than the widget count, because ADR-0033 freezes the API at 1.0:

1. **Overlay layer.** Menus, combo boxes, tooltips, context menus and modal dialogs all need an element
   that draws above the tree and takes focus and pointer first. Decide the `stack`/popup model once,
   before the first of these widgets, not per widget.
2. **Background work in `Task`.** Today `update` can only return `None/Close/Focus/...`. Loading a file
   or talking to a service blocks the UI. iced's `Task::perform` and Slint's `invoke_from_event_loop`
   show the shape: a task whose result comes back as a `Message`. Adding a variant later is allowed
   (`#[non_exhaustive]`), but apps written without it will block, so it should exist before outside
   apps are written.
3. **Text input events.** `text_input` must take IME pre-edit and commit and clipboard paste from day
   one, even if the IME service comes later; otherwise its event model changes after the freeze.
4. **Virtualised lists.** A list API that builds every row as an `Element` cannot be made lazy without
   a new API. Define it as "row count + a function that builds row `i`" (egui `show_rows`, Slint
   models) from the start.
5. **Roles and states.** `SemanticRole` is `#[non_exhaustive]`, so new roles are not breaking; but
   each new widget must add its role (list item, tab, menu item, slider with value, text field with
   selection) in the same PR, or the 1.0 tree will have holes that need a later redesign of states.

## Suggested order

1. Overlay/popup model + `scroll` with the wheel + virtualised `list` (unblocks almost everything).
2. `text_input` with IME/clipboard hooks, then the clipboard service (text).
3. `tabs`, menu bar and context menu, combo box, modal dialog.
4. Background-work task; slider, progress, radio/switch, spin box, tooltip, image, cursor shapes.
5. Table, tree, split pane; notifications service; in-app drag and drop.

Everything in the "later" rows can stay behind `unstable-` features without blocking 1.0.

## Sources

- iced 0.14.0 item list: <https://docs.rs/iced/latest/iced/all.html>; release notes:
  <https://github.com/iced-rs/iced/releases>
- egui 0.36.0 release: <https://newreleases.io/project/github/emilk/egui/release/0.36.0>; changelog:
  <https://github.com/emilk/egui/blob/master/CHANGELOG.md>
- Slint std-widgets: <https://docs.slint.dev/latest/docs/slint/reference/std-widgets/views/standardtableview/>;
  1.17 release: <https://slint.dev/blog/slint-1.17-released>; drag and drop:
  <https://docs.slint.dev/latest/docs/slint/guide/development/drag-and-drop/>
