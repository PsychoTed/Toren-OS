### Apps: only what changed is drawn (GUI-133)

- A toolkit app painted its whole window for every change, which at 3840 x 2160 made Halo Deal lag
  in full screen. The toolkit now compares each frame with the last one, piece by piece, and paints
  only the rectangle around what differs (`Ui::repaint`); only that rectangle is converted, copied
  and put on the screen. Dragging a card at 4K in QEMU without KVM: 10.4 s a frame before, 0.9 s
  now. Apps need no change.
- Toolkit apps sleep until the compositor or the settings wake them (protocol 14) instead of looking
  for events every 16 ms.
- Shapes inside a canvas that does not span the window no longer go through a mask, so whole paints
  are quicker too.
