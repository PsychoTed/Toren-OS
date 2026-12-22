### Documentation: a front page that explains Toren, and one list of all protections

- README.md starts with what Toren is, a picture of the desktop and the text terminal, and a short table of protections marked as working, partly there or planned. The history of each version is in CHANGELOG.md, and the commands and folders are folded away at the end.
- SECURITY_MODEL.md has a new section, "Protections: what exists today": every protection with its state and its limits, checked against the code.
- Corrected statements that were out of date: the shell no longer runs in the kernel, disks can be installed encrypted, programs can use floating point, and the kernel image is not signed yet.
- Names a gap that no document mentioned: page table isolation against Meltdown is missing (DOS-247, #756).
