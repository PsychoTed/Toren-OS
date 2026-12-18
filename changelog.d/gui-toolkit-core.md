### App toolkit core (ADR-0033 step 4)

- `toren-gui` gains the `app` feature: a declarative `App` trait (`title`, `update`, `view`, `key`) with column, row, grid, label and button elements.
- Focus follows widget identity across rebuilds; Tab/Shift+Tab, Enter/Space and pointer press/release drive buttons; disabled buttons are skipped.
- Every visible string is a `Text` from Fluent (`toren-i18n`) or explicit data; language and decimal separator switch live.
- Text is shaped with Cosmic Text 0.19.0 and drawn with theme roles from ADR-0028; Noto Sans Regular (OFL 1.1) is bundled through the `bundled-font` feature.
- Apps expose a semantic tree (role, name, focus, disabled, bounds) for tests and later accessibility.
