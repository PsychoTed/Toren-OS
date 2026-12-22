### The driver VM's guest joins a Wi-Fi network, tried in plain QEMU

- The guest takes a network's name and password from a virtio port, logs in with `wpa_supplicant` (WPA3, WPA2 or an
  open network) and reports the result: joined, wrong password, not found. `tools/driver-vm/build-login.sh` builds
  the program from its published source.
- `try-wifi.sh` runs it against an imitated access point, with right and wrong passwords, and runs the protocol code of
  `net-service` through it. No real Wi-Fi card has been tried, and Toren cannot start the guest yet.
- Login messages (EAPOL) are no longer passed between the network and Toren.
