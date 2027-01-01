# How to build your own theme

**Status:** guide for the design in [ADR-0028](adr/0028-settings-storage-and-themes.md) (themes) and
[ADR-0031](adr/0031-desktop-shell-layout-glass-and-workspaces.md) (glass, window style).
The GUI terminal can select a bundled theme, override any of its ten colour roles, give the terminal its own colours and
store style preferences. Colours apply live. Disk-backed settings survive a reboot.
A RAM-only session loses its settings at shutdown.

See the [theme handoff](THEME_HANDOFF.md) for implementation status and remaining Powerbox work.

## Try it now

```text
theme set day
settings set theme.override.accent "#123456"
settings get theme.override.accent
settings reset theme.override.accent
theme reset
```

Use `settings set key=value key=value` for one atomic update of up to 27 distinct
keys in the same scope. The service checks the final combination before saving.
Colour roles can omit `theme.override.` in this form so a complete palette fits
the interactive line. For example, to switch all ten roles to black on white, run

```text
settings set background=#FFFFFF surface=#FFFFFF surface_raised=#FFFFFF text=#000000 text_bright=#000000 text_dim=#000000 accent=#000000 ok=#000000 warning=#000000 error=#000000
```

If a stored style fails validation, the service logs the failure and uses the selected
base theme with default styles. Other settings remain available. The next successful
write to that file removes the invalid style group.

A single-key reset restores inheritance. Switching themes retains overrides, so the service
rejects a switch if the resulting colours fail contrast. `theme reset` restores Night and
all known theme defaults in one write. It preserves display scale, desktop layout and other
preferences. Use `settings list` to see the stored values.

The [settings table](../user/README.md#desktop-settings-service) gives the complete style ranges.
For example, `settings set theme.glass.surfaces ["dock","menu"]` selects two surfaces.
Use no spaces in the list at the shell.

### Terminal colours

The terminal has colours of its own, so white windows do not make it white.
`theme.terminal.colors` says where they come from:

- `auto` (default): a dark theme colours the terminal too. In a light theme, one whose
  `background` is lighter than its `text`, the terminal keeps the colours of the text console.
- `theme`: always the theme's colours, also when they are light.
- `console`: always the colours of the text console (ADR-0016).

`theme.terminal.background`, `text`, `text_bright`, `text_dim`, `accent`, `ok`, `warning` and
`error` replace one colour each. For example, a black terminal among the white windows of Day:

```text
theme set day
settings set theme.terminal.background "#000000"
```

To have the terminal light as well, use `settings set theme.terminal.colors theme`.
High Contrast always reaches the terminal, whatever `colors` says.

### Window shape

Floating windows start with a 12 px corner radius and a soft shadow. Both settings
apply immediately. Try square corners and no shadow, then restore the defaults.

```text
settings set theme.corner_radius=0 theme.window_shadow=false
settings reset theme.corner_radius
settings reset theme.window_shadow
```

The radius is in logical pixels (0–16). An app's own pixels end at the round
corner too, and the desktop shows outside it. Maximized and tiled windows have straight
edges and no shadow. Full screen has no frame. The trusted file picker has a fixed outline
around all of its content, and no shadow. Secure attention stays square and opaque.

### Start button

The logo uses the contrast-checked `text` role. It stays inside the existing 40 × 24 logical pixel drag and click target.
The button uses the configured corner radius, up to 8 px, and the `top_bar` glass selection.
The accent outline is one logical pixel on hover, three while pressing and
two while the menu is open. Keyboard and pointer activation share the same
open state. High Contrast keeps the outline on a solid background.

### Start menu

Open the menu with Super or the logo. Hover over a category to see its
entries. Moving diagonally towards the list gives you extra time to cross
other categories. Clicking a category or using the arrow keys switches
immediately. Moving over an entry highlights it. Click or press Enter to
activate it. Escape dismisses the menu.

Use `settings set menu.hover_delay_ms 200` to change the delay for the next
hover. The range is 150–250 milliseconds and the default is 200. This is
a user preference preserved by theme reset. It lasts across reboots on an
installed system and for the current session when running from RAM.

### Dock

Terminal is pinned by default. Right click an entry to pin its program, to
unpin it or to close its window; the Apps menu pins too. Toren's own apps are
in a setting, up to eleven by ID, in display order. Installed Linux and Windows
programs come after them (ADR-0036 section 4). Use the compact list syntax
without spaces in the shell.

```text
settings set desktop.dock.pins calculator,terminal,echo-grid,halo-deal,ion-weave
settings get desktop.dock.pins
settings set desktop.dock.pins ""
settings reset desktop.dock.pins
```

The empty list keeps only running windows. Reset restores Terminal. Changes
apply live, independently of theme and panel position. An unavailable ID
stored by an earlier image stays in the file but is skipped until installed.

Click an idle pin to launch. A running window occupies its app's pin, and
additional instances follow in window order. A short accent line means
running, a long one with a top stripe means focused, and a split line means
minimized. Click a focused window to minimize it and click again to restore.
Drag the dock to move it like the other desktop components.

### Wallpaper glass

The launcher button, clock panel, usage panel, tray, dock and start menu use
a blurred copy of the wallpaper. Windows behind them never enter the copy.
Title bars are opaque by default. To include them, try

```text
settings set theme.glass.surfaces ["top_bar","dock","menu","titlebars"]
settings set theme.glass.strength strong
settings set theme.glass.tint "#182430"
settings set theme.glass.opacity 75
settings set theme.glass.mode off
settings set theme.glass.mode wallpaper
```

The strength selects a radius of 2, 4 or 8 pixels on the quarter-size image for
`light`, `medium` or `strong`. The tint defaults to the theme surface. The compositor
can increase opacity from the selected value up to 90% to keep the text readable.
If that fails, the surface stays opaque. High Contrast and a missing wallpaper
also give opaque surfaces. These fallbacks preserve your settings. The security
views and the trusted file picker are always opaque. Overview is a reserved
surface for future use.

The start outline and the two-pixel focus stripes on the dock and ordinary
glass titles require at least 3:1 contrast. Tray icons switch from `text_dim`
to `text` when needed to reach 3:1. Menu accent text still requires 4.5:1.

Ordinary window titles follow the selected colours. The pointer and the
double arrows for resizing use a bright text core and a background outline. Their shapes and size
belong to the system: a theme cannot replace them. Missing apps use a
blend of the text and dim text roles for readable labels on raised menus. Trusted window
decorations, secure attention and the close prompt keep their fixed colours in every theme.
Trusted window bodies also keep a fixed background while waiting for a frame and along scaling seams.

If a theme leaves the desktop hard to use, press **Ctrl+Alt+Del** (or Super+Esc) and then **T**, or
click **Reset appearance**. It does the same as `theme reset`, on a screen no theme can change.

## Save, check and apply a theme

Use the serial shell or the GUI terminal. For example, save your current
settings, test a clean copy of Day and return to your original settings.

```text
theme export my-desktop
theme export day test-day
theme check test-day
theme set test-day
theme set my-desktop
```

- `theme export <id>` saves the current base and all style settings.
  Give a base before the ID to start from `night`, `day` or `high-contrast`
  without current overrides. Export refuses to overwrite an existing file.
- IDs are 1–32 lowercase ASCII letters, digits or hyphens. The three
  bundled names are reserved. Supply the ID without a path or extension.
  Only the settings service accesses `/user/settings/themes/<id>.conf`.
- `theme check <id>` leaves the desktop untouched. It reports the first
  invalid line, clamped keys, unused fields, reserved colours or the failing
  foreground/background pairs. Fix a reserved colour before checking contrast.
- `theme set <id>` applies a valid file in one settings transaction. Missing
  fields take their base defaults. A rejected file leaves current settings
  unchanged. The saved settings are a snapshot. Reapply after editing.
- `theme try <id>` shows a saved or bundled theme for 15 seconds without saving
  it. The desktop asks **Keep this look?**: click **Keep** or press Super+K to
  save it, **Go back** to end it now. Without an answer the saved look returns,
  also after a crash or restart. A bundled theme is tried without your overrides.
- `theme list` marks the active bundled base and lists saved snapshot IDs.
  Even unreadable snapshots appear because the service lists names only.
- `theme replace <id>` atomically replaces an existing snapshot with the
  current base and style settings. A missing ID is an error.
- `theme delete <id>` removes the saved file. The applied settings stay
  in effect. The ID becomes available again.
- Each user can save up to 8 snapshots. Existing collections above the
  limit remain accessible. Delete files to get below 8 before exporting
  a new ID. Replacement is allowed at the limit.
- `theme reset` restores Night and clears overrides. Saved files remain
  available. To revise a theme, apply it, use `settings set`, then run
  `theme replace <id>`. General file commands cannot edit private settings.

## What a theme file looks like

A theme is a plain text file in a strict TOML subset: `[section]` headers and `key = value`, where a
value is a string, an integer, `true`/`false`, a colour `"#RRGGBB"`, or a
list of these. No includes, no expressions, no code: a theme can never run anything. Limits: 64 KiB per
file, 128 bytes per string. Use UTF-8, one assignment per line, double quotes
without escapes and optional `#` comments. Duplicate sections, duplicate
keys and unknown fields are invalid. Only `id` and `base` are required.
Omit colours or use `"inherit"` to retain the bundled role. This also keeps
Night's console hint unchanged, which a custom colour could not have.

```toml
[theme]
id = "amber-works"            # lower case, digits, hyphens; must match the file name
name = "Amber Works"          # optional metadata
base = "toren-night"          # bundled theme that fills in every key you leave out
author = "Your Name"
license = "CC0-1.0"           # if you share it

[colors]                      # colour roles, not widget colours
background     = "#14110D"    # desktop and window background
surface        = "#1E1A14"    # top bar, dock, menus
surface_raised = "#2A241B"    # round buttons, focused items
text           = "#E8DCC8"
text_bright    = "#FFFFFF"
text_dim       = "#9A8C78"    # hints only
accent         = "#F2D36B"    # focus, selection, logo
ok             = "#7BC67B"
warning        = "#F2C14E"
error          = "#FF6B6B"

[shape]
corner_radius = 12            # px, 0 to 16
panel_height  = 32            # 24–64 logical px, clamped and reported as unused
window_shadow = true

[glass]
mode     = "wallpaper"        # off | wallpaper
tint     = "#1E1A14"
opacity  = 75                 # percent, 55 to 90
strength = "medium"           # light | medium | strong
surfaces = ["top_bar", "dock", "menu", "overview"]   # add "titlebars" if you like

[terminal]                    # optional, see "Terminal colours"
colors     = "auto"           # auto | theme | console
background = "#000000"        # also text, text_bright, text_dim, accent, ok, warning, error

[wallpaper]                   # reserved, reported as unused
kind   = "gradient"           # solid | gradient (an image is chosen in desktop settings)
top    = "#2A2016"
bottom = "#0E0B08"
```

### Colour roles

Apps and the desktop ask for a *role* ("text on surface"), never a fixed colour. That is why one file
recolours everything consistently, and why a theme can't break one app's layout. The roles and their
Toren Night defaults are listed in ADR-0028 section 5.

### Glass

The implemented modes are `wallpaper` and `off`. The design reserves `live` and
`gpu` for future renderers. See ADR-0031 section 5.

## Validation today

The settings service checks a complete candidate before writing. It rejects insufficient
contrast (4.5:1, or 7:1 in High Contrast) and explicit colour overrides or tints within
an OKLab distance of 0.10 from the system's gold, `#D99A45` (ΔE_OK must be at least 0.10): only system dialogs
have that frame (ADR-0070), so an amber accent has to be clearly lighter, yellower or redder. Bundled Night keeps its
console hint exception. In Night, status colours are checked on the terminal background,
ordinary text and accent on all three surfaces and menu hints on the raised surface.
Day and High Contrast also check dim text and status colours on every surface.
The terminal's colours are checked on the terminal's background only, and the report names them
`terminal.text` and so on. Night's own hint colour needs 3:1 there when the theme sets that background.

The service clamps corner radius and glass opacity, rejects unknown keys in shell commands
and preserves unknown well-formed entries in the main settings document.
Standalone theme files accept only the documented fields.

## What you can't theme, and why

Some parts of the screen are drawn only by the compositor, in fixed system colours, and are never
translucent:

- the **trust border** around every window and its trust-zone label (ADR-0024);
- the **secure attention view** you get with Ctrl+Alt+Del or Super+Esc (ADR-0025);
- the **powerbox** (the system's file and permission picker), the **unlock prompt**, the power view and
  the security view in the tray (ADR-0027, ADR-0031).

These are how you tell the real system from an app pretending to be it. If a theme could recolour them,
a malicious theme, or an app that looks like one, could draw a fake password prompt that looks exactly
like the real one. Keeping them fixed means "this border and this colour are always the system", on
every machine, whatever theme is active.

## Sharing a theme

**Settings > Appearance** also lists the bundled and saved themes. Press one to see it for 15 seconds;
the desktop asks whether to keep it. **Import a theme** checks a theme file you pick and adds it to the
list under the ID inside the file. It never changes the look by itself, and never replaces a saved theme.

To export the look you use now, open **Settings > Appearance** in the Start menu and choose
**Export to a file**. The system's file dialog asks where to save. The file name becomes the
theme's name and ID, and the file has every colour, corner and glass setting, but nothing about
your desktop or your other settings. Remove the `#` in front of `author` and `license` and fill
them in before you share it.

A theme is one text file. The isolated reader can validate a candidate in memory.
The settings service [saves it under a new ID](THEME_IMPORT.md) without
activating it. Include `author` and `license`. If it uses
fonts or images, they must be your own work or under a license that allows redistribution (for
bundling with Toren itself: CC0, CC BY, MIT, Apache-2.0 or similar). Theme packages with images and
icon sets are later work (ADR-0028 "later").
