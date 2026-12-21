### Docs: toolkit gap analysis

- `docs/research/toolkit-gap-analysis.md` compares `toren-gui` with iced 0.14, egui 0.36 and Slint
  (December 2026 docs) and ranks missing widgets and services for the toolkit's 1.0 (must, should,
  later), with the API decisions that must come before the freeze.
- ADR-0041 (Proposal): the three toolkit items that would break the API if added after 1.0: an
  overlay layer for menus, combo boxes, tooltips and dialogs; `scroll` with a virtual `list`; and
  background work as `Task::perform` with results delivered as messages.
