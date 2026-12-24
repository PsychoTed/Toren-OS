### A slow flush no longer ends the use of a disk

- A disk gets 15 seconds to write what it has in its cache, instead of 2 (virtio) or 5 (SATA and NVMe). After a timeout Toren uses the disk no more until the next start, so a slow or busy disk could no longer be saved to (DOS-272, #897). Other virtio requests get 5 seconds, as on SATA and NVMe.
