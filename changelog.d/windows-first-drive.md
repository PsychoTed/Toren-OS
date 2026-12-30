### New Windows programs start again

- Wine could not make the `C:` that a new Windows program begins with ("apps: no new C: permission denied"), so no new one could start. The start of
  Wine asked for the user's choices about an app in a folder that is no app's own, which tfs-server refuses. Now it does not ask, and Wine gets neither
  network nor sound while it makes a `C:`.
