### GUI: shared keyboard layouts (toren-keymap)

- New `no_std` crate `gui/keymap` turns the compositor's set-1 scancodes into logical keys, modifiers
  and typed text for US and Swedish layouts: named keys (F1-F12, Home/End, Insert/Delete, Escape),
  the keypad with Num Lock and the layout's decimal separator (`,` in Swedish), Caps Lock, and AltGr
  only on layouts that have it. The toolkit (ADR-0033) will use it.
- The terminal now uses it instead of its own table; it gains Caps Lock and AltGr+E for `€`.
