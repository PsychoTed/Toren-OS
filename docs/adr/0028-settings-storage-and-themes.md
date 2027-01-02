# ADR-0028: Settings storage, desktop content and themes

- **Status:** Decided (John, 2026-12-18), supplemented by [ADR-0038](0038-filesystem-layout-and-volume-names.md) (the System and User tiers move to the `config` volume) and [ADR-0070](0070-apps-draw-their-own-header-the-system-is-gold.md) (the reserved colour is gold, not cyan)
- **Implementation:** The service validates and persists ten role overrides and style keys. One numeric snapshot supplies live consumers. Batch updates validate one final state and commit in one rename. Invalid stored styles fall back to the selected base theme. Theme reset preserves unrelated settings. The compositor applies corner radius, shadow and wallpaper glass live. The compositor checks text and indicator contrast against the actual wallpaper bounds. The start button follows the resolved accent and radius. The per-user menu.hover_delay_ms preference is independent of theme and layout. The ordered desktop.dock.pins list is a user preference. The service exports, checks and applies named theme snapshots. The general endpoint lists saved IDs in pages and supports explicit replacement and deletion. New exports stop at 8 snapshots per user. The isolated theme reader returns validated candidates without saving. Public import and export await Powerbox integration.
- **Type:** Architecture
- **Supplements:** [ADR-0006](0006-i18n-and-events.md), [ADR-0016](0016-console-palette.md), [ADR-0019](0019-gui-in-user-mode.md), [ADR-0024](0024-window-decorations.md), [ADR-0027](0027-app-sandboxing-policy.md)
- **Related:** issue #339 (settings, app storage and permissions)
- **Date:** 2026-12-16 (desktop layout and wallpaper added 2026-12-17)

## Context

The desktop (panel, clock, launcher, windows) works, but every colour is a constant in
`user/gui-control-server` (`desktop.rs`, `display.rs`, `main.rs`), and nothing the user chooses survives
a reboot. Settings need a home before the 2027-01-01 "usable" goal and before installed apps exist.

Forces:

- **No global registry** (issue #339). One shared, writable database for every program is the classic
  way settings rot, leak between programs and break on update.
- **The user owns the data** (ADR-0014). Settings are user data: encrypted with the pool, covered by
  snapshots, exportable.
- **Some settings are needed before the pool is unlocked.** The passphrase prompt needs the right
  keyboard layout and language. A user with a Swedish layout who cannot type `å` in their passphrase
  is locked out of their own data.
- **Themes must not execute code** ([GUI.md](../GUI.md) section 3) and must not be able to imitate
  trusted surfaces (ADR-0024 trust border, ADR-0025 secure attention view).
- **Parsers are attack surface.** The compositor is in the trusted computing base for input and display
  and should not parse user-editable text.

## Decision

### 1. Three tiers of settings by when they are needed

| Tier | Where | Encrypted | Read by | Examples |
|---|---|---|---|---|
| **Boot** | `toren/boot.conf` on the boot (EFI system) partition, loaded by the bootloader as a boot module (the kernel needs no FAT driver) | No (integrity-checked) | Kernel console, unlock prompt, installer | Language, keyboard layout, console font scale, time zone, boot entry, security tier display |
| **System** | TFS volume `system`, `/settings/*.conf` | Yes | Settings service | Hostname, users, network, power, update policy, audit, installed apps list |
| **User** | TFS subtree `/users/<user>/settings/*.conf` in volume `system` | Yes | Settings service | Desktop, theme, panel, launcher pins, input repeat rate, accessibility, notifications, per-app grants |

The boot tier holds **only non-secret values that are needed before unlock**. It leaks the user's
language and layout to anyone who reads the disk; that is accepted and documented. When the user
changes language or layout after boot, the settings service writes both the system copy and
`boot.conf`, so the next boot, the terminal and the unlock prompt all agree. `boot.conf` has a fixed
size (512 bytes, padded with newlines), so it is rewritten in place over its own bytes and the FAT
never changes: neither the installer nor the settings service needs a FAT writer. A tampered `boot.conf`
can at worst give the wrong layout or language at the prompt; it never holds paths, code or keys.
It is covered by the measured/secure boot chain on the Full security tier (ADR-0026).

User settings live in the `system` volume, **not** in the `home` volume with the user's documents.
A program that the user grants `Documents` through the powerbox (ADR-0027) must not be able to change
the theme, launcher pins or permissions by editing a file.

Per-app settings live in the app's own data subtree (`/apps/<app-id>/`, ADR-0027 requirement 3), are
private to that app and are deleted with it. Apps never read system or user settings files directly;
they ask the settings service for the values they are allowed to see (language, theme roles, scale).

### 2. Namespaces: room for the whole OS from the start

Settings keys are dotted names with a typed schema owned by one component each:

```
boot.*            language, keymap, console scale, timezone        (boot tier)
locale.*          language, region, formats, units, fallback       (mirror of boot where shared)
input.*           keyboard layout/variants, repeat, pointer speed, touch
display.*         outputs, resolution, scale, night light
desktop.*         components (position, look, content), wallpaper, window placement, workspaces
theme.*           selected theme, per-role overrides, font, icon set
accessibility.*   high contrast, text scale, reduced motion, sticky keys
power.*           sleep, lid, battery thresholds
network.*         interfaces, per-app network grants (ADR-0027)
privacy.*         per-app grants, known-folder choices, audit view
sound.*           devices, volume, latency profile (ADR-0018)
update.*          channel, schedule, snapshot before update
users.*           accounts, roles (ADR-0014)
apps.<id>.*       manifest grants, autostart, shortcuts (approved by user)
```

A namespace is added by adding its schema; unknown keys are kept but ignored (forward compatibility),
invalid values fall back to the default and are reported, never fatal.

### 3. File format: a strict TOML subset

Settings and theme files are UTF-8 text in a strict subset of TOML: `[section]` headers,
`key = value`, values are string, integer, boolean, `"#RRGGBB"` colour or an array of these. No
includes, no expressions, no code. Limits: 64 KiB per file, 256 keys per section, 128 bytes per string except the 149-byte dock list.
The subset is readable and editable by hand and by ordinary TOML tools on other systems, and can be
parsed in `no_std` without dependencies.

Settings files hold **only values that differ from the default**. An update that changes a default
therefore reaches users who never touched that setting.

### 4. The settings service

One user-space process, `settings-service`, owns the settings files and the boot tier. It:

- parses and validates against the schema (parser bugs crash this process, not the compositor);
- serves typed values over IPC; the compositor receives a validated, fixed-layout binary theme
  record, never text;
- needs a capability per namespace to write; system namespaces are audited;
- notifies subscribers when a value changes (live apply, no restart);
- takes a TFS snapshot of the `system` volume when system settings are saved, so a bad change is
  undone with one action. Snapshot retention follows the TFS defaults.

### 5. Themes

A theme is a settings file in the `theme` namespace. It sets **colour roles**, not widget colours:

| Role | Default (`Toren Night`, = ADR-0016) | Used for |
|---|---|---|
| `background` | `#10141C` | Desktop background, window background |
| `surface` | `#1C2430` | Panel, menus |
| `surface_raised` | `#304258` | Window title bars, focused items |
| `text` | `#C8CCD4` | Normal text |
| `text_bright` | `#FFFFFF` | Headings, cursor |
| `text_dim` | `#6B7280` | Hints only (see consequences) |
| `accent` | `#56C8E8` | Focus, selection, logo |
| `ok` | `#5FD38D` | Prompt, success |
| `warning` | `#F2C14E` | Warnings |
| `error` | `#FF6B6B` | Errors |

Plus a default `wallpaper` (see section 6), `font`,
`corner_radius` and `panel_height` within fixed bounds.

*2026-12-25 (John):* a terminal is not a content window: people expect a file manager or a notes app
to be white and a terminal to be black. The terminal therefore has colours of its own,
`theme.terminal.*`. Without them a dark theme still colours the terminal, as before, and a light theme
leaves it the console's colours. See [THEMES.md](../THEMES.md#terminal-colours).

**Bundled themes** are compiled into the settings service (read-only, updated with the OS):

- **Toren Night**, the default. Values are exactly ADR-0016; that ADR still governs them.
- **Toren Day**, light: background `#F4F5F7`, surface `#FFFFFF`, surface_raised `#DBEAFE`,
  text `#1F2937`, bright `#111827`, dim `#4B5563`, accent `#155E75`, ok `#166534`, warning `#854D0E`,
  error `#B91C1C`. Every text role meets WCAG AA (4.5:1) on the background and on both surfaces.
- **High Contrast**, for accessibility: background and surface `#000000`, surface_raised `#00205C`,
  text and bright `#FFFFFF`, dim `#E0E0E0`, accent `#00FFFF`, ok `#00FF66`, warning `#FFE000`,
  error `#FF9999`; every role at least 7:1 on the background and on both surfaces.

The palettes live in `user/toren-settings/src/lib.rs`, whose unit test checks these contrast promises.
`surface_raised` in Toren Night is the focused title bar and Apps button colour the desktop has used
since 0.5.

**User themes**: the user selects a bundled theme and overrides any role (`theme.override.accent =
"#FF8800"`); a full custom theme can be saved under `/user/settings/themes/` and exported or
applied as one file. "Reset" removes the overrides and keeps named files.

The general settings endpoint accepts a bounded ID and operation (9) and
returns a fixed diagnostic report (10). The read and desktop endpoints deny
both named reads and writes. The service alone derives paths, validates the
64 KiB document, and publishes one revision after a successful change. The
active settings retain the base and style values, so removing the source
file cannot change the active desktop. See [THEMES.md](../THEMES.md).

**Trusted surfaces are not themable.** The trust border, trust-zone labels, the secure attention view,
the powerbox and the unlock prompt use fixed system colours (with a fixed high-contrast variant chosen
by `accessibility.high_contrast`). A theme can therefore never make an app window look like a system
dialog. The service rejects explicit colours with OKLab ΔE below 0.10 from the trusted accent. The bundled Night accent stays unchanged. System surfaces keep fixed colours and independent markers.

### 6. Desktop content and layout

The desktop is built from **components**: the panel, the Apps (start) button, the clock, the
launcher / program tree, and later widgets. Any component can be **floating** (placed anywhere) or
**docked** (to an edge or corner). Each component remembers three things in `desktop.*`:

| What | Stored as | Example |
|---|---|---|
| **Position** | Per output: anchor (`free`, an edge or a corner) plus an offset in logical pixels; for `free`, the centre point as a fraction of the output (0.0-1.0), so it survives a resolution change | `x = 0.02`, `y = 0.96` |
| **Look** | Size within the component's bounds, plus optional overrides of theme roles for this component only (for example a transparent panel) | `size = "small"`, `role.surface = "#00000000"` |
| **Content** | Component-specific, ordered lists of IDs: launcher pins, program-tree groups and their order, panel items, clock format | `pins = "terminal,calculator"` |

Files: `/users/<user>/settings/desktop.conf`, one `[component.<id>]` section per component instance
(the format in section 3 has no arrays of tables, so every instance has a stable ID such as
`apps_button` or `launcher_1`). Layouts are keyed by output ID; a component on an output that is not
connected is placed on the primary output, clamped to be fully visible.

Rules:

- **Only IDs, never paths or command lines**, in content. A program-tree entry names an app ID from a
  manifest; folders in the tree are user-named groups of app IDs, not file-system folders.
- **The compositor owns the live layout** and holds a write capability for the `desktop` namespace
  only. It sends the new layout to the settings service when a move or resize **ends** (drop), not on
  every pointer motion, so dragging causes one write, not hundreds.
- **Validation on load.** Positions are clamped on screen; a component may never cover a trust zone,
  the fullscreen indicator (ADR-0024) or the SAK view (ADR-0025). The Apps button must always be
  reachable: if a layout would hide it, it is reset to its default dock. Super still opens the menu.
- `desktop.layout_locked` prevents accidental moves; `settings reset desktop` restores the default
  layout. The default layout is the current one: panel docked at the bottom, Apps button left, clock right.
- Window placement memory per app (last size and position, per output) lives in the same file under
  `[window.<app-id>]`.

There is no "Desktop folder" of arbitrary files in the first version: a file on the desktop would be a
standing grant to the shell that reads it. A user-chosen Desktop folder can come later through the
powerbox.

#### Wallpaper (background image)

`desktop.wallpaper` overrides the theme's wallpaper. Kinds: `solid`, `gradient` (two colours,
vertical) and `image`, with mode `fill` (crop to cover, default), `fit`, `center`, `tile` or
`stretch`, and a fallback colour (the theme's `background`) shown while loading and on any error.

The theme's `wallpaper` is the base layer. Optional `wallpaper_overlay` is a PNG
with alpha, positioned by `overlay_anchor` (center or a corner) and sized by
`overlay_scale` (percentage of output height). Corner margins are 3% of
output height. The overlay preserves its aspect ratio and sits above the
panel. Compose both layers into one output-sized cache at startup and when
the output mode changes. Repaint blits the damaged part of that cache.

- **Formats:** PNG and JPEG first, using `zune-png` and `zune-jpeg` (MIT OR Apache-2.0 OR Zlib;
  their `std` feature is optional, so they build for `no_std` + `alloc`). Pin versions and record them
  in THIRD_PARTY_NOTICES.
- **Decoding never happens in the compositor.** A separate `image-decoder` process with no capabilities
  except one read handle to the image file and one memory object for output decodes and scales to the
  output size, and returns raw pixels in shared memory. A decoder bug or a hostile image crashes only
  that process; the compositor then shows the fallback colour.
- **Bundled files at startup:** a native launcher can give a process selected boot
  modules as read-only, non-transferable memory capabilities. Selection uses an
  exact, unique boot-module name and a caller-supplied byte limit. The launcher
  supplies each exact file length separately; the mapping is page-rounded with
  zero padding. The same mechanism can provide bundled fonts and icons.
- **Limits:** source at most 16384 x 16384 pixels and 64 MiB decoded; output buffer one per output
  (a 4K BGRA frame is about 33 MiB, inside the compositor's display arena).
- **The image is copied** into `/users/<user>/settings/wallpaper/` when chosen. The settings service then
  needs no standing access to Pictures, and deleting or moving the original does not break the desktop.
- **Bundled:** Toren Night may ship one default wallpaper. It must be our own work or CC0, so the
  license stays compatible with MIT/Apache-2.0. The image must leave text in `text` and `text_dim`
  readable on the panel.

### 7. Scope for the 2027-01-01 goal (first step, about two weeks)

1. `settings-service` with the TOML-subset parser, `desktop`, `theme`, `locale` and `input` schemas.
   Fuzzed parser; invalid file = defaults + log line, never a boot failure.
2. The three bundled themes. The compositor and terminal take every colour from the theme record;
   all colour constants in `gui-control-server` are removed. Solid, gradient and image wallpapers
   (image decoder process, section 6); the wallpaper can be built first, since it needs only the
   decoder and a settings value.
3. Storage: until the `system` volume exists, user settings live in a reserved
   `/.settings/` subtree of the current `home` volume that the shell's file commands do not expose.
   Moving it to `system` is a one-time migration in the same release that adds volumes for apps.
4. `boot.conf` with `language` and `keymap`, loaded as a Limine module and read by the kernel console
   and the shell; written by the installer (the settings service writes it once it can reach the boot
   partition).
5. Shell commands: `theme list | set <name> | reset`, `settings get | set | reset <key>`. Changes
   apply live through the change notification.
6. Tests: QEMU golden-image case per bundled theme, a persistence case (set theme, reboot, same
   theme), a corrupt-file case (fallback to Toren Night).

7. The desktop layout file: position, look and content for the panel, Apps button, clock and
   launcher, saved on drop and restored at boot; a persistence case moves the Apps button, reboots
   and checks the position.

#### Status (2026-12-18)

Done: the service with typed keys and a change watch (PR 375, 383, 385); the three bundled themes,
applied live by the compositor and the GUI terminal, with every desktop colour constant replaced by a
role (PR 414); `theme` and `settings` in the console shell and the GUI terminal; the desktop layout file
(item 7); `toren/boot.conf` written by the installer (the language and layout the install ran in) and
read by the kernel before the unlock prompt, the boot line winning; the persistence, live-apply and
corrupt-file cases check the theme on screen. Item 3 differs from the text above: settings live in
`/system/settings` and `/user/settings`, reachable only through the settings endpoint of the file
service (PR 368), not a hidden `/.settings/` subtree.

Open in this step: golden-image cases per theme (the cases check theme colours by sample, not whole
frames); the fuzzed parser; applying `input.repeat_delay_ms`.

*2026-12-24:* `input.keymap` and `locale.language` are chosen on the page Language and keyboard of the
Settings app, or with `keymap` and `lang` in a shell. Open windows follow both at once, and a shell
follows from its next line, when it also gives the layout to the kernel for the text console. Both are
`auto` until the user has chosen: then the boot line or `boot.conf` decides. The choice did not reach
`boot.conf`, so the unlock prompt kept the layout that the installation gave it.

*2026-12-28:* It does now, on a disk with the start menu of ADR-0058. The partition server changes one line of the file, and only `lang`, `keymap`,
`cards`, and since section 8 `threads` and `barrier` (the endpoint `block-conf`, docs/STORAGE_DRIVERS.md); the settings service has no access to the partition. `network.cards`
(ADR-0067) is kept only there, since nothing but the kernel reads it, before the disk is unlocked. Without such a disk it is `unknown` and
cannot be set.

#### Next steps (agreed with John, 2026-12-18)

- **A Settings window** in the GUI, next to the commands (both stay).
- **The GUI terminal runs the same `shell`**: a terminal emulator window with a console created for
  it, instead of a second command set in `tfs-client`.
- **Shortcuts are app IDs, never paths**: dock and launcher pins in `desktop.*`
  (`desktop.dock.pins = "terminal,calculator"`). Where an app lives (binary, icon, grants) belongs in
  a separate **app registry** of per-app manifests owned by the installer and launcher, not in
  settings; an app gets its data directory `/apps/<id>/` as a capability and never needs its own path.
- The dock stores one quoted comma-separated string in display order.
  Up to six distinct manifest IDs of 1–24 bytes plus five commas fit in
  149 bytes. An empty string clears the pins. Reset restores Terminal.
  The service skips unavailable IDs on load and leaves the original line
  intact across unrelated writes and theme resets. A returning app regains
  its position. Explicit writes require installed IDs.
- Settings IPC carries the same text without quotes for this key in Set,
  SetBatch and Get replies. A little-endian u32 byte count precedes the
  UTF-8 bytes with no padding. Other keys keep their four-byte values.
  Only local caches use indices. The number of installed apps no longer
  determines the wire capacity (GUI-155).
- Keys worth adding soon: `locale.clock_24h`, `locale.timezone`,
  `input.keymap`, `input.repeat_rate`, `display.scale`, `display.resolution`, `accessibility.text_scale`,
  `accessibility.reduced_motion`, `power.idle_sleep_min`.

Later, not in the first step: a Settings app with a GUI, more image formats, widgets, per-app settings volumes and manifests, the privacy /
permission views (ADR-0027), theme sharing, icon sets and fonts, per-workspace themes.

### 8. Protections

*2026-12-29 (John).* Some protections cost speed, or a network card. The user may choose, on the page Security in Settings,
and sees what each choice costs. They are four keys, kept only in `toren/boot.conf` as `network.cards` is:

| Key | In `boot.conf` | Values, the most protection first |
| --- | --- | --- |
| `security.threads` | `threads` | `one`, `apart`, `guard`, `shared`: what the two threads of a core may run at the same time. One thread rests; never two programs; a virtual machine, or a program that gave up system calls for good ([ADR-0063](0063-confining-chromiums-processes.md)), as Chromium does for web pages, never beside anything else; anything. `guard` is the default on every processor (John, 2026-12-29) |
| `security.barrier` | `barrier` | `on`, `off`: IBPB when the processor goes from one program to another |
| `security.branches` | `branches` | `all`, `guard`, `off`: from whom the kernel is protected against Spectre v2, on a processor that needs it done at each entry ([ADR-0076](0076-foreign-code-is-marked-by-toren.md)). `guard`, the default, means Linux and Windows programs and virtual machines |
| `updates.check` | bool | Whether Toren asks GitHub once a day if there is a newer version ([ADR-0058](0058-updates-without-erasing-the-disk.md), section 8). `false` by default |
| `network.cards` | `cards` | `shielded`, `all` |

No line, or a value that the kernel does not know, is as if nobody had chosen: `guard`, `on`, `guard` and `all`. The page asks the kernel which choices matter
on this processor, and for `threads` also if it can do all four (bit 19 of `sys_info`'s security record, [ADR-0075](0075-the-threads-of-a-core.md)). A choice that the
kernel does not follow cannot be made, so the page never promises what is not done.

The page also lists every protection against flaws of the processor (John, 2026-12-29), and says of each what the kernel says: this processor needs it and it is on, needs it but it is missing,
does it itself, or does not have the flaw. Page table isolation (Meltdown) and the clearing of buffers (`VERW`) are in the list without a choice.

**A choice applies at once** (John, 2026-12-29: no needless restarts). For other network cards the network restarts, and the page says so before the user saves ([ADR-0067](0067-lending-a-network-card-to-the-driver-vm.md)). The service first saves
the choice and then tells the kernel, with `protection_set` ([ADR-0075](0075-the-threads-of-a-core.md)). If the kernel does not take it, it still applies from the next start.
The page does not trust that it went well: it asks the kernel what holds now (`sys_info`), and says "now" only then.

**No program can take a protection away.** The settings service compares a wish with what is saved. More protection is saved at
once. If any part of the wish is less, the service saves nothing, answers `Asks`, and keeps the wish for two minutes. Then:

1. The user presses Ctrl+Alt+Del. The compositor asks the service over `settings-desktop`, which nobody else holds, what waits, and
   shows each change on a line of its own.
2. The user types the password, as for the unlock in [ADR-0064](0064-changing-system-files.md) section 3. `tfs-server` checks it
   (`SYSTEM_CHECK`), with the same waits after wrong ones, and opens nothing.
3. Only then the compositor tells the service that the user allowed exactly these changes. If another wish has come meanwhile, nothing is saved.

The 24 words take the password's place on a disk without one, and on a disk that is not encrypted a yes is enough. A text console without the desktop can only add protection;
the boot line can still say otherwise for one start.

What it does not cover: whoever controls the compositor, `tfs-server` or the settings service can answer for the user, and whoever
has the disk in hand can change `boot.conf`, which is not encrypted. Verified boot does not cover that file yet either.

The levels on the page (Locked, Recommended, Fast) are names for sets of these choices. They are worked out from the choices and never saved, so that
they cannot disagree.

## Alternatives considered

- **Global registry (Windows-style) or one shared dconf-style database:** one writable store for all
  programs; leaks, rot and update breakage. Rejected by issue #339.
- **Each program reads `~/.config` files directly (classic Linux):** any program with home access can
  change any other program's settings. Kept only as a virtual view for Linux programs (ADR-0017, ADR-0027).
- **Binary settings format:** smaller and faster, but not repairable by hand from the terminal when
  the GUI is broken. Rejected; the binary form exists only on the IPC wire to the compositor.
- **Compositor parses the theme itself:** fewer processes, but puts a text parser into the display and
  input TCB. Rejected.
- **All settings encrypted, including language and layout:** the unlock prompt would then not know the
  layout of the passphrase it is asking for. Rejected; the boot tier is the minimal exception.
- **Themes as scripts (Rhai) or CSS:** more expressive, but executes code or needs a large engine, and
  makes the trusted-surface rule hard to enforce. Rejected for now; a declarative subset may grow later.

## Consequences and accepted drawbacks

- Another user-space process and an IPC protocol to maintain; the compositor depends on it, so it must
  start with built-in Toren Night if the service is absent or crashes.
- `boot.conf` is readable without the passphrase and reveals language, layout and time zone.
- The default theme keeps ADR-0016's `text_dim` (`#6B7280`), which is 3.8:1 on the background and
  fails WCAG AA for body text. It is allowed only for hints; Toren Day and High Contrast fix it.
  Changing the default needs a new ADR that supersedes ADR-0016, as that ADR requires.
- The temporary `/.settings/` subtree in `home` must be migrated once the `system` volume exists.
- Locking trusted surfaces to fixed colours limits how far themes can go. That is intentional.
