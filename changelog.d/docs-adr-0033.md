### Docs: ADR-0033 app toolkit API (proposal)

- Declarative views (state, messages, view) for the 0.7 toolkit, the stable widget, layout, input,
  theme, text and accessibility surface, what stays behind `unstable-*` features, and versioning.
- Translations as Fluent `.ftl` files per program with a small `no_std` reader until the `std` port,
  English fallback, live switching when the user changes `locale.language`, the desktop included.
- The calculator as the first vertical slice, with a QEMU case that also switches language.
