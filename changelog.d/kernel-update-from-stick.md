### Update Toren from a USB stick without erasing the disk

- The boot menu entry "Update Toren OS" and the shell command `update` replace the system on an installed disk with the
  one on the stick (ADR-0058, step 1). Files, settings, password and recovery key stay, and so do the settings
  in `toren/boot.conf`. As with `install`, nothing is written before the code on the screen is typed.
- The update can write only the EFI system partition: the partition table stays locked, and the Toren partition is
  opened read-only. A disk that is not exactly as the installer makes it is refused, and so are files from a version this one does not know.
- If the power goes during the update, the disk does not start until `update` has been run from the stick again. It then
  finishes with the same settings.
