### Fixed

- Consume app launcher Super chords before they reach the focused client
  (GUI-070), and clamp the menu to the space above the panel.
- Run launcher requests on a separate thread so input and Secure Attention
  continue while the supervisor handles a request.
- Remove the old GUI terminal boot flag. Verify the terminal's file-service
  error when the desktop boots without TFS.
- Disable the app launcher if its worker cannot start and keep the desktop
  and Secure Attention available.
