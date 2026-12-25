### GUI: Change the size of everything without a restart

- `display.scale` now changes the running desktop: panels, title bars, open windows and Linux programs
  follow at once. Before, the desktop had to be started again. A window's last picture is stretched until its app
  has drawn at the new size.
- Settings has a new page, Display, with the sizes 100 to 200 % and Automatic. A press shows the size at
  once, and the desktop asks "Keep this size?". Without an answer the old size returns after 15 seconds.
- A size that leaves less than 480 x 320 logical pixels of the screen is not used: the desktop takes the largest one
  that fits, and logs it.
