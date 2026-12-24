### The text console draws only what changes, once per write

- Text that is written together now scrolls the screen once instead of once for each line, and only the characters that differ from what the screen shows are drawn, in whole rows of pixels (#806). In QEMU a page of 200 KB went from about 35 s to 9 s, and the test `usb-net` from 125 s to 72 s (DOS-270). Not yet measured on a real machine.
- A kernel panic while the desktop owns the screen draws the whole text screen, so that the desktop no longer shows through the message.
