# The driver VM's guest: build and try it

The Linux guest of [docs/DRIVER_VM.md](../../docs/DRIVER_VM.md). This directory holds our own files only: the
kernel configuration, the guest's one program (`init/`) and the build scripts. No Linux code is
here; `fetch-source.sh` downloads it, a long-term version, and takes one file out of a Makefile. It can be tried in
plain QEMU, without Toren.

Everything that a Toren image carries, with the source and licenses that must go with it:
`tools/driver-vm/build-release.sh $W $W/out`, about four minutes on four cores. The rest of this page is for work on the parts.
GitHub runs the same script (`.github/workflows/driver-vm.yml`), tests the result in Toren and, on main,
publishes it under the name in `guest.txt`. **A new guest:** give it a new name there and the checksums that the build prints;
merging that publishes it. Then copy the file to `image.txt` in the next pull request, and images have it.
`driver-update.yml` does all of this every week for a newer Linux and newer firmware, in pull requests that a person merges.

```sh
W=/tmp/driver-vm                                   # outside the repository
tools/driver-vm/fetch-source.sh $W/linux
tools/driver-vm/build-kernel.sh $W/linux $W/reference net reference
tools/driver-vm/build-initramfs.sh $W/initramfs.gz
tools/driver-vm/try.sh $W/reference/arch/x86/boot/bzImage $W/initramfs.gz
```

The same Linux inside Toren, started by `user/vm-host` (`make test-driver-vm-emulated` on a machine without KVM): until its
init program runs, then with a USB network adapter of QEMU's that Toren hands over. The second needs the kernel with USB
drivers:

```sh
tools/driver-vm/build-kernel.sh $W/linux $W/wifi net wifi-usb pci wifi-pci
make test-driver-vm DRIVER_VM_LINUX=$W/wifi/arch/x86/boot/bzImage DRIVER_VM_RAMDISK=$W/initramfs.gz
```

The guest's side of that alone, with an adapter imitated by a script:

```sh
tools/driver-vm/try-usb.sh $W/wifi/arch/x86/boot/bzImage $W/initramfs.gz
```

Joining an imitated Wi-Fi network, with WPA3 and WPA2, right and wrong passwords, a network that hides its name, and the
list of networks in reach:

```sh
tools/driver-vm/build-login.sh $W/login
tools/driver-vm/build-kernel.sh $W/linux $W/ap net reference wifi-usb pci try-ap
tools/driver-vm/try-wifi.sh $W/ap/arch/x86/boot/bzImage $W/login   # as root
```

The same access point in Toren, joined with the shell's `wifi` (emulated virtualization, so any machine can run it):

```sh
cargo build --locked --release --target x86_64-unknown-linux-musl --manifest-path tools/driver-vm/try-ap/Cargo.toml
mkdir $W/first && cp tools/driver-vm/try-ap/target/x86_64-unknown-linux-musl/release/driver-vm-try-ap $W/first/init
tools/driver-vm/build-initramfs.sh $W/initramfs-ap.gz $W/first/init $W/login/wpa_supplicant $W/login/hostapd
make test-driver-vm-wifi DRIVER_VM_LINUX=$W/ap/arch/x86/boot/bzImage DRIVER_VM_RAMDISK=$W/initramfs-ap.gz \
    DRIVER_VM_FIRMWARE=$W/firmware-ap   # from build-test-guest.sh
make test-driver-vm-wifi-panel DRIVER_VM_LINUX=$W/ap/arch/x86/boot/bzImage DRIVER_VM_RAMDISK=$W/initramfs-ap.gz   # from the desktop
```

What a real Wi-Fi card needs, the login program and the firmware, goes into the initial RAM disk:

```sh
tools/driver-vm/fetch-firmware.sh $W/firmware $W/driver-vm-firmware   # the second for Toren, for cards that need more
tools/driver-vm/build-initramfs.sh $W/initramfs-wifi.gz $W/login/wpa_supplicant $W/firmware
```

**The sound guest** is another one, with a kernel and a program of its own ("Sound" in [docs/DRIVER_VM.md](../../docs/DRIVER_VM.md)).
No image has it yet. In plain QEMU it plays a tone, which is recorded and looked at:

```sh
tools/driver-vm/build-kernel.sh $W/linux $W/sound sound try-sound   # without try-sound for Toren
GUEST=sound tools/driver-vm/build-initramfs.sh $W/sound.gz
tools/driver-vm/try-sound.sh $W/sound/arch/x86/boot/bzImage $W/sound.gz 1024 256   # frames in a period: 21 and 5 ms
CARD=ac97 tools/driver-vm/try-sound.sh $W/sound/arch/x86/boot/bzImage $W/sound.gz 1024
```

**The lists of devices** (`devices/`) follow from the drivers that a guest has. After a change of Linux or of a `.config` here:

```sh
tools/driver-vm/device-list.py network $W/wifi     # and: sound $W/sound, graphics $W/graphics, built with `graphics` alone
```

**The graphics guest** (ADR-0071, step 5) is begun: `graphics.config` is its Linux. Whether a card starts with that Linux and Mesa, and draws, is
tried first without Toren, on a stick that starts Linux directly ("Graphics" in [docs/DRIVER_VM.md](../../docs/DRIVER_VM.md)). It has no driver for the
disks inside the computer.

```sh
tools/driver-vm/build-kernel.sh $W/linux $W/try-graphics graphics try-graphics
tools/driver-vm/try-graphics-stick.sh $W/try-graphics/arch/x86/boot/bzImage MESA FIRMWARE vendor/limine-12.13.0 $W/stick.img
```

`MESA` is a directory with Mesa's `libvulkan_*.so`. Built from Mesa 26.2.4 with `-Dvulkan-drivers=nouveau,amd,intel,intel_hasvk -Dgallium-drivers=
-Damd-use-llvm=false -Dplatforms= -Dglx=disabled -Degl=disabled -Dgbm=disabled -Dopengl=false` they need no LLVM on the stick. `FIRMWARE` has the files of
Ubuntu's `linux-firmware-*-graphics` packages. To try the stick in QEMU, lay Ubuntu's `libvulkan_lvp.so`, which draws on the CPU, beside the others, and set
`CMDLINE=STEPS=1` for less work in each picture. `build-nvk.sh` and
`fetch-graphics-firmware.sh`, below, get them for NVIDIA's cards only.

To try a card that Toren lends, `build-kernel.sh $W/linux $W/graphics graphics` makes the guest's Linux, and `try-graphics-guest.sh MESA FIRMWARE $W/graphics.gz` a RAM disk
whose program draws and then lets the guest crash. They are the boot modules `driver-vm-graphics-linux` and `driver-vm-graphics-ramdisk`. The RAM disk may have 64 MiB packed, and
the guest has 192 MiB for all of it, so `FIRMWARE` should have one card's files.

The guest that Toren's programs draw through has the same boot modules, and its RAM disk comes from

```sh
tools/driver-vm/build-kernel.sh $W/linux $W/graphics graphics
tools/driver-vm/build-nvk.sh $W/nvk                          # Mesa's driver for NVIDIA's cards, four minutes on four cores
tools/driver-vm/fetch-graphics-firmware.sh $W/nvidia         # for the RTX 20 and GTX 16 series
tools/driver-vm/build-graphics.sh $W/graphics-parts $W/nvk $W/nvidia/lib/firmware $W/graphics.gz
```

which also builds virglrenderer (`build-renderer.sh`). The shell command `graphics` tells whether it answers. To try it without a card, add `try-lavapipe` to the kernel's
fragments, let `MESA` have only Ubuntu's `libvulkan_lvp.so`, and set `PACK=libdeflate,9`, which makes it small enough. It needs `meson`, `ninja`, `mkfs.erofs` (erofs-utils), Vulkan's
loader, and the headers of libdrm, libepoxy and Vulkan.

Needs `gcc`, `make`, `flex`, `bison`, `bc`, `cpio`, the headers of libelf and OpenSSL, QEMU and the Rust target
`x86_64-unknown-linux-musl`. The login program also needs `pkg-config` and the headers and static libraries of
`libnl-3`, `libnl-genl-3` and OpenSSL, and the firmware `curl`, `dpkg-deb` and `zstd`. The kernel takes one to two minutes on four cores.

| File | |
|---|---|
| `guest.txt` | The guest that main publishes |
| `image.txt`, `fetch-guest.sh` | The published guest that `make iso` puts into an image |
| `packages/`, `build-graphics-release.sh`, `licenses-graphics.txt` | The driver package for NVIDIA's cards: what main publishes, and how it is built |
| `try-package.sh` | Starts that package in plain QEMU, without a card |
| `update.py` | Finds the newest Linux and firmware, and writes versions, checksums and release names, for `driver-update.yml` |
| `linux-key.asc` | The key of Linux's stable maintainer: `update.py` takes only versions that are signed with it |
| `apply-change.sh`, `test-update.py` | What that job may change in the repository, and the tests of it and of the signature |
| `license.sh` | A license of the firmware, wherever Ubuntu's package has it |
| `devices/`, `device-list.py` | Which PCI devices each guest has drivers for |
| `build-release.sh`, `licenses.txt` | The whole guest, its source and its licenses |
| `build-test-guest.sh` | After it: the same guest with the imitated access point, and the one that attacks |
| `fetch-firmware.sh`, `pack-firmware.sh` | The firmware: some in the RAM disk, the rest in an archive from which Toren gives Linux what it asks for |
| `base.config` | What every guest has. No loadable modules |
| `net.config` | The network guest: whole frames, no IP |
| `sound.config`, `sound/` | The sound guest: its drivers and its one program. No network at all |
| `try-sound.sh`, `try-sound.config`, `sound-tone.py` | The sound guest in plain QEMU, and Toren's side of it |
| `reference.config` | PCI and the card QEMU imitates, only for `try.sh` |
| `pci.config` | PCI and wired network cards on it, for a card that Toren lends to the guest |
| `wifi-usb.config` | Wi-Fi drivers for USB devices and the port that Toren forwards them to |
| `init/` | Passes frames between the network card and Toren, plugs in a forwarded USB device and joins the Wi-Fi network that Toren names |
| `usb-card.py` | An imitated USB network adapter that answers forwarded transfers, for `try-usb.sh` |
| `try-lend/`, `try-lend.config` | A guest that does its worst with the network card it is lent, only for `make test-driver-vm-attack` |
| `try-ap/`, `try-ap.config` | The imitated access point, only for `try-wifi.sh` and `make test-driver-vm-wifi` |
| `wifi-join.py` | Asks the guest to join a network, or which there are, for `try-wifi.sh` |
| `peer/` | Toren's side in `try.sh`: the protocol code of `user/net-service` on the host |

`build-kernel.sh` stops if Kconfig dropped an option that a fragment asks for.
