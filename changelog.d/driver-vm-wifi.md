### Driver VM: join a Wi-Fi network from the shell, and a faster start
- `wifi <network>` asks for the password and lets Linux in the driver VM log in; `wifi` shows the state and `wifi --leave`
  leaves. In QEMU it joins an imitated access point and tells a wrong password from a network that is not there (`make
  test-driver-vm-wifi`). Not tried with a real card yet, and the ordinary images have no driver VM.
- The password goes straight to the driver VM, is never shown and is not kept.
- Linux no longer waits about 8 seconds at every start for an old clock that Toren did not answer for. On an Intel
  i5-3230M it starts in 4.4 seconds instead of 12.
- `tools/driver-vm/fetch-firmware.sh` gets the unmodified firmware of the Surface Pro 2's Wi-Fi card with its license, and
  `build-initramfs.sh` puts it in the guest's RAM disk. Not tried with the card yet.
- A device handed to the driver VM can have 15 endpoints, before 6: a Wi-Fi card with Bluetooth beside it has more than 6.
