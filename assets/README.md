# assets: images and branding

Files in this folder are **not** covered by the project's MIT / Apache-2.0 code license. They have
their own terms, listed below.

| Path | What | License |
|------|------|---------|
| `assets/wallpaper/` | Default desktop wallpaper | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |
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

## Adding files

New images here need an entry in the table above. Third-party images also go in
[THIRD\_PARTY\_NOTICES.md](../THIRD_PARTY_NOTICES.md).

## Bundled desktop wallpaper

The default build includes Golden Lake and the Toren logo. Use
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

The build decodes the bundled PNGs and limits the embedded overlay's
longest edge to 768 pixels, preserving its proportions. This keeps the full
compositor load image within the existing ELF size budget. The compositor
receives raw pixels and
prepares one cached image per display session. Toren currently maps a fixed
display mode for a session. A new session at a different mode builds a new
cache. If the screen-sized cache would exceed 48 MiB or allocation fails,
the compositor uses the solid background. User-selected files remain the
responsibility of the settings service and image-decoder design in ADR-0028.

The bundled Golden Lake wallpaper is by John (PsychoTed), CC BY 4.0. The
compositor scales and crops it for display.
