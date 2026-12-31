# ADR-0077: Programs for X11 get an X server of their own, inside their app

- **Status:** Proposal, built for Steam for Windows
- **Type:** Architecture, compatibility
- **Date:** 2026-12-30
- **Builds on:** ADR-0055 (windows of Linux programs), ADR-0065 (Flathub), ADR-0072 (Wine and Proton)

## Why

Toren's window server for Linux programs speaks Wayland only. Two kinds of programs need X11:

- **Steam for Windows, in Wine.** Its windows are drawn by one process for another. Wine's Wayland driver cannot do that, so the window
  "Sign in to Steam" opens and stays black. Steam's own options against it (`-cef-disable-gpu`, `-cef-disable-gpu-compositing`) do not help. With Wine's
  X11 driver the same window is complete.
- **Linux programs that never got Wayland.** The app library says today that they may not work (ADR-0065).

## Decision

1. An app that needs X11 gets **Xwayland**, the X server of the X.Org project that draws in Wayland windows, and **xwayland-satellite**, which makes an
   ordinary Wayland window of each X11 window. Both run as Linux programs **inside that app**, with its rights and no others.
2. Toren's window server is not changed for it. It sees one more Wayland client, and the frame, the focus and the Apps menu work as for other windows.
3. Wayland stays the first choice. X11 is for Wine programs that are known to need it, and for Flathub apps that ask for `x11` and not for `wayland`.
4. Both programs are built from source with fixed checksums and come with Toren's system, not from the user's downloads.

## Security

X11 has no walls: every program on an X server can read the keys and the windows of all others there. So no X server is ever shared between apps. One
app's programs could already see each other's memory and files, so within the app nothing is lost. The server listens only on a socket in the app's own
`/tmp`, never on the network (`-nolisten tcp`), and ends with the app.

## What was tried

On Linux on 2026-12-30, with Toren's own window server (`linux/wayland`) unchanged, Xwayland 26.1.0 and xwayland-satellite 0.8.3:

- Steam's sign-in window was drawn completely, as a window of its own. The mouse worked in it. Typed text did not show; the client had no network
  there, and the cause is not known.
- `xclock` drew one picture a second for as long as it ran.
- The satellite also opens windows without a title and without a picture. Toren must not show those.
- It reported that `wp_fractional_scale_manager_v1`, `xdg_activation_v1` and the selection with the middle button are missing. It runs without them.

Not tried: any of it in Toren itself, dragging, the clipboard, games on the graphics card.

## Size and licences

The two programs are 12 MB unpacked, besides libraries that the apps' runtime may have already. Xwayland has the licence of X.Org (MIT). xwayland-satellite has
MPL-2.0: it may be passed on with other code when its own source, with changes, is offered. It is a program of its own and no part of
Toren's code.

## Considered

- **Wait for Wine's Wayland driver.** No date, and no help for old Linux programs.
- **One X server for all apps.** Smaller, but it takes down the walls between apps.
- **An X server in a single large window.** Needs no satellite, but all windows of the app would be shut in one frame.
- **Our own window manager for X11 instead of the satellite.** Possible later. Nothing seen so far needs it.
