### GUI wallpaper glass

- Apply the saved wallpaper tint, opacity, strength and surface selection to desktop panels, the dock, launcher and optional ordinary title bars. The filter samples only the wallpaper.
- Preserve opaque security surfaces, High Contrast and the solid fallback. Increase effective opacity for text contrast, falling back to the original opaque fill when needed.
- GUI-147 keeps the focused dock entry visible without covering the glass. GUI-150 gates the wallpaper-only row helper in solid builds.
- Add a 4K QEMU timing fixture and measurements for glass, frames, shadows, panel and fullscreen repaint (GUI-148 and GUI-149).
