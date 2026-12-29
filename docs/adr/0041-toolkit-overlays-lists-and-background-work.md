# ADR-0041: Toolkit overlays, scrolling lists and background work before the 1.0 freeze

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Implementation:** Partly built (2026-12-29): popup menus, and `list` with rows of one height. **Not built:** dialogs in the window, tooltips, combo boxes, submenus, `scroll` for other content, `Task::perform` and `Task::batch`.
- **Type:** Architecture
- **Supplements:** [ADR-0033](0033-app-toolkit-api.md) (sections 2–4)
- **Builds on:** [research/toolkit-gap-analysis.md](../research/toolkit-gap-analysis.md)
- **Date:** 2026-12-21

(ADR-0040 is reserved for the Rhai runner.)

## Context

The gap analysis compared `toren-gui` with iced 0.14, egui 0.36 and Slint. Most missing widgets can be
added after the 1.0 freeze without breaking anything, because `Role`, `Task` and the events are
`#[non_exhaustive]`. Three items cannot: if apps are written before they exist, adding them later
changes types or behaviour that apps already depend on.

1. **Overlays.** Menus, context menus, combo boxes, tooltips and modal dialogs all need something that
   draws above the view and takes pointer and keyboard first. Today the view is one tree placed in the
   window; there is no layer above it, so a region's actions are a row of buttons (GUI-104).
2. **Scrolling and long lists.** There is no `scroll`, the wheel reaches the backend
   (`PointerEvent::Wheel` in the protocol) but not the toolkit's `Pointer`, and every row of a list
   would be a full `Element` built on every rebuild. A file list with 10 000 entries rebuilds, lays out
   and resolves text for all of them after every message.
3. **Background work.** `App::update` returns a `Task` (`None`, `Close`, `Focus`, `Unfocus`,
   `FocusRegion`). Anything slow, such as `toren_app::data::read` or a service call, runs inside
   `update` and freezes the window. `Task` derives `PartialEq`/`Eq`, which a `Task` carrying a closure
   cannot keep, so removing those derives later is itself a breaking change.

Facts that limit the options (from ABI.md and API.md): at most 16 threads per process; no
wait-on-address, so no `Mutex`/`Condvar` (API.md kernel gap 2); no async IPC call (gap 7); the
`toren-app` window loop already runs a helper thread (the settings watcher) that signals the window's
notification, so "worker thread + notification bit" is a pattern that works today.

## Decision (proposed)

### 1. One overlay layer, described in the view, drawn inside the window first

Options:

| | What | For | Against |
|---|---|---|---|
| A | Overlays drawn by the toolkit inside the app's own window buffer, above the placed tree (egui, iced) | no protocol change; works now; deterministic golden tests | a popup cannot extend past the window edge; a combo near the bottom edge has to open upwards |
| B | Each popup is its own compositor surface (like Wayland `xdg_popup`) | popups can leave the window; compositor can place them per output | protocol work (surface parent, grab, dismiss), several buffers per app, the "several windows" item ADR-0033 keeps unstable |
| C | API describes overlays without saying where they are drawn; first implementation is A, B can replace it later | apps never change when B arrives | the API must not leak window coordinates |

**Recommendation: C.** John decided on 2026-12-21 that popups stay inside the window (option A) until 1.0. The API (all names provisional):

```rust
// anchored popup: opens next to the element it is attached to
button(Text::id("file-menu")).id("file").popup(
    menu(vec![item(Text::id("open"), Msg::Open), item(Text::id("quit"), Msg::Quit)]),
    Placement::Below,
)
// modal dialog: covers the whole window
column(..).modal(dialog(..), Msg::DialogDismissed)
// tooltip: shown by the toolkit after a hover delay, no app state
button(..).tooltip(Text::id("save-tip"))
```

Rules that every overlay follows (one implementation, not one per widget):

- **Stack.** Overlays form a stack in opening order. Only the top one gets keyboard input; pointer
  input outside it dismisses a popup (light dismiss) but not a modal.
- **Dismiss.** Esc closes the top overlay. A popup that the toolkit owns (menu, combo, context menu,
  tooltip) closes itself; one the app owns sends its `on_dismiss` message and stays until the view
  stops describing it.
- **Focus.** Opening moves focus into the overlay; Tab stays inside a modal (focus trap); closing
  returns focus to the element that opened it.
- **Placement.** `Placement::{Below, Above, Right, Left, AtPointer}` is a wish: the toolkit flips or
  shifts the popup to keep it inside the window (implementation A) or the output (B).
- **Semantics.** Overlays are nodes in the semantic tree with roles `Menu`, `MenuItem`, `Dialog`
  (with a `modal` state) and `Tooltip`, linked to the element that opened them.
- **Who owns "open".** Transient pop-ups that only show choices (menu, context menu, combo list,
  tooltip) are toolkit state, like iced's `pick_list`; the app only gets the chosen message. Dialogs
  are app state (they matter to the app's logic: "unsaved changes?"), shown while the view contains
  `.modal(..)`.

`on_secondary_press` stays; `.context_menu(menu(..))` on an element or canvas region is the new
shorthand that opens a menu `AtPointer` on the secondary press, Menu key or Shift+F10.

**Built so far (GUI-174, issue #762): popup menus.** `menu(vec![menu_item(text).keys(text).on_press(msg),
menu_separator()])`, attached with `.popup(..)` to a button and `.context_menu(..)` to a button, canvas or list. A list
has `.row_menu(..)` too, for the selected row, since "Rename" and "New folder" belong to different places in it. What
differs from the sketch above:

- There is one menu at a time and no stack: no submenus, combo boxes, dialogs or tooltips yet.
- `popup` takes no `Placement`: below the button, or where there is room.
- A secondary click beside an open menu opens the menu of what is under the pointer.
- The key that opened a menu or chose from it does nothing more until it is released.
- A menu does not scroll. One that is higher than the window is cut off.
- An app whose menu can be open should set `WindowSpec::uses_escape`, so that Esc in full screen closes the menu.

### 2. `scroll` and a virtual `list` whose rows are built on demand

**Scroll.** `scroll(content)` with a vertical (default) or horizontal direction. The offset is toolkit
state keyed by the element's `id`; `Task::ScrollTo(id, Position)` moves it. The wheel, the scrollbar,
PgUp/PgDn/Home/End while focus is inside, and "scroll the focused element into view" all work without
app code. The toolkit's `Pointer` gains `Wheel(i32)` (the protocol already carries it).

**List.** Options:

| | What | For | Against |
|---|---|---|---|
| A | `list(count, row)` with a uniform row height; only visible rows are built (egui `show_rows`) | O(visible) per rebuild, trivial scroll maths | rows of different height (mail previews) need option B |
| B | as A, with an estimated height and measured heights cached per row (Slint `ListView`) | variable rows | scrollbar jumps while heights are learned; more code |
| C | the app builds all rows as a `column` inside `scroll` | nothing new | does not scale; cannot be made lazy later without a new API |

**Recommendation: A now, with a signature that admits B later** (`.row_height(..)` uniform by default,
`.estimated_row_height(..)` added later without breaking anything). Rows carry a stable key
(`row_key(i) -> u64`) so focus and selection survive inserts and deletes. Selection is app state
(`on_select(index)`); the toolkit handles arrows, Home/End and PgUp/PgDn. The semantic tree gets a
`List` node with the total count and `ListItem` nodes with their index, so a screen reader knows the
set size even for rows that were never built. Table and tree views reuse this list with columns and
indentation; they are not separate engines.

**The row builder needs a lifetime.** A builder closure must read the app's state (`self.files[i]`),
but `view(&self) -> Element<Self::Message>` has no lifetime, so a closure stored in the element cannot
borrow `self`. Options:

- **(i)** `Element<'a, M>` and `fn view(&self) -> Element<'_, Self::Message>` (as iced does). General:
  also allows borrowed text later. Breaking now: every `view` signature (about 14 files in the tree, a
  mechanical change).
- **(ii)** A separate `App::row(&self, list: &'static str, index: usize) -> Element<M>` method. No
  lifetime, but one method for all lists of an app, dispatched by id.

**Recommendation: (i)**, done once before outside apps exist. Adding a lifetime after 1.0 would break
every app; (ii) works but becomes awkward with several lists and with tables.

**Built (2026-12-22, for the Files app):** the `Element` lifetime, `Pointer::Wheel`, `list` with
`Task::ScrollTo(id, row)`, and `.truncate()` for one-line text ending in "…". Choices made on the way:

- The list scrolls by **whole rows**, so no row is ever cut and nothing needs clipping. The wheel
  moves three rows a step.
- A row only shows something; widgets in it take no input. So rows need no key yet: focus is the
  list's, and the selection is a row number the app keeps. `row_key` comes with interactive rows.
- `on_activate` (double click within 500 ms, Enter) and `on_secondary` (secondary press, Menu key,
  Shift+F10) join `on_select`. One row can be selected; several is a later addition.
- `.row(..)` children with a fixed length keep that width, which makes columns.
- `scroll(content)` for other content and `.estimated_row_height(..)` are not built.

### 3. Background work: `Task::perform` on a small worker pool

Options:

| | What | For | Against |
|---|---|---|---|
| A | `Task::perform(job)`, `job: FnOnce() -> M + Send`, runs on a worker thread of `toren-app`; the result comes back through `update` | matches iced's `Task::perform` and Slint's `invoke_from_event_loop`; works with today's threads and notifications | needs `Send` clients; at most 16 threads per process |
| B | `async` tasks (futures) on an executor driven by the window's wait set | composes, cancels by dropping | needs a waker on `WaitSet` and async IPC (kernel gap 7); much larger |
| C | apps start their own threads | nothing in the toolkit | raw `thread_create`, no join, no `Mutex` yet: every app would reinvent the same unsafe glue |

**Recommendation: A.** Details:

- `Task` loses `PartialEq`/`Eq` (keeps `Debug`); add `Task::batch(Vec<Task>)` so "focus the list and
  start loading" is one return value. Both are breaking for nothing today except tests, which is why
  they belong before the freeze.
- **Contract (what apps may rely on):** `Task::perform` gives **no ordering and no serial-execution
  guarantee**. Jobs may run in parallel on a pool, finish in any order, and the number of workers is
  an implementation detail. A job that needs to follow another starts it from `update` when the
  first result arrives. Apps may still start their own threads for work that does not fit a job.
  Because of this contract, moving from one worker to a pool later is not a breaking change.
- **First implementation (temporary):** `toren-app` starts **one worker thread** lazily on the first
  `perform`. John (2026-12-21) does not want this kept: many apps benefit from real parallelism, so a
  pool sized from the CPU count (within the thread limit) is the planned follow-up. A finished job
  signals a bit on the window notification; the loop calls `update` with its message.
- **Keyed jobs.** `Task::perform_keyed(key, job)`: a newer job with the same key makes the older
  result be dropped (search as you type). Running jobs are not interrupted, only their results ignored.
- **Headless tests stay deterministic.** `Ui` keeps jobs in a queue; `Ui::run_tasks()` runs them
  inline, so a test decides when results arrive.
- **Thread safety.** Service clients used from jobs (`toren_app::data`, file and settings clients)
  must be safe to call from the worker; until wait-on-address exists, the worker owns its clients
  (no sharing with the UI thread) and the toolkit documents which calls are allowed in a job.
- **Progress streams** (`Task::run(|emit| ..)`, several messages per job, such as copy progress) are
  left for later behind `unstable-tasks`.

## Questions for John (all answered 2026-12-21)

1. ~~Popups inside the window for 1.0~~ **Decided (John, 2026-12-21):** yes. Option A behind API C
   until 1.0; a menu may not extend past the window edge until compositor popups (option B) exist.
2. ~~Lifetime on `Element`~~ **Decided (John, 2026-12-21):** yes, option (i), all apps' `view`
   signatures change now in one PR.
3. ~~Variable row heights~~ **Decided (John, 2026-12-21):** uniform height first; flexible row
   heights (option B, `.estimated_row_height(..)`) are a goal for after 1.0, added without a break.
4. ~~Worker count~~ **Decided (John, 2026-12-21):** start with one worker, explicitly temporary; the
   contract above (no ordering, no serial execution) keeps a later pool non-breaking.
5. ~~Combo and menu open state~~ **Decided (John, 2026-12-21):** owned by the toolkit; no
   `Task::OpenMenu`. The difference: with toolkit state, the app only sees the chosen item, and the
   toolkit opens menus on click, Enter, Alt/F10 and the Menu key. `Task::OpenMenu(id)` would only be
   needed to open a menu from app logic (an unusual shortcut); it can be added later without a break.

## Consequences

- Breaking changes are made **once, now**: `Element` lifetime, `Task` derives and `Task::batch`. In-tree
  apps (calculator, Echo Grid, Halo Deal, Ion Weave, powerbox) are migrated in the same PR.
- Menus, combo boxes, context menus, tooltips and dialogs become thin widgets on one overlay layer.
  GUI-104's "row of buttons" pattern becomes a fallback, not the recommendation.
- `scroll` and `list` together unblock tabs-with-long-content, the notes app, a file manager and the
  settings app.
- Not covered here: multi-line text editing, IME, clipboard (next ADR or ADR-0033 updates), and
  compositor-side popups (option B), which need their own protocol ADR.
- Implementation order: overlay layer + `scroll` + `Pointer::Wheel` → `list` → `Task` changes and the
  worker → menus, combo, dialog, tooltip on top.
