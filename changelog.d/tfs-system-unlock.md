### File service: unlocking the system for changes

- `tfs-server` can unlock the system for the file manager (ADR-0064): it checks the disk's password, saves a snapshot first and opens for ten minutes, for that running Files alone. After five wrong passwords it waits a minute, and longer each time. The view that asks for the password comes in a later step, so nothing can be changed yet.
- TFS: `Keystore::secret_check` tells whether a secret opens a pool that is already open.
