### TFS: precise security claims after external review
- TFS.md states exactly what the BLAKE3 change preserves (tag verified before a copy is accepted; 128-bit checksum as long as the old truncated SHA-384; full BLAKE3 on unencrypted blocks does not stop offline modification).
- Gen5 NVMe estimate corrected to about 8-12 cores at the measured 1.2-1.8 GB/s per core.
- New explicit requirements: every unlock and recovery path rests on a strong secret or a key absent from the disk image; detecting rollback of a genuine older superblock needs trusted state outside the disk.
