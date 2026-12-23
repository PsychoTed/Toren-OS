### Build and tests

- The driver VM's guest is built from Linux 6.18, a long-term version, and `tools/driver-vm/build-release.sh` builds all of it with the source and licenses that must go with it.
- The GitHub workflow `driver-vm` builds that guest, tests it in Toren and publishes it, on main, when `tools/driver-vm/guest.txt` names a new one.
