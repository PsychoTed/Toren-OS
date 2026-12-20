# How to build your own theme

**Status:** guide for the design in [ADR-0028](adr/0028-settings-storage-and-themes.md) (themes) and
[ADR-0031](adr/0031-desktop-shell-layout-glass-and-workspaces.md) (glass, window style).
Today choosing a bundled theme is implemented (`theme list | set <name> | reset` in the GUI
terminal, live apply, saved across reboots on disk); custom theme files, overrides and
glass arrive with the steps in those ADRs. Commands (`theme export`, `theme check`) and key names here are
the target; if the code and this guide
ever disagree, the code's schema wins and this guide is a bug.

Ordinary window titles follow the selected colours. The pointer and resize grips use
a bright text core and a one-pixel background outline. Missing apps use a
blend of the text and dim text roles for readable labels on raised menus. Trusted window
decorations, secure attention and the close prompt keep their fixed colours in every theme.
Trusted window bodies also keep a fixed background while waiting for a frame and along scaling seams.

## The short version

1. Copy a bundled theme as a starting point: `theme export toren-night > my-theme.conf`.
2. Change colours, shape and glass in the file.
3. Put it in `/users/<you>/settings/themes/` and run `theme set my-theme`.
4. Changes apply live. `theme reset` goes back to Toren Night if you break something.

Small tweaks need no file at all: `settings set theme.override.accent "#FF8800"` changes one colour on
top of whatever theme is selected, and `theme reset` removes all overrides.

## What a theme file looks like

A theme is a plain text file in a strict TOML subset: `[section]` headers and `key = value`, where a
value is a string, an integer, `true`/`false`, a colour `"#RRGGBB"`, or a
list of these. No includes, no expressions, no code: a theme can never run anything. Limits: 64 KiB per
file, 128 bytes per string. Leave out any key you don't want to change; it comes from `base`.

```toml
[theme]
id = "amber-works"            # lower case, digits, hyphens; must match the file name
name = "Amber Works"          # shown in the theme list
base = "toren-night"          # bundled theme that fills in every key you leave out
author = "Your Name"
license = "CC0-1.0"           # if you share it

[colors]                      # colour roles, not widget colours
background     = "#14110D"    # desktop and terminal background
surface        = "#1E1A14"    # top bar, dock, menus
surface_raised = "#2A241B"    # window title bars, focused items
text           = "#E8DCC8"
text_bright    = "#FFFFFF"
text_dim       = "#9A8C78"    # hints only
accent         = "#E8A33C"    # focus, selection, logo
ok             = "#7BC67B"
warning        = "#F2C14E"
error          = "#FF6B6B"

[shape]
corner_radius = 8             # px, 0 to 16
panel_height  = 32            # px, within the system's bounds
window_shadow = true

[glass]
mode     = "wallpaper"        # off | wallpaper | live | gpu
tint     = "#1E1A14"
opacity  = 75                 # percent, 55 to 90
strength = "medium"           # light | medium | strong
surfaces = ["top_bar", "dock", "menu", "overview"]   # add "titlebars" if you like

[wallpaper]
kind   = "gradient"           # solid | gradient (an image is chosen in desktop settings)
top    = "#2A2016"
bottom = "#0E0B08"
```

### Colour roles

Apps and the desktop ask for a *role* ("text on surface"), never a fixed colour. That is why one file
recolours everything consistently, and why a theme can't break one app's layout. The roles and their
Toren Night defaults are listed in ADR-0028 section 5.

### Glass

`wallpaper` blurs your wallpaper once and shows it through the bars and menus: cheap, and the default.
`live` blurs what is really behind them on the CPU; it is only offered where the machine is fast
enough, and falls back to `wallpaper` by itself if it starts to lag. `gpu` is reserved for when Toren has
a GPU path. `off` gives solid colours. Details: ADR-0031 section 5.

## Checks the system does for you

- **Readability:** every text role must reach 4.5:1 contrast (WCAG AA) on the colour it is drawn on,
  glass included. If yours doesn't, the theme still loads, but glass opacity is raised until it does and
  `theme check my-theme` tells you which pairs fail. High Contrast mode ignores your theme.
- **Bounds:** sizes and opacities outside their ranges are clamped, unknown keys are reported and
  ignored, and a file that fails to parse falls back to `base` (or Toren Night) instead of an unreadable
  desktop.
- **No look-alikes:** colours that come too close to the system's trust colours are nudged away.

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
every machine, whatever theme is active. High Contrast has its own fixed variant of these colours.

## Sharing a theme

A theme is one text file, so you can share it as it is. Include `author` and `license`. If it uses
fonts or images, they must be your own work or under a license that allows redistribution (for
bundling with Toren itself: CC0, CC BY, MIT, Apache-2.0 or similar). Theme packages with images and
icon sets are later work (ADR-0028 "later").
