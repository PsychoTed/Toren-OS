### Hardware test log on bigger USB sticks

- The hardware test image written to a USB stick bigger than the image (every real stick) now saves its log: a GPT made for a smaller disk is judged against the size it was made for, and FAT/exFAT partitions on it may be written (`Table::fat_writable`). Toren's own partition on such a table stays read-only, as before.
- The `hwtest-release` workflow checks the image on a 1 GiB stick.
