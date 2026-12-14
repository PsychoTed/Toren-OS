### xHCI command abort watchdog

- Bound command abort to five seconds. Halt if the command ring is still
  running, or restart if it stopped without a completion event (DOS-151).
- Give Disable Slot a fresh 150 ms deadline after failed recovery (DOS-152).
