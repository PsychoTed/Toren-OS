# The driver VM's guest: build and try it

The Linux guest of [docs/DRIVER_VM.md](../../docs/DRIVER_VM.md). This directory holds our own files only: the
kernel configuration, the guest's one program (`init/`) and the build scripts. No Linux code is
here; `fetch-source.sh` downloads it unmodified. **Toren cannot start the guest yet**, so it runs in plain
QEMU.

```sh
W=/tmp/driver-vm                                   # outside the repository
tools/driver-vm/fetch-source.sh $W/linux
tools/driver-vm/build-kernel.sh $W/linux $W/reference reference
tools/driver-vm/build-initramfs.sh $W/initramfs.gz # as root: it makes a device node
tools/driver-vm/try.sh $W/reference/arch/x86/boot/bzImage $W/initramfs.gz
```

The same with a USB adapter that is forwarded into the guest, the way the Surface Pro 2's Wi-Fi is meant to work:

```sh
tools/driver-vm/build-kernel.sh $W/linux $W/wifi wifi-usb
tools/driver-vm/try-usb.sh $W/wifi/arch/x86/boot/bzImage $W/initramfs.gz
```

Needs `gcc`, `make`, `flex`, `bison`, `bc`, `cpio`, the libelf headers, QEMU and the Rust target
`x86_64-unknown-linux-musl`. The kernel takes one to two minutes on four cores.

| File | |
|---|---|
| `base.config` | What every guest has. No IP, no loadable modules |
| `reference.config` | PCI and the card QEMU imitates, only for `try.sh` |
| `wifi-usb.config` | Wi-Fi drivers for USB devices and the port that Toren forwards them to |
| `init/` | Passes frames between the network card and Toren, and plugs in a forwarded USB device |
| `usb-card.py` | An imitated USB network adapter that answers forwarded transfers, for `try-usb.sh` |
| `peer/` | Toren's side in `try.sh`: the protocol code of `user/net-service` on the host |

`build-kernel.sh` stops if Kconfig dropped an option that a fragment asks for.
