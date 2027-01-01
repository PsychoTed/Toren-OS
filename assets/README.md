# assets: images and branding

Files in this folder are **not** covered by the project's MIT / Apache-2.0 code license. They have
their own terms, listed below.

| Path | What | License |
|------|------|---------|
| `assets/wallpaper/` | Default desktop wallpaper | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |
| `assets/fonts/` | Noto Sans Regular, the default app font | [SIL OFL 1.1](fonts/OFL.txt) (third party, see notices) |
| `assets/logo/` | Toren OS logo (incl. the round start button image) | All rights reserved (see below) |

Copyright © 2026 John (PsychoTed).

## Wallpaper: CC BY 4.0

You may share and adapt the wallpaper for any purpose, including commercially, as long as you give
credit, e.g. "Wallpaper: Toren OS, © John (PsychoTed), CC BY 4.0", and note if you changed it.

## Toren OS logo: all rights reserved

The logo identifies the Toren OS project. You may use it **unmodified** to refer to Toren OS (for
example in articles, reviews, talks or links to the project). You may not modify it, or use it for
other projects, products or forks, without written permission. A fork that ships its own build must
replace the logo.

This follows the same model as Firefox and Debian: free code, protected logo.

`logo/boot-logo.png` is the logo at the size that the boot picture has on the largest screens (`logo/build-panel.sh` makes it).
`user/unlock` draws it while Toren starts.

## Adding files

New images here need an entry in the table above. Third-party images also go in
[THIRD\_PARTY\_NOTICES.md](../THIRD_PARTY_NOTICES.md).

## Bundled desktop wallpaper

The default wallpaper is Golden Lake. The Toren logo appears on the panel
start button. Use
`make iso USER_CARGO_FLAGS=--no-default-features` for a build without the
bundled image layers. That build uses the solid Toren Night background.
Edit `assets/wallpaper/toren-night.toml` before building:

- `wallpaper` names a PNG from `assets/wallpaper/`. It fills the screen with a
  centered crop and keeps its aspect ratio.
- `wallpaper_overlay` names an RGBA PNG from `assets/logo/`. Omit it or set
  it to an empty string to disable the overlay.
- `overlay_anchor` is `center`, `top-left`, `top-right`, `bottom-left`, or
  `bottom-right`. Corner margins are 3% of screen height; bottom anchors
  sit above the panel.
- `overlay_scale` sets the target overlay height as a percentage of screen
  height, from 1 to 100. It scales down to fit the desktop.

The ISO and installer ESP carry the compressed PNG files as boot modules.
At session start,
the isolated image decoder receives read-only capabilities to the selected
PNG files and a writable output object. It has no filesystem, display or
input capabilities. The base PNG is limited to 4 MiB and 1,600,000 pixels,
and the overlay to 512 KiB and 256×256 pixels. If decoding fails or takes
longer than two seconds, the desktop uses the solid background.

The compositor reads the finished object after the decoder exits, builds
its cached background and releases the object. A new session at a different
display mode builds a new cache. If the cache would exceed 48 MiB or
allocation fails, the compositor uses the solid background.

The bundled Golden Lake wallpaper is by John (PsychoTed), CC BY 4.0. The
compositor scales and crops it for display.

The start button uses a central square crop of John's Toren logo. Run
`sh assets/logo/build-panel.sh` from the repository root with ImageMagick 6
after changing `assets/logo/logo.png`. The checked-in 240 × 240 alpha mask
feeds the GUI server build script. It renders 20, 30, 40, 60 and 80 px squares
(100%, 150%, 200%, 300%, 400%) without requiring ImageMagick on OS builds.

## Dock icons

The desktop ships [Lucide](https://lucide.dev/) masks. See
`THIRD_PARTY_NOTICES.md` for provenance and licences. To regenerate the
alpha masters after changing the SVG sources, run
`python3 assets/dock/masks.py` with CairoSVG and Pillow. The normal Cargo
build uses the checked-in masters and rasterizes 20, 30, 40, 60 and 80 px
masks with the same filter as the start logo. No runtime SVG parser is used.
