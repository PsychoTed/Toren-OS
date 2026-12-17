### TFS encryption, step 2: unlocking the disk at boot

- New boot module `unlock` (user/unlock): when the file service found an encrypted pool, it
  asks on the text console for the password (echoed as `*`) or, after Tab, the 24 recovery
  words (four letters per word are enough; taken off the screen after each try), before the
  shell or the desktop starts. Wrong secrets ask again; Ctrl+C continues with the disk locked.
  It ends at once on unencrypted or RAM pools. No heap: its allocator refuses everything.
- Kernel: a third `tfs-server` endpoint, `tfs-unlock`, whose only sender goes to `unlock`
  (`fs::unlock_grant`); `user_shell::unlock_disk` runs it after the file service starts.
- QEMU cases `tfs-unlock` and `tfs-unlock-recovery`: an encrypted test pool made on the host
  (`write_unlock_test_pool`, `tests/gpt_disk.py sealed`) is locked at boot, a wrong password
  is refused, the password or the recovery words open it, files read and write after.
