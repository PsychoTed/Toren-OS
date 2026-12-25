### Change files of the system, and get the originals back

- Files can replace the pictures in `/system/assets` with the user's own (ADR-0064). In the place System, **Change system files…** asks, and the answer is given behind Ctrl+Alt+Del, where no program can listen: the disk's password, or a yes on a system without one. It opens for ten minutes, for that running Files alone, after a snapshot of the changes. The original is never touched, and **Restore the original** brings it back. The desktop does not use a changed wallpaper yet.
- After five wrong passwords there is a wait of a minute, and longer each time.
- The boot menu has **Toren OS (without my changes)**, which starts the desktop with the system's own files. The changes stay on the disk.
- In the view behind Ctrl+Alt+Del, letters typed as a password are never taken for its shortcut keys.
- TFS: `Keystore::secret_check` tells whether a secret opens a pool that is already open.
- Kernel: the managed compositor gets the send side of `tfs-unlock` and the keyboard layout as an argument.
