# Toren OS – GUI and desktop environment

**Status:** Concept / future design direction. Not an implementation decision or part of the current kernel roadmap.

What is built (0.5) follows the ADRs, not this document: a user-mode compositor and toolkit
([ADR-0019](adr/0019-gui-in-user-mode.md), [ADR-0020](adr/0020-surface-contract-lifecycle-and-recovery.md)),
server-side window decorations ([ADR-0024](adr/0024-window-decorations.md)), the secure attention key
([ADR-0025](adr/0025-secure-attention-key-and-display-path.md)), and a minimal desktop (wallpaper, panel with
clock, Apps menu, terminal window, movable and minimizable windows). How to run it: `user/README.md`;
the toolkit: `gui/README.md`; settings and themes: [ADR-0028](adr/0028-settings-storage-and-themes.md) (proposal); the desktop shell layout,
glass look and workspaces: [ADR-0031](adr/0031-desktop-shell-layout-glass-and-workspaces.md) (proposal); building your
own theme: [THEMES.md](THEMES.md).

## 1\. Core philosophy

The desktop is a configuration, not an imposed work model. The user shall be able to shape their work environment without having to switch operating systems or desktop environments.

* Preserve useful established concepts, but make them optional.
* No feature shall be designed a certain way solely because other operating systems have always done so. Change for the sake of change is not a goal either.
* The GUI shall reduce the need to type commands, not replace the terminal or require the user to learn a new command language.
* Visual navigation shall be fast, logical and hierarchical, without unnecessary chains of dialogs and subwindows.
* A working default desktop shall exist from the start. Customization is a possibility, not a requirement.

## 2\. Modular desktop

The same desktop environment shall be able to represent a traditional icon-based workspace, a project-oriented environment, a production station or a completely stripped-down surface.

|Component|Function|
|-|-|
|Application Navigator|Visual application tree with categories and fast navigation. The start menu's function is preserved.|
|Taskbar|Active programs and windows.|
|Quick Launch|Shortcuts to programs, documents and system functions.|
|Desktop Surface|Icons, folders and shortcuts on the desktop.|
|Workspace Manager|Workspaces and their presentation.|
|Command Palette|Alternative quick entry to programs, resources and actions.|
|Notification Center|Notifications and system events.|
|System Monitor|Resource usage and security status.|
|Widget Surface|Dynamic content and interactive components.|
|Project Navigator|Project-oriented navigation among resources.|

The components shall, as far as practically possible, be placeable, combinable, hideable and showable independently of each other. For example, the start button does not need to be part of the taskbar. Quick icons shall be usable even without a traditional taskbar.

### Start menu

The start menu is not the mandatory main entry to the system, but its function is important. A visual, logically divided tree shall make it possible to find programs and functions without knowing their names or typing commands.

A search function or command palette is a complement, not a requirement for navigation. The user shall be able to choose a classic start button, a standalone navigator or other presentations of the same underlying function.

## 3\. Theme, Layout and Behaviour

These three properties are kept separate:

|Property|Determines|
|-|-|
|Theme|Colors, typography, icons, decorations and visual expression.|
|Layout|Component placement, size and visibility.|
|Behaviour|Interaction, auto-hiding, navigation and window behavior.|

Changing theme shall not alter the work model. Changing layout shall not require a new theme. A user shall be able to combine traditional and modern solutions as needed.

Ready-made profiles may combine these properties, but shall not restrict further customization.

## 4\. Independent workspaces

A workspace is more than a collection of open windows. It can have its own components, own layout, own theme and own behaviors.

Example:

|Property|Personal|Development|Music production|Production station|
|-|-|-|-|-|
|Desktop icons|Many|Optional|No|No|
|Start button|Yes|Yes|Optional|Optional|
|Taskbar|Bottom edge|Left edge|Auto-hidden|No|
|Project panel|No|Yes|Yes|Optional|
|System monitor|Optional|Yes|Optional|Yes|
|Dynamic content|Optional|Optional|Yes|Yes|

The table is an example, not a set of mandatory profiles.

Components shall be able to be global or local to a workspace. For example, the user can keep the same start button and taskbar when switching between a traditional desktop and a production surface, or choose completely different sets.

Workspaces should be able to preserve their configuration and state between sessions. Restoration of programs' internal state depends on what each program supports.

## 5\. Physical displays and virtual desktops

A physical display is not the same thing as a desktop. Inspired by older Linux environments' virtual desktops, the presentation of workspaces shall be independent of the number of physical displays.

```text
Physical Display(s)
        |
     Viewport(s)
        |
     Workspace(s)
        |
Windows \& Desktop Components
```

A viewport is a presentation surface for a workspace. The model is conceptual and does not specify a finished compositor API.

The following presentation forms shall be considered:

* **Traditional:** One workspace per physical display.
* **Split:** Multiple independent workspaces side by side on the same display.
* **Grid:** Multiple workspaces in a grid.
* **Extended:** One workspace across multiple physical displays.
* **Dynamic:** Move, enlarge, shrink and reposition workspaces.
* **Overview:** Overview of multiple workspaces, with live content where resources allow.

Example with three displays and five workspaces:

```text
+----------------+ +----------------+ +----------------+
| Documentation  | |                | | Music player   |
|----------------| |  Development   | |----------------|
| System monitor | |                | | QEMU / test    |
+----------------+ +----------------+ +----------------+
```

For example, the QEMU workspace shall be able to expand to the entire right display without destroying the music workspace. An entire workspace shall be movable between displays without the user having to move each window individually.

Display configurations should be saveable and restorable, for example when docking and undocking a laptop.

## 6\. The desktop as a work tool

The desktop does not need to be a passive background for program windows. It can also be an active part of the work.

For example, a production station can display run schedules, machine status, work instructions and statistics directly on the workspace. A music workspace can display project resources and audio-related tools. Another workspace can simultaneously have a thousand traditional icons.

It shall be the same operating system and the same desktop environment, not separate products.

## 7\. Configuration and recovery

Declarative, version-controlled configurations are preferred over every layout requiring its own program code. This is a proposed design direction.

Configurations should be saveable, exportable, importable and shareable. A theme or layout shall not need to execute arbitrary code to function.

There shall always be an accessible recovery path to a working default layout, even if the user has hidden all navigation components. System-critical security dialogs must not be hideable or forgeable through ordinary desktop configuration.

## 8\. Security and resource usage

The GUI shall follow Toren OS's existing principles of capabilities, least privilege, isolation and small kernel.

* Graphical components and widgets must not automatically inherit all permissions of the user or desktop.
* Access to files, network, devices and system services shall follow the capability model.
* Presentation and system functions shall be kept separate so that different visual components can use the same controlled interface.
* Faults in one component should as far as possible be isolated from other workspaces.
* Effects, animations and live previews shall be optional and adapted to available resources.
* **Input:** no program or widget may read keyboard, mouse or other input globally. Input is delivered only to the window that has focus. The app the user starts from the Apps menu or the dock gets the focus with its first frame, unless the user has clicked, switched window or typed on in another window since. No program can take it by itself. Global shortcuts are registered via the system and emit only an event, never the keystrokes themselves (protection against keyloggers, as in X11 where all programs can read all input).
* **Clipboard:** reading the clipboard requires a capability. A program normally receives only what the user pastes into it, when they do so, not free reading in the background.
* **Screen content:** only the compositor may read other windows' pixels (for Overview, live previews and the like). Programs and widgets never get this by default. Screen recording and screen sharing require an explicit capability that the user grants via the system's own dialog and that is visible while in use.

## 9\. Open questions

The following are not yet decided and shall be investigated only when graphics development becomes relevant:

* Compositor, rendering, window protocol and component process boundaries: the process boundaries and
contract between program and compositor are decided in
[ADR-0019](adr/0019-gui-in-user-mode.md), specified in [ADR-0020](adr/0020-surface-contract-lifecycle-and-recovery.md). The protocol's binary form and GPU strategy are still open.
* How input focus, scaling, DPI and resolution are handled when multiple workspaces are displayed simultaneously or moved between displays.
* How workspaces spanning multiple displays are represented and whether the same workspace can be displayed in multiple places simultaneously.
* Secure handling of external widgets, imported configurations and trusted system dialogs.
* Accessibility, keyboard navigation and recovery path.
* Which default desktop gives the best balance between comprehensibility and flexibility.

## 10\. Scope

This document preserves the design ideas for the future. It does not change the kernel's current development order. No specific graphics libraries, compositors, drivers or GUI APIs are chosen here.

When graphics development becomes relevant, it should start with the smallest working graphical environment and be verified step by step. Flexibility shall grow out of a working foundation, not require all the above features to be implemented simultaneously.

**The user's work environment, not the developer's notion of the user's work environment.**

