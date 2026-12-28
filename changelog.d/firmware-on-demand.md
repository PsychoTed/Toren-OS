### Added
- **Firmware for more built-in Wi-Fi cards:** Intel's from the 1000 to the BE200, and MediaTek's MT7922. It is not in the Linux
  guest's memory: Linux asks for the file that its card needs, and `vm-host` sends it. Images get it with the guest `driver-vm-6.18.70-5`,
  and are then 14 MB larger.
