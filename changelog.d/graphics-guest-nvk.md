### Graphics: the guest's parts for NVIDIA's cards are built by scripts
- `tools/driver-vm/build-nvk.sh` builds Mesa's Vulkan driver from its source, and `fetch-graphics-firmware.sh` gets the firmware for the RTX 20 and GTX 16 series. No image has the guest yet
  (ADR-0071).
