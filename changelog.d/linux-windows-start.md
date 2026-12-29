### Windows programs start sooner, and a start that fails says so

- A new Windows program gets a `C:` that is already there instead of a copy of one. On a slow disk, such as a USB stick, the copy took minutes. The next
  `C:` is made when no Windows program runs any more.
- While a Linux app or a Windows program starts, the desktop says when that takes longer than usual, and it says so when one ends without having shown
  a window. Until now nothing was shown.
- `apps log <app>` in a terminal shows what an app or a Windows program wrote when it was last started from the desktop, also when it ended at once.
  `apps log` lists those that wrote something.
