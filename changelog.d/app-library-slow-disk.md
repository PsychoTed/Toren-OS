### Apps install faster on a slow disk, and the counter no longer stands still

- An app from Flathub comes in packs of about 10 MB, which become three to four times as much on the disk. The app library counted only what it had fetched, so on a USB stick it stood still for a long time after each pack, and looked stuck. Now what is fetched counts half, and the rest when it is written.
- What the package service writes is saved every 16 MiB or 10 seconds instead of every 4 MiB or second. Firefox with its runtime needs 262 flushes instead of 1,028, and 1,170 MB of writing instead of 1,311. Counted with a simulated stick, that is about a fifth less time. Not measured on a real stick.
