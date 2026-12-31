### Tests: a GUI check that fails keeps a picture of the screen (GUI-176)

- The picture is in `build/gui-failures/`, and with the failed job on GitHub. The log does not hold what a terminal window shows, so a lost key could not be told apart from something that was not drawn.
