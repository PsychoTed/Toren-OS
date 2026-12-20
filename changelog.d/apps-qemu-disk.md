### App QEMU harness: a disk that outlives one run

- `apps/toren_qemu.py`: `Toren(iso, disk=PATH)` attaches a raw image as a virtio disk (a blank 64 MiB one if PATH does not exist), waits for the file service to format or mount it and sets `toren.pool` to `"created"` or `"mounted"`; a pool that fell back to RAM raises with the `tfs-server: WARNING` lines. Two boots on the same image test `toren_app::data` across app starts (GUI-119).
- `apps/README.md`: "Data across app starts" example; with no disk the data folder works in RAM (it was wrongly listed as a reason for `data_ready(false)`).
