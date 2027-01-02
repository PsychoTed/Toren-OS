# ADR-0031: Desktop shell: top bar, dock, start tree, window style, glass look and workspaces

- **Status:** Proposal. Supplemented by [ADR-0070](0070-apps-draw-their-own-header-the-system-is-gold.md) (title bars)
- **Implementation:** Style keys are validated and saved. High Contrast disables glass in the resolved snapshot. Floating frames use scaled corner masks and optional nine-slice shadows. Wallpaper glass is implemented for current panels, the start menu and opt-in ordinary title bars. The movable start button shows hover, press and menu visibility with an accent outline. Category hover, diagonal travel protection and entry focus are implemented. The icon dock follows saved pins and window state. Named theme files use the same style validation as live settings. Panel height and gradient fields are reserved and reported as unused. Overview and tray popups remain planned.
- **Type:** Architecture
- **Date:** 2026-12-17

## Context

The 0.5 desktop works (wallpaper, one bottom panel with Apps button and clock, terminal window,
movable and minimizable windows), but it has no visual direction. John's vision (two mockups,
2026-12-17) asks for:

- a clean, modern look with a little "Aero" glass, rounded window corners and thin scrollbars;
- the **Toren logo as start button**, opening a **tree** of Programs, Settings, Documents, Pictures and so on;
- a **dock** at the bottom with programs, and **tray icons (wifi, sound, battery) beside the clock**, as on
  Windows, not in the dock;
- **several virtual desktops** (workspaces), more of them than there are screens, and on connecting a
  screen a choice between **extending** and **cloning** the desktop.

The mockups are a mood board, not a spec. The large "Security Enclave" window in mockup 1 only shows
window styling; it is not a feature.

Fixed constraints from earlier decisions:

- The compositor draws with the **CPU** on a GOP/boot framebuffer. There is no GPU driver
  ([ADR-0022](0022-driver-strategy.md)), and today there is exactly one output, `primary`, with no EDID ID.
- Trusted surfaces (trust border, SAK view, powerbox, unlock prompt) have fixed colours and are drawn by
  the compositor ([ADR-0024](0024-window-decorations.md), [ADR-0025](0025-secure-attention-key-and-display-path.md),
  [ADR-0028](0028-settings-storage-and-themes.md) section 5).
- Layout lives in `desktop.*`, theme in `theme.*` ([ADR-0028](0028-settings-storage-and-themes.md));
  components are placed by `gui-control-server/src/components.rs` (PR 398: free placement as a fraction
  of the output in 1/10000, keys such as `desktop.primary.clock.position`).
- The first real machine is the **Surface Pro 2**: 1920x1080, Haswell dual-core ULV i5, 4 or 8 GB RAM,
  battery. One 1080p XRGB frame is 1920 x 1080 x 4 = 8,294,400 bytes (7.9 MiB).

## Decision

### 1. Default layout

```text
+--------------------------------------------------------------------+
| [logo]                    [CPU 4%|RAM 9%] [shield wifi vol bat] [21:37] |
|                                                                    |
|                         windows                                    |
|                                                                    |
|                     [term][files][edit] | [running]               |  dock
+--------------------------------------------------------------------+
```

- **No bars** (John, 2026-12-18, replacing the first top-bar draft): every piece is a **separate
  floating component** with its own small panel on the wallpaper, and each one can be moved on its own:
  the logo **start button**, the **usage** widget (CPU/RAM; placeholders until the compositor gets a
  statistics capability), the **tray**, the **clock** and the **dock**. A workspace indicator (section 6)
  will be one more component.
- **Default spots:** start button top left; usage, tray and clock in a row top right; the dock centred
  at the bottom. Top components sit 8 px from the edges and are 24 px tall. The dock is 32 px tall with a 4 px bottom gap.
- **Dock** (as wide as its content): pinned apps, then running windows that are not pinned. A line under
  an entry means "running". A longer bar and top stripe show focus. A split bar shows minimization. Click: launch, focus, or
  minimize if already focused. Later: a separator between pinned and running, and a dim mark for
  "running only on another workspace".
- All are ADR-0028 components, keys `desktop.primary.<component>.position` (`docked` = the default
  spot, or a free position as a fraction of the output). Dragging a component back over its default
  spot snaps it home. A saved `desktop.conf` keeps working; only the defaults changed.
- This is meant to be refined by use: John expects to try it and adjust.
- The work area (maximize, placement) excludes a 40 px row at the top and at the bottom (the default
  component spots). With `desktop.autohide = maximized` (issue #491) a maximized window fills the
  output and the components hide while it is on top; resting the pointer on an edge row shows that
  edge's components over the window (no reflow). A component moved elsewhere floats above windows.

### 2. Start button and tree menu

- The button shows the Toren logo (a build-time mask in the text colour). Click, or Super alone, opens the menu.
- The menu is a **two-level tree**, as in mockup 2: groups on the left, entries on the right. Default
  groups: **Programs**, **Games** and **Tools** (Toren's own and the installed programs together, by name, each
  with its icon; a group without programs is hidden), **Places** (Home,
  Documents, Pictures, Downloads, Music, Videos), **Settings**, then **Power** at the bottom (the existing
  trusted power view).
- Entries are **IDs only** (ADR-0028 section 6): app IDs from manifests, and well-known place IDs such
  as `place:documents`. A place entry opens the Files app at that place; **the menu never lists files**,
  because that would give the compositor a standing read grant to the user's data. "Recent documents"
  comes later through the powerbox.
- **Changed (John, 2026-12-31):** there was a group "Installed" and there were sub-groups by category. A few groups
  are easier to find in than many. A right click on a program, or the Menu key, offers "Move to" another group. Where the
  user has put a program counts, also after it is installed again, and wins over what its maker says ([ADR-0036](0036-app-manifests-and-the-apps-menu.md) section 4).
- The menu has the same height whatever it shows. Long groups scroll in it.
- The launcher schedules category changes on the compositor wait deadline. The
  user setting `menu.hover_delay_ms` accepts 150–250 ms and defaults to 200 ms.
  Travel inside the triangle between the last point in the active category
  and the list divider gets a two-delay grace period. Entering the list
  cancels the switch. Keys, clicks, wheel input and dismissal cancel pending
  hover. Hover cannot activate an entry or change a power confirmation.
- Keyboard: arrows, Enter, Esc, Home/End, Page Up/Page Down. A group with more entries than the screen holds scrolls (mouse wheel or keys; the selected entry stays in view) and shows a scroll bar. Type-to-search is a later step (command palette, `docs/GUI.md`).
- Content: `[component.apps_menu] groups = [...]`, each group `[menu_group.<id>] name = "...", items = [...]`.

### 3. Tray

- The tray is a row of **compositor-drawn** icons, each fed by a status service over IPC. Programs cannot
  add tray icons in the first version (no "tray spam", no fake system icons).
- An icon is shown only when its service exists. Order: security, network, sound, battery.
- **Security icon** first: it shows the hardware security tier (Full/Basic, ADR-0026) and opens the
  trusted security view. It uses fixed system colours, not the theme.
- Network, sound and battery icons wait for their services. Battery on the Surface needs ACPI control
  method battery (`_BST`), which needs an AML interpreter; the kernel has none today (`acpi.rs` only
  scans for `_S5_`). This is the gating item for a battery icon, not the drawing.

### 4. Window style

- **Rounded corners:** radius `theme.corner_radius` (already bounded by ADR-0028). The compositor
  precomputes one antialiased quarter-circle alpha mask per radius and scale (at most 16x16 bytes) and
  applies it to the four corners of each floating frame. Each mask stores one Q8 boundary
  per physical row (up to 128 bytes at 400%). The mask cuts the client's pixels too, so the
  desktop shows outside the arc ([ADR-0070](0070-apps-draw-their-own-header-the-system-is-gold.md) point 7).
  A system dialog's frame lies outside its pixels, with a narrow lining. Tiled and maximized windows stay square and shadowless.
  Fullscreen windows have no frame.
- **The trust border stays complete:** it follows the rounded outline and can never be cut away by the
  radius or covered by the client (ADR-0024). SAK stays square. The powerbox uses an opaque fixed 12 px radius and a 3 px stroke with no shadow.
- **Shadow:** a soft shadow drawn as a 9-slice from a precomputed alpha strip (a few KiB), never blurred
  per frame. Shadows can be turned off (`theme.window_shadow = false`).
- **Scrollbars:** a toolkit widget (`gui/`), thin (4 px) over the content, widening to 10 px on hover,
  colours from theme roles. Not a compositor feature.
- **Window translucency:** client content is **opaque by default**. An app may opt into a translucent
  background with alpha in its buffer (the compositor already blends alpha). The compositor must then
  redraw what is behind that window whenever it changes, which costs CPU, so this is per app, never a
  global "all windows 80 %" switch.

### 5. Glass look: blur once, not per frame

Real "Aero" glass blurs whatever is behind a surface every frame. On a CPU renderer that means
re-blurring every time anything behind the top bar, dock or menu changes; on the Surface that is battery
and lag. Instead:

- When the wallpaper is loaded or changed, the compositor makes **one blurred copy at quarter resolution**
  (480x270 for 1080p = about 0.5 MiB, instead of 7.9 MiB at full size): downscale, three-pass box blur.
  The cache uses one mapped scratch line for all six filter sweeps. Light, medium and
  strong use radii 2, 4 and 8 in the reduced image. Changes to strength rebuild it.
  Opacity, tint and palette changes reuse it. Disabling glass releases the mapping.
- A glass surface is filled with that copy (bilinear sample), then a tint (`theme.glass.tint`,
  default the theme's `surface`, at `theme.glass.opacity` percent, bounded 55 to 90), then content.
- Glass is used for the **top bar, dock, start menu, tray popups and the workspace overview**. Window
  title bars are opaque by default (`titlebars` is not in `theme.glass.surfaces`): a title bar showing the blurred
  wallpaper while it sits over another window looks wrong, and the user should opt into that.
- **Readability rule:** text on glass must meet WCAG AA (4.5:1). The settings service validates the style.
  The compositor checks all text roles used by each surface against the channel extrema
  of the blurred copy using the settings library. These bound even interpolated colours.
  It raises opacity up to 90%, then uses the opaque theme background if necessary.
  The start outline and dock and title focus marks require 3:1. Tray icons use
  the text role if the dim role falls below 3:1 against the chosen fill.
- **Trusted surfaces are never translucent.** Trust border, SAK view, powerbox, unlock prompt and the
  security tray view are opaque, fixed colours, always.
- High Contrast forces glass off.

**Glass is a user setting**, like every other part of the look (John, 2026-12-17). A theme file gives
the defaults in its `[glass]` section; the user overrides them in settings, and the settings service
validates them (ADR-0028). Values are integers and strings, since the settings format has no floats.

| Key | Values | Default |
|---|---|---|
| `theme.glass.mode` | `off` (plain `surface` colour), `wallpaper` (blurred-once copy above), `live` (CPU blur of what is really behind, where fast enough), `gpu` (reserved until a GPU path exists; behaves as `wallpaper` until then) | `wallpaper` |
| `theme.glass.tint` | colour | theme `surface` |
| `theme.glass.opacity` | tint opacity in percent, 55 to 90 (raised automatically if text would fail the readability rule) | 70 |
| `theme.glass.strength` | blur radius: `light`, `medium`, `strong` | `medium` |
| `theme.glass.surfaces` | any of `top_bar`, `dock`, `menu`, `overview`, `titlebars` | all but `titlebars` |

`live` on the CPU is opt-in and guarded: the compositor blurs only damaged glass regions at quarter
resolution, measures the time it takes, and if glass work exceeds 4 ms per frame on average over two
seconds it falls back to `wallpaper` for the session and says so in the settings view. Whether `live`
is usable at all on the Surface Pro 2 is measured in step 5; if it never is, the option stays hidden on
that machine rather than offered and slow.

`docs/THEMES.md` explains how users build their own theme, glass included.

### 6. Workspaces (virtual desktops)

- **One global pool** of workspaces, 1 to 16 (`desktop.workspaces.count`, default 4, optional
  `desktop.workspaces.names`). Each output shows **one** workspace at a time; a workspace is shown on at
  most one output (except in clone mode). The count is independent of the number of screens.
- Each workspace has its own window stack and focus. Components (top bar, dock) are global by default;
  per-workspace components (`docs/GUI.md` section 4) are later work.
- Keys (registered by the compositor; programs only ever get events, never these keystrokes):

  | Keys | Action |
  |---|---|
  | Super+1..9 | Show workspace N on the focused output (if it is visible on another output, the two swap) |
  | Super+Ctrl+Left/Right | Previous/next workspace on the focused output (no wrap by default) |
  | Super+Shift+1..9 | Move the focused window to workspace N |
  | Super+Tab | Overview of all workspaces |
  | Super (alone) | Start menu (unchanged) |

  None of these collide with the SAK (Ctrl+Alt+Del, Super+Esc) or Alt+Tab window switching.
- **Switching is instant** (no animation in the first version). Windows on hidden workspaces are not
  composited; their surfaces get the existing ADR-0020 "hidden" state (frames `discarded`), so a
  well-behaved client stops rendering. Hidden windows cost only the memory they already hold.
- **Overview (Super+Tab):** a glass full-screen view with one tile per workspace. Tiles are **static
  thumbnails** made when the overview opens, by downscaling each window's last buffer (the compositor may
  keep it, ADR-0020). Live tiles are optional later. Click or arrows + Enter picks a workspace;
  dragging a window to a tile moves it (later step).

### 7. Several screens: extend or clone

- When an output connects whose set of output IDs has **no saved arrangement**, the compositor shows a
  small system prompt on the new output: **Extend** (default), **Clone**, **Only this screen**. No answer
  in 15 seconds means Extend. The choice is saved per set of output IDs in `[display.<set-id>]`
  (`mode = "extend" | "clone" | "single"`, `primary = "<output-id>"`) and used silently next time,
  so docking and undocking a laptop restores the last arrangement.
- **Extend:** each output shows its own workspace from the pool.
- **Clone:** outputs show the same workspace. The compositor renders once at the smaller output's size
  and copies it (letterboxed) to the other, so cloning does not double the compositing cost.
- **Super+P** cycles the mode at any time (as on Windows).
- **This part is blocked on hardware:** the GOP framebuffer is a single output. Extend/clone needs a
  display driver with several outputs and EDID IDs. Until then the model and settings exist, and a QEMU
  test can fake a second output only once QEMU multi-head is reachable through a driver.
- **Before the set of outputs can change** (GUI-034): the protocol's list (`GetOutput`) is read one index at a time, so it
  needs a number that changes with the set, or an app can mix two sets. The compositor refuses an output whose `x + width` or
  `y + height` does not fit in the coordinates, or that overlaps another. An output's ID is never given to another one after
  it is gone. Each of these has a test in the change that brings the second output.

### 8. Settings keys (all validated by the settings service, ADR-0028)

```toml
[component.dock]       # dock = "bottom", pins = ["terminal", "files", "editor", "settings"], autohide = false
[component.tray]       # items = ["security", "network", "sound", "battery"]
[component.usage]      # items = ["cpu", "ram"]
[component.apps_menu]  # groups = ["programs", "places", "settings"]
# desktop.workspaces.count = 4, desktop.workspaces.names = ["Main", "Dev", "Test", "Media"]
# theme.glass.mode = "wallpaper", theme.glass.tint = "#1C2430", theme.glass.opacity = 70,
# theme.glass.strength = "medium", theme.glass.surfaces = ["top_bar", "dock", "menu", "overview"]
# theme.window_shadow = true
# [display.<set-id>] mode = "extend", primary = "<output-id>"
```

## Implementation plan

Small PRs, each with unit tests on the pure module and at least one QEMU case. Steps 1 to 7 need no new
hardware support. Each PR measures the release kernel (should not change: all of this is user space)
and the `gui-control-server` binary size.

1. **Top-edge docking + top bar.** `placement.rs` work area for top/bottom docks; move clock and logo
   button into a top bar; migrate defaults. QEMU: `layout-default` golden image; existing `apps-save`,
   `layout-seed`, `layout-clamped` stay green.
   *Done (2026-12-18, PRs 407 and the follow-up):* no bars; start button, usage, tray, clock and dock
   are separate components (`desktop.rs`, `dock.rs`, `tray.rs`), each saved with its own key and
   snapped home when dragged over its default spot. Windows stay between 40 px rows at the top and
   bottom (`placement::TOP_ROW`, `BOTTOM_ROW`). Until step 4 the four tray icons are drawn in a dim
   "no status" colour, which is the true state (no status services yet). The usage widget showed
   `CPU --  RAM --` until ABI 0.76; now it has the totals of `sys_info` kind 16 every second, and a click on it
   opens Performance or brings its window to the front. The existing QEMU pixel cases were
   moved to the new layout instead of a separate golden image; `layout-clamped` also restores a moved
   dock. The basic dock of step 3 (pinned terminal, running windows, click to launch, focus or
   minimize) came with this step; pins from `desktop.conf` are still open.
2. **Tree menu.** Pure `menu_tree.rs` (groups, IDs, keyboard navigation) + drawing; place entries open
   Files (or a "not installed" line until Files exists). QEMU: Super, arrows, Enter launches Terminal.
   *Part 1 (2026-12-18):* `menu_tree.rs` with the default tree (Settings holds Localisation and
   Appearance pages of a future Settings app), keyboard model and unit tests; labels are message IDs in
   `user/gui-control-server/i18n/`. *Part 2:* the tree replaces the flat menu (groups left, entries
   right, accent bar marks the selection, missing apps dimmed and "Not installed yet" when chosen; Super
   then Enter still launches Terminal; P/R stay as power shortcuts behind the confirmation). The build
   script compiles the `.ftl` files into static tables (the compositor has no heap) and the language
   follows `locale.language` live. The font gained the Latin-1 range (å, ä, ö, é, ü): +10.5 KiB.
3. **Dock.** Pins from `desktop.conf`, running indicators, click focus/minimize. QEMU: pin persisted
   across reboot, click launches, second click minimizes.
   *Network icon (2026-12-27):* before the framework, the icon shows the state of Wi-Fi and opens a trusted panel to
   choose a network (`wifi_view.rs`, [DRIVER_VM.md](../DRIVER_VM.md) "Wi-Fi"). *Sound icon (2026-12-28):* likewise, with the volume
   (`volume_view.rs`, [SOUND.md](../SOUND.md)).
4. **Tray framework + security icon.** Slot model, status-service interface, security tier icon opening
   the trusted view. QEMU: icon present, view opens, has fixed colours.
5. **Window style + glass.** Corner masks, 9-slice shadow, quarter-res blur at wallpaper load, tint,
   contrast check, `theme.glass.*` keys (`off` and `wallpaper`; `live` as its own later PR with the
   frame-time guard). Unit: blur and mask golden tests on small images. QEMU: golden
   image glass on/off, trust border intact at corners, SAK view opaque. Measure blur time and redraw
   time of the top bar with the existing timer instrumentation.
6. **Workspaces on one output.** Pure `workspaces.rs` (pool, current per output, move window), keys,
   top-bar indicator, hidden state to clients. QEMU: two windows on two workspaces, switch with
   Super+2/Super+1, check pixels and focus; Super+Shift+2 moves a window.
7. **Overview.** Static thumbnails, keyboard and mouse pick. QEMU: Super+Tab, Right, Enter switches.
8. **Extend/clone** (after a multi-output display driver): output IDs, prompt, `[display.*]` memory, Super+P.

Toolkit scrollbars are a separate `gui/` PR whenever an app needs scrolling (Files, settings).

## Cost notes for the Surface Pro 2

| Item | Memory | CPU |
|---|---|---|
| Blurred wallpaper copy (1/4 res) | 0.5 MiB at 1080p, 1.984 MiB at 4K | [4K QEMU measurements](../GUI-GLASS-4K.md) |
| Corner masks, shadow strip | a few KiB | four small blits per window per frame |
| Glass fill | none extra | bilinear sample + tint, only on damaged glass pixels |
| Hidden workspaces | none extra in the compositor | none (not composited, clients told they are hidden) |
| Overview thumbnails | 16 workspaces x 320x180x4 = about 3.5 MiB worst case, freed on close | one downscale per window when opened |
| Clone mode | one extra copy of the smaller frame | one copy per frame, no second composite |

The figures marked estimated are checked in the step that introduces them; a number that misses the
estimate by a lot goes back to John before the step merges.

## Alternatives considered

- **Live blur on the CPU as the default:** the real Aero look, but it re-blurs on every change behind a
  glass surface. Rejected as default; offered as the opt-in, guarded `live` mode instead.
- **Full-resolution blurred copy:** no visible gain over a bilinear-sampled quarter-res copy after blur,
  at 16 times the memory (7.9 MiB vs 0.5 MiB).
- **Glass title bars by default:** they show the wallpaper, not the window behind, which looks wrong when
  windows overlap. Opt-in instead.
- **Workspaces owned per output:** each screen keeps its own list. Simpler to explain, but a workspace
  cannot move between screens, which `docs/GUI.md` section 5 asks for. The global pool allows both.
- **Programs adding tray icons:** familiar, but invites clutter and fake system icons. Later, through a
  manifest permission and a separate, untrusted tray area.
- **One combined panel at the bottom (0.5 layout):** kept as an option via component docking, but the
  mockups and Windows habit put clock and tray at the top right.

## Consequences and accepted drawbacks

- The default glass is a fake: it shows the wallpaper, never the windows behind the bar or menu. On a busy
  desktop this is visible if you look for it. Accepted for the CPU renderer.
- Translucent app windows cost CPU, so they are per app and opt-in.
- Extend/clone and a battery icon wait on hardware support (multi-output display driver, AML), not on
  the desktop code.
- More compositor code in a process that also holds trusted drawing. The trusted parts (trust border,
  SAK view, power and security views) stay in separate modules with fixed colours and their own tests.

## Open questions for John

1. Should the workspace indicator sit in the top bar (mockup 1) or in the dock (mockup 2)? Proposal:
   top bar, next to the logo.
2. Default number of workspaces: 4? Named or numbered?
3. Should the dock show running apps from *all* workspaces (current proposal, dim dot) or only the
   current one?
4. Glass title bars: keep opt-in, or default on and accept the overlap look?
5. A simple slide animation for workspace switching once measured cheap, or always instant?
