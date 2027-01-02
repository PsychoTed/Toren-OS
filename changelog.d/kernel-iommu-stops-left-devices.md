### A device that the firmware left running is turned off when it goes on reaching for memory

- On an HP laptop (AMD E2) the log said every ten seconds "goes on, so its driver loses it" about a device that no driver has. The IOMMU stopped its accesses, but nothing stopped the device. Its bus mastering is now turned off, and that is said once (DOS-377).
- One device gets at most ten lines about stopped accesses, so that it does not hide another one.
