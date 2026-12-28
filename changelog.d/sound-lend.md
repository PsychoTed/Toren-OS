### Sound: Toren lends the computer's sound controller to a Linux of its own (ABI `lend-sound`, ADR-0071, begun)
- `vm_lend` takes built-in HD Audio controllers from Intel and AMD, only behind an IOMMU. The kernel stops the controller with its own
  reset, before and after, since few have one that PCI knows.
- With the boot option `sound-tone` the guest plays a tone, and Toren prints how late it was. Tried with QEMU's imitated controller, not on a real computer yet. No image has the guest, and nothing else in Toren plays sound.
- A guest that tells the controller to read and write outside its memory is stopped by the IOMMU (test case).
