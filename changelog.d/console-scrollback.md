### Console scrollback and freeze

- The text console keeps the lines that scroll off the top in a bounded
  ring (at most 2,000 lines and 1 MiB of cells, about 1,300 lines at
  1920 px wide). The ring grows 64 lines at a time as lines scroll off,
  never during a panic, so idle RAM only covers what was printed (QEMU
  idle `ram_used_kib` unchanged); without memory it stops growing and
  reuses its oldest lines.
- Page Up/Page Down (with or without Shift) scroll the view a page at a
  time. While scrolled back the view stays on the same lines as new output
  arrives, so a fast boot log can be read; a yellow note on the top row
  says how to get back.
- Pause or Scroll Lock freezes the view (output goes on in the
  background); pressing it again, or any other key, returns to the live
  screen. Any key typed while scrolled back first returns the view, so
  typing never happens out of sight.
- PS/2 Pause (`E1 1D 45 E1 9D C5`) is decoded as one key and no longer
  toggles Ctrl; the USB keyboard driver maps Pause to `E0 46`
  (Ctrl+Pause/Break in set 1).
- New self-test `console_scrollback` (68 self-tests).
- Size: release kernel 524 -> 528 KiB (still over the soft 512 KiB limit
  set before this change, under the hard 640); the history lives on the
  heap, not in the image.
