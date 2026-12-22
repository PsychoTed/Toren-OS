### GUI: typing without the lag

- A typed letter took a redraw of the whole window: the terminal drew every character again, the
  compositor copied the frame twice, byte by byte, and painted wallpaper and other windows below it
  first. Now the terminal draws the characters that changed, and only that rectangle is copied and
  put on the screen. In QEMU without KVM at 3840 x 2160, from key to screen: 166 ms before and 6 ms
  now in the standard window, more than 1 s before and about 25 ms now in full screen.
- GUI protocol 14: `Submit` may name the part of the frame that changed, and `SelectWake` gives the
  compositor a notification to raise when the app has an event to read. The terminal no longer polls
  every 16 ms (up to 26 ms with the kernel's timer): keys, output and theme changes wake it.
- The compositor copies frames eight bytes at a time, trades buffers instead of copying a whole
  frame a second time, and paints nothing below a window that covers the changed part. This helps
  every app.
- The compositor could run out of its 16 KiB stack while it drew the open menu during another
  window's frame; the desktop would have restarted. Its startup code now gives its stack back.
- `gui-control-server/test-latency`: a test image that shows how long each typed key takes
  (`docs/HWTEST.md`).
