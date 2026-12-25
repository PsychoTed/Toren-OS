### Fixed: Linux programs build again, and a locked-in program knows the machine's memory

- The Linux runtime did not compile since two changes met on `main` (#967 and #970).
- A program that has locked itself in no longer sees the page where the shell writes how much memory there is. It goes on with what was there when it did that.
