# ADR-0024: Window decorations: server-side by default, a trust border the client cannot cover

* **Status:** Decided. Supplemented by [ADR-0025](0025-secure-attention-key-and-display-path.md) (secure attention key, framebuffer, input path) and [ADR-0070](0070-apps-draw-their-own-header-the-system-is-gold.md) (apps that draw their own header, the gold frame of the system)
* **Type:** Architecture
* **Supplements:** [ADR-0019](0019-gui-in-user-mode.md), [ADR-0020](0020-surface-contract-lifecycle-and-recovery.md)
* **Date:** 2026-12-11

## Context

ADR-0019 and ADR-0020 decide that the compositor owns geometry, stacking and trusted overlays, and the
client owns only the pixel values in its own buffer. They do not say who draws window decorations:
frame, title bar and the controls for close, maximize and minimize.

On Linux this was left to each program (client-side decorations, CSD). GTK, Qt and Electron programs
now draw different buttons, margins and corner radii, and the desktop looks inconsistent. Wayland added
`xdg-decoration` afterwards so that a compositor and a client can negotiate who draws the frame.

The question also affects security. A frame that the compositor draws can carry information that the
client cannot forge, such as which security context or TFS volume the program runs in (compare Qubes OS,
where each domain has its own border colour). This only holds if the indicator lies outside the client's
pixels. A program can always draw a fake frame with a padlock **inside** its own buffer.

The GUI prototype already draws title bars in the compositor (see `changelog.d/gui-desktop-titlebars.md`).
This ADR states the rules for that before more of it is built. Everything below is design
requirements. Only the plain title bar of the prototype exists.

## Decision

### 1. Server-side decorations are the default

* The compositor draws frames, title bars and window controls. The toolkit does not draw title bars by
default.
* Decorations follow the theme (ADR-0016 roles, GUI.md section 3) and the declarative layout
configuration (GUI.md section 7). No program code is loaded into the compositor to draw them.
* Texts in decorations (window title excepted) come via message IDs (ADR-0006). The controls are in
the compositor's own semantic tree and can be reached with the keyboard.

### 2. Tiling mode: almost no decoration

* No title bar. Windows are separated by gaps.
* Every window gets a 1–2 px border drawn by the compositor. The focused window's border uses the
focus role of the theme (cyan in ADR-0016's palette, as in the toolkit prototype). This border is also the trust border in section 4.
* Optionally, a small tab at the top edge shows the window title and the security context. The
layout configuration decides whether it is shown.

### 3. Floating mode: a thin title bar with visible controls

* When a window is floating, the compositor adds a thin title bar with **visible** controls (close,
maximize, minimize). Keyboard shortcuts do the same, but a new user must be able to find the controls
without knowing the shortcuts.
* Dragging the title bar moves the window, as in the prototype.

### 4. The trust border and security zones

* The security context of a window (sandbox, volume, zone) is shown in a border that the compositor draws
**outside** the client buffer, around **the whole window**, on all sides. No client can cover or hide it.
It belongs to the trusted overlays in ADR-0020 section 1 and follows the same rule for direct scanout and
hardware planes.
* The border is reliable only at the **outer edge** of the window. Anything inside it is client pixels and
can be forged. Documentation and help texts say this plainly: "the outermost line is drawn by the system".
* **Never colour alone.** A zone is shown with colour **and** an icon or a short text (in the tab or title
bar). Users with colour vision deficiency must be able to tell zones apart.
* Zone colours and icons must never look like the reserved marker for trusted system surfaces (ADR-0019,
"Trusted system surfaces").
* **Fullscreen** has no border. When a window enters fullscreen, the compositor shows an indicator that the
client cannot cover: the program's name, its security context and the shortcut to leave fullscreen.
It is shown for a few seconds and again whenever the user asks for it (e.g. pointer at the top edge, or a
shortcut). The duration can be configured but the indicator cannot be turned off. The shortcut to leave
fullscreen belongs to the compositor and cannot be disabled (same rule as pointer lock in ADR-0019).

### 5. Client-side decorations only as negotiated opt-in

* Some programs want to draw their own title bar, for example a browser with tabs in it. A surface with
the window role may request client-side decorations. The compositor decides and may refuse.
* With client-side decorations the compositor still draws the trust border (section 4). It is never
dropped.
* The compositor may apply the theme's corner radius and border to the client surface, but only as a
**soft rule**: it must not clip client content. A client can declare that its corners are safe to clip.
Without that declaration, the compositor draws the border outside the buffer and does not round it.
*Replaced 2026-12-28 by [ADR-0070](0070-apps-draw-their-own-header-the-system-is-gold.md) point 7: the corners of every
floating window are cut.*
* A client-drawn title bar gets no special powers. To start a move or resize from its own title bar,
the client sends a request that refers to a real user input event (a press on that surface). The
compositor checks the event and ignores requests without one. This works like `xdg_toplevel.move` and
keeps the rule "no focus or input without a user action" from ADR-0019.
* The decoration mode is a field in the surface protocol, written in the IPC IDL when it exists
(ADR-0019 section 7).

### 6. A future Wayland layer

* A Wayland bridge for Linux programs (ADR-0017, ADR-0019 alternatives) maps `xdg-decoration` onto
section 5. It answers `server_side` by default and treats `client_side` as the opt-in.
* Linux programs that do not support the protocol and draw their own frame (common with GTK) are
handled as client-side decorations. They still get the trust border.

## Alternatives considered

* **Client-side decorations by default** (as in GNOME): every program needs code to draw its own frame,
the desktop becomes inconsistent, and the compositor cannot rely on the frame for trust information.
* **Server-side only, no opt-in:** browsers and Electron programs lose vertical space or work badly.
Programs that draw their own frame anyway would get a double frame.
* **Security zones by colour only** (simplest, close to Qubes OS): cannot be read by users with colour
vision deficiency.
* **No indicator in fullscreen:** a fullscreen program could draw a fake desktop, including fake
dialogs and borders, and the user would have no way to tell.
* **Hard clipping of client corners:** a consistent look, but it cuts away content that the client drew in
its corners. Chosen after all on 2026-12-28 (ADR-0070 point 7).

## Consequences and accepted drawbacks

* The compositor draws a little more (borders, title bar, controls, tabs and the fullscreen indicator).
The code stays small, but it is part of the GUI's trusted computing base.
* Each window loses 1–2 px on each side to the border, also with client-side decorations.
* The fullscreen indicator interrupts games and videos briefly each time fullscreen is entered. That is
the intention.
* The trust border only protects users who look at the outer edge. A fake frame inside the window
cannot be prevented, only explained.
* Programs that want tabs in the title bar must ask for client-side decorations and handle refusal.

## Open questions

* The exact look: line width, tab size, how the title bar is rendered and how corners are drawn when the
client has not declared them safe. That belongs to the theme.
* How security contexts are named and which icons the zones use. That depends on how sandboxes and
volume access are presented in the UI (GUI.md section 8).
