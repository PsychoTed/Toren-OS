### Hardware test log on the USB stick

- New `make img-hwtest` (build/toren-x86_64-hwtest.img): the hardware test as a USB stick image
  with GPT partitions `TOREN-TEST` (boot, FAT32), `TOREN-LOGS` (FAT32) and a BIOS boot partition.
  The test saves its log as `TOREN-LOGS\<machine>-<YYYYMMDD>-<HHMMSS>.txt` (docs/HWTEST.md).
- `xhci-driver storage`: USB mass storage (Bulk-Only Transport, SCSI INQUIRY/TEST UNIT READY/READ
  CAPACITY/READ/WRITE/SYNCHRONIZE CACHE) behind the shared disk service, for root-port devices.
- `fsread putlog`: writes a log file only to the FAT partition named `TOREN-LOGS`.
- Machine names drop a repeated model part (`strix-gl504gv-gl504gv` -> `strix-gl504gv`).
- The `acpi_server` self-test accepts any AML report in the hardware test and puts it in the log.
- The hardware test starts the USB keyboard after the summary; the "Page Up" hint is gone.
