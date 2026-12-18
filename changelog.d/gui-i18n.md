### GUI: translations through Fluent files (toren-i18n)

- New `no_std` crate `gui/i18n` reads a subset of Project Fluent (`.ftl`): plain messages,
  `{ $variables }`, selections on exact numbers, CLDR plural categories and strings, multi-line
  values. Anything outside the subset is an error with its line number. English is the fallback.
- CLDR plural rules for integers (English, Swedish, German, French and others) and the decimal
  separator per language; `ids_rs` turns a program's `en.ftl` into message ID constants for its
  build script.
- `tools/check-i18n.py` (run in CI): every program's `en.ftl` has `sv`, `de` and `fr` files with the
  same IDs, and no string literal is passed to `Text::data` without a `// i18n: data` reason.
