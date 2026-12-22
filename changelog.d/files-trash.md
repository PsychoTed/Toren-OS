### Apps: a trash can in Files (ADR-0045)

- Delete moves files and folders to the trash, which has its own place in the sidebar. From there they go back to where they were, or are deleted for good, one by one or all at once. If the old folder is gone it is made again, and a taken name gets a number.
- Shift+Delete skips the trash, after a question. It also works on a full disk, where moving to the trash may not.
- `tfs-server` moves a thing and its old path in one transaction, and empties the trash in small steps (ops 33-36). Other apps never see `/user/.trash`: no folder grant reaches it and the file dialog leaves it out.
