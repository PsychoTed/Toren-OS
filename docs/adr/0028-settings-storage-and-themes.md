# ADR-0028: Settings storage, desktop content and themes

- **Status:** Proposal
- **Type:** Architecture
- **Supplements:** [ADR-0006](0006-i18n-and-events.md), [ADR-0016](0016-console-palette.md), [ADR-0019](0019-gui-in-user-mode.md), [ADR-0024](0024-window-decorations.md), [ADR-0027](0027-app-sandboxing-policy.md)
- **Related:** issue #339 (settings, app storage and permissions)
- **Date:** 2026-12-16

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
`boot.conf`, so the next boot, the terminal and the unlock prompt all agree. A tampered `boot.conf`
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
desktop.*         wallpaper, panel position, clock format, launcher pins, workspaces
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
includes, no expressions, no code. Limits: 64 KiB per file, 256 keys per section, 128 bytes per string.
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
| `background` | `#10141C` | Desktop background, terminal background |
| `surface` | `#1C2430` | Panel, menus |
| `surface_raised` | `#242E3C` | Window title bars, focused items |
| `text` | `#C8CCD4` | Normal text |
| `text_bright` | `#FFFFFF` | Headings, cursor |
| `text_dim` | `#6B7280` | Hints only (see consequences) |
| `accent` | `#56C8E8` | Focus, selection, logo |
| `ok` | `#5FD38D` | Prompt, success |
| `warning` | `#F2C14E` | Warnings |
| `error` | `#FF6B6B` | Errors |

Plus `wallpaper` (solid colour, vertical gradient of two colours, or later an image), `font`,
`corner_radius` and `panel_height` within fixed bounds.

**Bundled themes** are compiled into the settings service (read-only, updated with the OS):

- **Toren Night**, the default. Values are exactly ADR-0016; that ADR still governs them.
- **Toren Day**, light: background `#F4F5F7`, text `#1F2937`, dim `#4B5563`, accent `#0E7490`,
  ok `#15803D`, warning `#A16207`, error `#B91C1C`. Every text role meets WCAG AA (4.5:1) on its background.
- **High Contrast**, for accessibility: black/white with saturated accents, every role at least 7:1.

**User themes**: the user selects a bundled theme and overrides any role (`theme.override.accent =
"#FF8800"`); a full custom theme can be saved under `/users/<user>/settings/themes/` and exported or
imported as one file. "Reset" removes the overrides.

**Trusted surfaces are not themable.** The trust border, trust-zone labels, the secure attention view,
the powerbox and the unlock prompt use fixed system colours (with a fixed high-contrast variant chosen
by `accessibility.high_contrast`). A theme can therefore never make an app window look like a system
dialog. The compositor clamps theme colours that come too close to trust-zone colours.

### 6. Desktop content

`desktop.*` holds what is on the desktop: panel position and items (Apps button, clock format),
launcher pins (app IDs from manifests, never paths or command lines), workspace count, and window
placement memory per app. There is no "Desktop folder" of arbitrary files in the first version: a file
on the desktop would be a standing grant to the shell that reads it. A user-chosen Desktop folder can
come later through the powerbox.

### 7. Scope for the 2027-01-01 goal (first step, about two weeks)

1. `settings-service` with the TOML-subset parser, `desktop`, `theme`, `locale` and `input` schemas.
   Fuzzed parser; invalid file = defaults + log line, never a boot failure.
2. The three bundled themes. The compositor and terminal take every colour from the theme record;
   all colour constants in `gui-control-server` are removed. Solid and gradient wallpapers.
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

Later, not in the first step: a Settings app with a GUI, image wallpapers (decoded in a separate
sandboxed process, never in the compositor), per-app settings volumes and manifests, the privacy /
permission views (ADR-0027), theme sharing, icon sets and fonts, per-workspace themes.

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
