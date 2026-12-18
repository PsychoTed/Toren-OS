### Review finding GUI-082: apps get read-only settings

- New third settings endpoint `settings-read` (get and watch only); `settings-server` serves it on
  its own thread. Toolkit apps and the terminal window get it instead of `settings`, so they follow
  the theme and language but cannot change them. The shell and the compositor keep `settings`.
- `toren_settings::Request::authorize` takes an `Authority` (general, desktop, read).
