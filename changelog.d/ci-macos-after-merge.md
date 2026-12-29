### CI: pull requests do not wait for a Mac
- **`tfs-recovery` and `sign-update` are tested on macOS after a merge to main**, and no longer on pull requests. GitHub often had no Mac free, and
  cancelled the job after some 20 minutes of waiting, which looked like a failure. Linux and Windows are tested as before.
