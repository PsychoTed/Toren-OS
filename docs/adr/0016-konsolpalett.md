# ADR-0016: The console's color scheme is fixed

- **Status:** Decided
- **Type:** Implementation
- **Date:** 2026-12-08

## Context

The console has had the same dark color scheme since v0.1. The system's owner wants to keep it as
default. Without a written decision, there is a risk that the scheme is changed in passing, for example when
the console moves to user mode (0.5) or when the GUI gets themes (0.12).

## Decision

The default palette for the console is:

| Role | RGB | ANSI (serial port) | Used for |
|---|---|---|---|
| Background | `#10141C` | – | Entire screen |
| Normal | `#C8CCD4` | `0` | Regular text |
| Bright | `#FFFFFF` | `1;97` | Headings, version number, cursor |
| Dim | `#6B7280` | `90` | Explanations, hints |
| Green | `#5FD38D` | `92` | The prompt, OK |
| Cyan | `#56C8E8` | `96` | Logo, command names |
| Yellow | `#F2C14E` | `93` | The motto, warnings |
| Red | `#FF6B6B` | `91` | Errors, kernel panic |

The source is `kernel/src/console.rs` (`Color::rgb`, `Color::ansi`, `BACKGROUND`). The values are changed only
through a new ADR that supersedes this one. If the same roles are used in later consoles or terminals in
user mode and in the GUI's default theme, they shall have the same values.

## Alternatives considered

- Free palette adjusted as needed: rejected, since it leads to imperceptible changes.
- Theme selectable already now: too early. Themes belong to the GUI work ([GUI.md](../GUI.md)). This
  scheme then becomes the default theme, not one option among others.

## Consequences and accepted drawbacks

- Contrast is not tested against WCAG. Dim text (`#6B7280` against `#10141C`) is the weakest and
  may need a new ADR if it proves hard to read.
- The ANSI codes on the serial port follow the terminal's own palette, so the colors there are approximations.
