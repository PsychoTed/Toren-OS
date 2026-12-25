### GUI: A lower resolution, without a restart

- New setting `display.resolution` = 100 (default), 67 or 50 percent. The desktop draws that share of the screen's
  width and height and enlarges the picture to the whole screen. It applies at once.
- Settings, page Display, shows the sizes in pixels, such as 1920 x 1080 on a 3840 x 2160 screen. The desktop asks
  whether to keep it, and the old one returns after 15 seconds without an answer.
- The screen's own mode does not change. Half is the fastest; two thirds costs about as much as the full size,
  measured on whole 3840 x 2160 frames in a host build, not on real hardware.
- GUI protocol 20: an app can ask for the screen's own size (`AskScreen`).
