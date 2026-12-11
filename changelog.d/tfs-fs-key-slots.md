### TFS: file system on key slots (format v0.14)
- `Fs::create_sealed` / `Fs::open_sealed`: the file system on a pool with key slots.
- Each encrypted volume gets its own random key generation when it is created; its snapshots share it.
- `Fs::create_volume_with(.., VolumeOptions { system, encryption_off })`: the choice is stored as flags in the volume record, so a volume with encryption off keeps writing unencrypted after a remount. The system volume can never have encryption off (`SystemVolumeUnencrypted`; such a record is invalid). `VolumeInfo` shows both flags.
