### Toolkit: canvas gestures, overlapping regions, contextual actions and a QEMU app harness (GUI-101..104)

- Canvas click vs drag (GUI-101): a pointer that moves more than `DRAG_DISTANCE` (4 logical pixels)
  after a press is a drag and never sends a region click, even when released on its own region.
  `CanvasPointer` gains `origin` (the region under the press, the drag source) and `dragged`, and is
  now `#[non_exhaustive]` (no app built it). Esc, the pointer leaving the window and an input reset
  end a capture with the new `Pointer::Cancel`; `Pointer::Leave` is only for hovering.
- Overlapping regions (GUI-102): arrow ties go to the topmost region; when the focused region
  vanishes, the nearest one takes focus and `on_focus` reports it (it used to drop to the canvas).
  The rules, and how to reach covered regions with `Task::FocusRegion`, are in the `Canvas` rustdoc.
- Runnable doctests on `Canvas` for a click that differs from Enter, a keyboard drag and a cancelled
  drag; a fanned pile and a squared stack; and a keyboard-accessible contextual action row
  (GUI-104) until popup menus exist.
- `apps/toren_qemu.py` (GUI-103): a harness that boots the ISO, opens any app, clicks, drags and
  types by its semantic tree; documented step by step in `apps/README.md`. The test trace now marks
  `focused`, `selected` and `disabled` nodes, and is written in pieces, so trees longer than the
  kernel's 4096-byte `debug_write` limit are no longer dropped silently.
