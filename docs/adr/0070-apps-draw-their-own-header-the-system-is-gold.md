# ADR-0070: Apps draw their own header, and only the system has the gold frame

- **Status:** Decided (John, 2026-12-27). Being built, see Order
- **Type:** Architecture, security policy
- **Supplements:** [ADR-0024](0024-window-decorations.md) sections 1, 3, 4 and 5, [ADR-0028](0028-settings-storage-and-themes.md) section 5,
  [ADR-0031](0031-desktop-shell-layout-glass-and-workspaces.md), [ADR-0037](0037-powerbox-file-open-and-save.md) section 5,
  [ADR-0043](0043-themes-change-looks-never-trust.md)
- **Date:** 2026-12-27

## Context

The compositor draws the same title bar on every window. That costs a row that the app could use, it looks doubled on programs that draw a bar of
their own (Chromium, most of GNOME), and menus of Windows and Linux programs get a frame that they should not have. John wants Toren's apps to look like today's GNOME
apps: title, tools and window buttons in one row.

Once apps draw their own bars, the bar says nothing about who is asking. System dialogs must be recognised in another way. Until now their marker had the same cyan
as Night's ordinary accent (ADR-0043 notes that the colour alone proves nothing).

## Decision

1. **Toren's own apps draw their header themselves.** One row has the title, the app's tools and the window buttons. This is the opt-in of ADR-0024 section 5: the
   compositor still decides about moving, resizing, maximizing and closing, and it follows a request to move or resize only if that refers to a real press in that window.
2. **Programs without a header get one from the compositor,** in the same style. Which programs that is, the protocol says, not a list of names. Menus and
   other popups get neither a title bar nor a frame.
3. **Only the system has the gold frame.** The powerbox, the Permissions page, the Wi-Fi panel and what follows Ctrl+Alt+Del have a frame and a marker in `#D99A45` and the word "System", all
   drawn by the compositor outside the dialog's own pixels. No theme can set that colour or one close to it (OKLab distance below 0.10, as before with cyan). Cyan is free for themes now.
4. **While a system dialog has the focus, the rest of the screen is dark and nearly grey:** wallpaper, windows, dock, clock and start button. The dialog lies above all of it. The light
   comes back when it closes or loses the focus.
5. **What the system says about an app is never in the app's window.** The padlock that opens the Permissions page moves from the title bar to a place beside the start button, with the name of the
   app that has the focus. The compositor draws it. It follows the start button when the user moves that, and hides with it. Installed Linux and Windows programs have it too. The terminal is part of the system and has none, nor do programs that
   have no Permissions page. While the app has a dialog open it does nothing, as before.
6. **System dialogs have fixed colours inside too:** Night with gold as the accent, or High Contrast for who uses that.
7. **The compositor cuts the corners of every floating window to `theme.corner_radius`** (12 logical pixels unless the user has another), whoever drew what is in them (John, 2026-12-28).
   This replaces the soft rule of ADR-0024 section 5. Square content in a round frame looked like a mistake, and it was most visible on programs with a header of their own, which reach every corner.
   Maximized, tiled and full-screen windows show every pixel. A system dialog's content is not cut: the gold frame lies outside it.

The Wi-Fi panel under the tray has the gold frame too. The screen is dark while it asks for a password, and not while it shows the list of networks.

The timed question "Keep this look?" does not darken the screen, since the user has to see the look. The compositor draws it over everything, as before.

## What this protects against, and what not

- An app can copy the frame, the word and the dialog **inside its own window**. It cannot darken the desktop around it, so the copy lies on a bright desktop with a dock and a clock.
- **A full-screen app can copy that as well**, since it owns every pixel. Against that there are the notice when a program takes the whole screen, which it cannot cover (ADR-0024 section 4), and Ctrl+Alt+Del, which always
  reaches the real system (ADR-0025). So the disk's password is still asked for only after Ctrl+Alt+Del.
- Neither the gold nor the dark desktop proves anything to somebody who does not look. Texts must not claim it does (ADR-0043 point 3).

## Alternatives considered

- **Keep one title bar for everything.** The simplest, and it was the rule. But every program with a bar of its own gets two, and the conflict comes back with each new program.
- **Cyan for the system too, as today.** Night's focus and selection have that colour, so it is the least special one on the screen.
- **A frame on every window that says what it is.** More frames make each of them mean less.
- **Refuse the frame's colour in apps' pixels.** Impossible to do without false alarms: a photo of a sunset has it.

## Consequences and accepted drawbacks

- A theme with an amber accent close to `#D99A45` is refused, and a saved look with such a colour loses its style and shows its bundled theme until the colour is changed.
- When a system dialog opens or closes, the whole screen is drawn once.
- A floating window does not show about 25 pixels in each corner (12 px at 100 %). The terminal has a margin around its text for that. Other programs rarely have anything there, and maximizing shows it.
- When an app draws in a corner, what lies below that corner is drawn again too, but not what lies below the rest of the window.
- Apps with their own header are responsible for keeping it usable with the keyboard and in narrow windows. The toolkit does it for those that use it.

## Order

1. The gold frame and marker, the dark desktop, fixed colours inside system dialogs. **Built.**
2. The compositor's title bar in the new style, no frames on popups, the place for permissions beside the start button. **Built.** Popups have no frame since they are drawn inside their window (docs/COMPATIBILITY.md).
3. Headers in the toolkit (`App::header`, `gui/src/app/header.rs`) and the protocol for them (22). **Built**, with Files as the first app: its path and its menu are in the header.
4. Files, then Settings and the other apps, and the password question after Ctrl+Alt+Del in the same style as the dialogs. Settings has its pages in a sidebar too. **Built** for these two and the question.
5. Linux programs that ask to draw their title bar themselves (`linux/wayland`, `Host::draws_own_bar`). **Built.**
