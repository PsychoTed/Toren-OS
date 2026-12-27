# ADR-0043: A theme may change how Toren looks, but never what the user can trust

- **Status:** Decided (John, 2026-12-22). Supplemented by [ADR-0070](0070-apps-draw-their-own-header-the-system-is-gold.md) (the marker is gold now, no longer Night's accent)
- **Type:** Security policy
- **Supplements:** [ADR-0024](0024-window-decorations.md), [ADR-0025](0025-secure-attention-key-and-display-path.md), [ADR-0028](0028-settings-storage-and-themes.md), [ADR-0031](0031-desktop-shell-layout-glass-and-workspaces.md), [ADR-0037](0037-powerbox-file-open-and-save.md)
- **Date:** 2026-12-22

## Context

ADR-0028 already says that trusted surfaces are not themable, and ADR-0031 that they are never
translucent. Those rules sit inside documents about storage and layout. Themes will soon come from
files other people wrote, so the rule needs one home that every later theme feature is checked against.

Two facts about today's code matter here:

- Trusted surfaces use the Night palette (`trusted_colors.rs`). Night's ordinary accent is the same
  `#56C8E8` as the trust marker, and Night is the default theme. **The colour alone therefore proves nothing.**
- An app owns every pixel inside its window. It can copy any colour, icon, frame or typeface. A fixed
  look helps people recognise a system dialog; it cannot stop an app from drawing a copy.

## Decision

**A theme may change how Toren looks, but never what the user can trust.**

1. **Trusted surfaces take nothing from a theme.** The trust border, zone labels, secure attention
   view, powerbox, permissions page, unlock prompt and future lock screen have system-owned colours,
   icons, frame, indicator position and typeface.
2. **They are always opaque.** No glass, blur or live content behind them, whatever effects come later.
3. **Trust comes from what an app cannot do, not from the look.** The marker is drawn by the
   compositor outside the app's buffer, and the secure attention key always reaches the real system.
   No document or dialog may tell users that a colour proves anything.
4. **A theme is data with a fixed schema.** Colours, radii, shadows, transparency and a choice among
   built-in animations, all with limits. Never code, scripts, CSS, plugins or network addresses.
   Fonts, icons and SVG each need their own security decision and isolated decoder first.
5. **Theme files are hostile until checked.** Isolated reader, second validation by the settings
   service, and a freshly written copy. Foreign bytes are never stored. Import never activates.
6. **Import has import-only authority.** The importer can read the one picked file, start the
   reader, ask to save a new theme, list the saved ones and start a timed preview of one, or
   of a display scale or resolution. It cannot keep a preview, change the saved look or touch any other setting.
7. **There is always a way back that does not use the active theme.** The bundled themes are compiled
   in and cannot be deleted or replaced. Two ways back are reachable from trusted surfaces:

### The two ways back

- **Timed preview.** Applying a theme in the GUI shows "Keep this look?" on a trusted surface. After
  15 seconds without an answer the previous look returns. The settings service holds the timer and
  the previous values, so a crash of the app or the desktop also reverts.
- **Reset appearance** in the secure attention view (Ctrl+Alt+Del), drawn in system colours.

Both are built (2026-12-22). A preview lives only in the settings service's memory; keeping it needs
the general settings right, which the desktop uses when the user answers on the trusted surface.
The display scale can be previewed in the same way since 2026-12-25, with "Keep this size?", and
so can the drawing resolution. There is one preview at a time, so a new one ends the one before it.
An app that starts previews over and over can flicker the look, but never save one: a new preview
replaces the running one, and the saved look stays underneath.

## Alternatives considered

- **Only a colour distance check.** Exists and stays, but it covers explicit custom colours, not
  shape, icons or an app's own drawing.
- **Let themes restyle trusted dialogs within limits.** Prettier, but every limit becomes a security
  rule to prove.
- **A CSS-like theme language.** Flexible, but a large parser and layout surface for hostile input.

## Consequences and accepted drawbacks

- System dialogs will not match a Day or custom theme. That is intended.
- An app can still draw a convincing fake inside its own window. Users who never look at the marker or
  use the secure attention key are not protected by this ADR.
- Every new theme feature must state which of these points it touches.
