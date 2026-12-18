### The terminal window is the shell's only window

- `tfs-client` no longer has a GUI window or a line editor of its own (`window.rs`, `editor.rs` removed). It is again a one-command file client that the shell starts, and it no longer links the GUI toolkit, the font or the settings library.
- The desktop's terminal is the `terminal` module alone: the session launcher's app 0 and a session client named `terminal` start it on a new pseudo-console. There is no fallback to `tfs-client` when an ISO lacks the module. Sessions name the terminal `terminal` (`session --desktop gui-control-server terminal`).
- The session-launcher self-test now requires the window's capabilities to be exactly: the GUI connection, `console-host`, settings, and its own memory and notification. A file-service grant in the window fails the test.
