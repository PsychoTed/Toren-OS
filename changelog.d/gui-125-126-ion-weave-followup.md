### Review findings GUI-125, GUI-126 (Ion Weave follow-up)

- GUI-125: Ion Weave writes a new record only when play stops (pause, help, focus loss, a lost orb, the end), not on every hit during a record run.
- GUI-126: `App::key_release` now gets the app's own press back with `pressed` false, so toggling Num Lock while a keypad arrow is held can no longer leave the key held in the app.
