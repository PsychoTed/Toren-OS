### Hardware test image for outside testers
- New workflow `hwtest-release` (run by hand): builds the hardware test stick image and ISO, boots the stick image in QEMU (must pass, save its log and show no disk serial number) and publishes them as a GitHub pre-release `hwtest-<date>-<commit>` with `SHA256SUMS.txt`. No binaries in the repository.
- The AHCI and NVMe drivers print `serial="(hidden)"` in the hardware test boot (`readonly`), so logs can be posted publicly; normal boots and the installer still show the serial number.
- New issue form "Hardware test report" (machine, image, result, boot entry, log upload, privacy note); docs/HWTEST.md has step-by-step instructions for testers (download, Rufus DD mode/Etcher/dd, Secure Boot off, no USB hubs), linked from the README.
