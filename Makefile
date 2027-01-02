# Toren OS – build and run
#
#   make          builds a bootable ISO (BIOS + UEFI) with the release kernel
#                 (no self-tests built in, see docs/TESTING.md "Three kernels")
#   make iso-selftest  the same with the self-tests built in (build/toren-x86_64-selftest.iso)
#   make iso-hwtest    the hardware test ISO for real PCs (build/toren-x86_64-hwtest.iso, docs/HWTEST.md)
#   make img-hwtest    the hardware test USB stick image that saves its log (build/toren-x86_64-hwtest.img)
#   make update-file the system in a file for a running Toren (build/toren.update.unsigned), to be
#                 signed with tools/sign-update, see docs/INSTALLER.md "Update files"
#   make iso SECURE_BOOT_KEY=key.pem SECURE_BOOT_CERT=cert.pem
#                 an ISO that starts with Secure Boot on, see docs/BOOT.md "Secure Boot"
#   make test-secure-boot  tests that in QEMU, with keys made for the test
#   make esp-image   the start partition and the system slot the installer writes (FAT32, with
#                 mtools; build/selector.img and build/system.img), see docs/INSTALLER.md
#   make run      runs in QEMU with a window (BIOS)
#   make run-selftest  the same with the self-tests built in
#   make run-uefi runs in QEMU with UEFI firmware (OVMF)
#   make run-serial  runs without a window, the terminal becomes the system console
#   make check-arm   checks that the kernel compiles for aarch64
#   make test-arm    builds for aarch64 and boots the tests in QEMU's `virt` machine (docs/AARCH64.md)
#   make run-arm     the same system to the shell, in a window
#   make kernel-lint runs clippy on the kernel (denied lints fail)
#   make test        automated tests in QEMU (BIOS + UEFI), see docs/TESTING.md
#   make metrics     shows resource metrics over time (tests/metrics.tsv + tests/metrics.d/)
#   make metrics-add LABEL="PR #15"  adds the latest `make test` measurement (tests/metrics.d/pr-15.tsv)
#   make app-docs    the app API's rustdoc: toren-gui (the toolkit) and toren-app (the Toren
#                 backend, built for the Toren target), see apps/README.md "Documentation"
#   make changelog-check    checks the changelog fragments (changelog.d/)
#   make changelog-preview  shows "Unreleased" with the fragments collected
#   make changelog-release VERSION=0.4  collects the fragments into CHANGELOG.md
#   make release-prepare VERSION=0.5    the same, and gives the system that version (docs/RELEASE.md)

ARCH       ?= x86_64
KERNEL_FEATURES ?=
# Link-time optimization for the kernels, for measuring only (tools/lto-bench.sh):
# empty = the profile in kernel/Cargo.toml (fat), else a cargo value such as `false`.
KERNEL_LTO ?=
KERNEL_CARGO_ENV := $(if $(KERNEL_LTO),CARGO_PROFILE_RELEASE_LTO=$(KERNEL_LTO))
USER_FEATURES ?=
TARGET     := $(ARCH)-unknown-none
# Soft float: a program's SIMD registers must never be used inside the kernel.
TARGET_ARM := aarch64-unknown-none-softfloat
KERNEL_TARGET_DIR ?= target
KERNEL     := kernel/$(KERNEL_TARGET_DIR)/$(TARGET)/release/kernel
# The kernel with the cargo feature `selftest`, in its own target directory so
# the two builds never overwrite each other.
KERNEL_SELFTEST := kernel/target/selftest/$(TARGET)/release/kernel
# The shipped kernel plus the cases of `make test` that type into the shell and use disks
# (cargo feature `test-cases`). Only tests/run.sh puts it on an ISO; `make iso` refuses it.
KERNEL_CASES := kernel/target/test-cases/$(TARGET)/release/kernel
ISO        := build/toren-$(ARCH).iso
ISO_ROOT   ?= build/iso_root
ISO_SELFTEST := build/toren-$(ARCH)-selftest.iso
# One Limine for every image, fixed by its SHA-256. A new version gets a new directory, so that no old one stays in
# use. tools/secure_boot.py names the version that it signs too.
LIMINE_DIR ?= vendor/limine-12.13.0
LIMINE_URL := https://github.com/limine-bootloader/limine/releases/download/v12.13.0/limine-binary.tar.xz
LIMINE_SHA256 := c0cd09ab58756a1c905ef20343a34cf8d9f94e65d6bc4c6315b4b11f2c705a8b
OVMF       ?= /usr/share/ovmf/OVMF.fd
AAVMF      ?= /usr/share/qemu-efi-aarch64/QEMU_EFI.fd
# User programs (user/<name>, static ELF), loaded as boot modules from
# /boot/user/<name> (limine.conf lists them, docs/ABI.md "Process startup").
# Standalone crates (user/<name>, own target directory) and members of the
# user/ workspace (user/target). The workspace has no .cargo/config, so the
# flags for static PIE are given here: the kernel loads each program at a random
# address (docs/ABI.md "Process startup").
USER_PROGRAMS := elftest
USER_WORKSPACE_PROGRAMS := ipc-demo-server ipc-demo-client gui-control-server gui-control-client gui-control-client-alt xhci-driver virtio-blk-driver ahci-driver nvme-driver sdhci-driver gem-driver part-server swap-service disk-manager updater update-check tfs-server tfs-client terminal fsread rhai-runner settings-server theme-reader theme-importer shell unlock hello ticker crash acpi-server i2c-hid-driver linux-runtime net-service sound-service fetch packages driver-service
# The driver VM (docs/DRIVER_VM.md): its program, and the Linux that it runs, which is published apart from Toren and
# fetched into this directory. `make DRIVER_VM=` leaves both out. Test images have it only where a case needs it.
DRIVER_VM ?= vendor/driver-vm
DRIVER_VM_GUEST := driver-vm-linux driver-vm-ramdisk
# What Linux asks for when a card needs it. Guests before driver-vm-6.18.70-5 have none.
DRIVER_VM_GUEST += $(shell sed -n 's/.* \(driver-vm-firmware\)$$/\1/p' tools/driver-vm/image.txt)
# The X server for apps (tools/x11), fetched in the same way. `make X11=` leaves it out: then Steam has no windows that can be read.
X11 ?= vendor/x11
X11_PROGRAMS := xwayland xwayland-satellite
# The guest for sound (docs/SOUND.md). Those before driver-vm-6.18.70-9 have none.
DRIVER_VM_GUEST += $(shell sed -n 's/.* \(driver-vm-sound-[a-z]*\)$$/\1/p' tools/driver-vm/image.txt)
USER_WORKSPACE_PROGRAMS += vm-host
# The apps that the installer puts on the disk, by their ids on Flathub (tools/app-bundle). They are about 630 MB, so CI leaves
# them out, and so does `make LINUX_APPS=`.
LINUX_APPS ?= $(if $(CI),,org.winehq.Wine)
LINUX_APPS_BUNDLE ?= vendor/linux-apps.bundle
iso-selftest iso-hwtest: DRIVER_VM :=
iso-selftest iso-hwtest: X11 :=
iso-selftest iso-hwtest: LINUX_APPS :=
# Built on their own they leave the images of `make iso` alone, which tests/run.sh compares with
# what the installer wrote.
iso-selftest iso-hwtest: SYSTEM_IMAGE := build/system-test.img
iso-selftest iso-hwtest: SYSTEM_SPARSE := build/system-test.sparse
# The commit shown by the boot banner, `ver` and `hwinfo` (hardware reports).
export TOREN_COMMIT ?= $(shell git rev-parse --short=12 HEAD 2>/dev/null)
# When it was made, in seconds since 1970: the order of versions between two releases (user/updater).
export TOREN_COMMIT_TIME ?= $(shell git show -s --format=%ct HEAD 2>/dev/null)
# Apps on the toolkit (ADR-0033): the apps/ workspace (apps/target). Every folder with an
# app manifest (apps/<id>/app.conf, ADR-0036) is one, with a binary and boot module <id>.
APP_PROGRAMS := $(sort $(patsubst apps/%/app.conf,%,$(wildcard apps/*/app.conf)))
# System programs built on the toolkit but not apps (no manifest, never in the Apps menu): the
# trusted file dialog, which the kernel starts with every managed desktop (ADR-0037).
APP_SERVICES := powerbox
APP_FEATURES ?=
USER_TARGET := x86_64-unknown-none
USER_CARGO_FLAGS ?=
# Programs that are built with SSE and use the processor's instructions for AES (ADR-0060). Rust's target
# without an operating system cannot do that, so they are built for musl, with nothing of it linked in.
SSE_TARGET := x86_64-unknown-linux-musl
SSE_PROGRAMS := tfs-server installer
SSE_APPS := music-player
SSE_RUSTFLAGS := --cfg toren --check-cfg=cfg(toren) -C relocation-model=pie -C panic=abort -C link-self-contained=no \
	-C linker=rust-lld -C linker-flavor=ld.lld -C default-linker-libraries=no \
	$(foreach a,-nostdlib -static -pie --no-dynamic-linker -zrelro -znow,-C link-args=$(a))
user_program = user/target/$(if $(filter $(1),$(SSE_PROGRAMS)),$(SSE_TARGET),$(USER_TARGET))/release/$(1)
app_program = apps/target/$(if $(filter $(1),$(SSE_APPS)),$(SSE_TARGET),$(USER_TARGET))/release/$(1)
# APP_FEATURES (`app/feature,app/feature`) of the apps with SSE, and of the others.
comma := ,
app_features = $(subst $(eval) ,$(comma),$(strip $(call $(1),$(SSE_APPS:%=%/%),$(subst $(comma), ,$(APP_FEATURES)))))
# The fonts of the apps: they all read the same ones (ADR-0033 section 5).
FONT_REGULAR := assets/fonts/NotoSans-Regular.ttf
FONT_BOLD := assets/fonts/NotoSans-Bold.ttf
WALLPAPER_THEME := assets/wallpaper/toren-night.toml
ifeq ($(filter --no-default-features,$(USER_CARGO_FLAGS)),)
USER_WORKSPACE_PROGRAMS += image-decoder
WALLPAPER_PNG := $(shell sed -n 's/^wallpaper[[:space:]]*=[[:space:]]*"\([^"]*\)"/\1/p' $(WALLPAPER_THEME))
WALLPAPER_OVERLAY := $(shell sed -n 's/^wallpaper_overlay[[:space:]]*=[[:space:]]*"\([^"]*\)"/\1/p' $(WALLPAPER_THEME))
ifeq ($(WALLPAPER_PNG),)
ifneq ($(origin WALLPAPER_PNG),command line)
$(warning No wallpaper in $(WALLPAPER_THEME): the desktop gets its solid background colour)
endif
endif
endif
# Keep only module entries for wallpaper assets, the driver VM and the apps if they are actually packaged.
# An installed disk takes language and keyboard layout from toren/boot.conf (ADR-0028), which
# the installer writes: the default entries leave them off the boot line, which would win. The file
# lies in the selector, and not in the system slot (ADR-0058). That is the disk's partition 1, unless Toren was
# installed beside other partitions: then the installer writes the number, in the three digits it has here.
# With Secure Boot, Limine refuses a file that is written on the machine: boot/selector hands it over (docs/BOOT.md).
boot_conf_config = sed -e 's/^\(    cmdline:.*\)lang=en keymap=us */\1/' -e '/^    cmdline: *$$/d' \
	$(if $(SECURE_BOOT_KEY),,-e '/^    path: boot():\/boot\/kernel$$/a\    module_path: boot(001):/toren/boot.conf')
# An installed disk starts without a menu on the screen and without Limine's line for every file: the
# screen is black until Toren's picture. A key in the first three seconds shows the menu.
quiet_config = sed -e 's/^timeout: .*/timeout: 3\nquiet: yes/'
# Expand the `# apps` line of every boot entry into one module per app manifest.
apps_config = awk -v apps="$(APP_PROGRAMS) $(APP_SERVICES)" '/^    \# apps: /{ n = split(apps, a, " "); \
	for (i = 1; i <= n; i++) print "    module_path: boot():/boot/user/" a[i]; next } 1'
wallpaper_config = sed $(if $(WALLPAPER_PNG),,-e '/module_path:.*\/wallpaper\.png$$/d' -e '/module_path:.*\/image-decoder$$/d') $(if $(WALLPAPER_OVERLAY),,-e '/module_path:.*\/overlay\.png$$/d') $(if $(DRIVER_VM),,-e '/module_path:.*\/vm-host$$/d' -e '/module_path:.*\/driver-vm-[a-z-]*$$/d') $(if $(X11),,-e '/module_path:.*\/xwayland\(-satellite\)*$$/d') $(if $(LINUX_APPS),,-e '/module_path:.*\/linux-apps\.bundle$$/d') $(if $(filter driver-vm-firmware,$(DRIVER_VM_GUEST)),,-e '/module_path:.*\/driver-vm-firmware$$/d') $(if $(filter driver-vm-sound-linux,$(DRIVER_VM_GUEST)),,-e '/module_path:.*\/driver-vm-sound-[a-z]*$$/d') -e ''
# TEXT_FIRST=1: an ISO for the tests that type commands in the shell. Its first choice is "Toren OS (text)" and not the
# desktop, unless LIMINE_CONFIG has chosen an entry.
text_config = awk '/^default_entry:/{ chosen = 1 } /^\//{ n++ } $$0 == "/Toren OS (text)" && !text{ text = n } \
	{ all = all $$0 "\n" } END { if (!text) exit 1; if (!chosen) sub(/\ntimeout:/, "\ndefault_entry: " text "&", all); printf "%s", all }'
first_config = $(if $(TEXT_FIRST),$(text_config),cat)
# The target has no vector registers for the compiler: AVX2 code in curve25519-dalek crashes it, and
# libcrux would build its own (user/toren-tls).
USER_RUSTFLAGS := -C relocation-model=pic --cfg curve25519_dalek_backend="serial"
export LIBCRUX_DISABLE_SIMD256 := 1
export LIBCRUX_DISABLE_SIMD128 := 1
# The installer (user/installer) carries the start partition's image and the digest of the system's, so it is built after them, on its own.
INSTALLER := installer
SELECTOR_IMAGE := build/selector.img
SELECTOR_SPARSE := build/selector.sparse
SYSTEM_IMAGE := build/system.img
SYSTEM_SPARSE := build/system.sparse
# The system that the last built installer knows: one `make` for two ISOs builds only one installer.
INSTALLED_SYSTEM := build/system.image
# The kernel and the programs as they go on a disk or an ISO, without symbols, and the symbols of
# each build (docs/TESTING.md, "Crash logs").
PACKED := build/packed
DRIVER_LISTS := $(patsubst %,tools/driver-vm/devices/%.txt,network sound graphics)
# The files of a system slot, before they are an image.
SLOT := build/slot
SYMBOLS := build/symbols/$(or $(TOREN_COMMIT),unknown)
QEMU_FLAGS := -M q35 -cpu max -m 512M -cdrom $(ISO) -no-reboot

.PHONY: all driver-vm-guest linux-apps user user-sse test-fetch test-packages test-updater test-large-installer update-file installer esp-image kernel kernel-selftest kernel-cases iso iso-selftest iso-hwtest img-hwtest pack-iso test-secure-boot run run-selftest run-uefi run-serial check-arm user-arm test-arm run-arm kernel-lint app-docs test test-build-checks metrics metrics-add \
        changelog-check changelog-preview changelog-release release-prepare test-virtual-guest test-virtual-guest-extended test-virtual-guest-restrictions test-virtual-machine test-virtual-guest-panic \
        test-virtual-guest-emulated test-driver-vm test-driver-vm-emulated test-driver-vm-wifi test-driver-vm-wifi-panel test-driver-vm-wifi-install test-driver-vm-attack test-driver-vm-sound test-sound-panel test-driver-package clean

all: iso

kernel:
	cd kernel && $(KERNEL_CARGO_ENV) cargo build --locked --release --target $(TARGET) --target-dir $(KERNEL_TARGET_DIR) $(if $(KERNEL_FEATURES),--features '$(KERNEL_FEATURES)')

user: user-sse wine-dialogs
	for p in $(USER_PROGRAMS); do (cd user/$$p && cargo build --locked --release) || exit 1; done
	TOREN_WINE_DIALOGS=$(abspath $(WINE_DIALOGS)) RUSTFLAGS='$(USER_RUSTFLAGS)' cargo build --locked --manifest-path user/Cargo.toml --release --target $(USER_TARGET) --workspace $(addprefix --exclude ,$(SSE_PROGRAMS)) $(USER_CARGO_FLAGS) $(if $(USER_FEATURES),--features $(USER_FEATURES))
	RUSTFLAGS='$(USER_RUSTFLAGS)' cargo build --locked --manifest-path apps/Cargo.toml --release --target $(USER_TARGET) --workspace $(addprefix --exclude ,$(SSE_APPS)) $(addprefix --features ,$(call app_features,filter-out))

# What gives Windows programs the desktop's dialog for files (user/wine-dialogs). linux-runtime carries it.
WINE_DIALOGS := build/wine-dialogs
.PHONY: wine-dialogs
wine-dialogs:
	mkdir -p $(WINE_DIALOGS)
	cd user/wine-dialogs/ask && cargo build --locked --release
	cd user/wine-dialogs/dll && cargo build --locked --release --target x86_64-pc-windows-msvc --target i686-pc-windows-msvc
	cp user/wine-dialogs/ask/target/x86_64-unknown-none/release/ask $(WINE_DIALOGS)/ask
	cp user/wine-dialogs/dll/target/x86_64-pc-windows-msvc/release/comdlg32.dll $(WINE_DIALOGS)/comdlg32-x86_64.dll
	cp user/wine-dialogs/dll/target/i686-pc-windows-msvc/release/comdlg32.dll $(WINE_DIALOGS)/comdlg32-i386.dll

user-sse:
	RUSTFLAGS='$(SSE_RUSTFLAGS)' cargo $(or $(SSE_CARGO),build) --locked --manifest-path user/Cargo.toml --release --target $(SSE_TARGET) $(addprefix -p ,$(filter-out $(INSTALLER),$(SSE_PROGRAMS))) $(SSE_ARGS)
	RUSTFLAGS='$(SSE_RUSTFLAGS)' cargo $(or $(SSE_CARGO),build) --locked --manifest-path apps/Cargo.toml --release --target $(SSE_TARGET) $(addprefix -p ,$(SSE_APPS)) $(addprefix --features ,$(call app_features,filter)) $(SSE_ARGS)

# Secure Boot (docs/BOOT.md): with a key and its certificate (PEM files) the images start on a computer
# that trusts that certificate. Without them they are as before.
SECURE_BOOT_KEY ?=
SECURE_BOOT_CERT ?=
ifneq ($(if $(SECURE_BOOT_KEY),1),$(if $(SECURE_BOOT_CERT),1))
$(error Set both SECURE_BOOT_KEY and SECURE_BOOT_CERT, or neither)
endif

# The first program on a disk that is made with a key, instead of a Limine (ADR-0058).
SELECTOR := boot/selector/target/x86_64-unknown-uefi/release/selector.efi
# The program behind "Start Toren OS from the disk" on the ISO.
START_DISK := boot/selector/target/x86_64-unknown-uefi/release/start-disk.efi
.PHONY: selector
selector:
	cd boot/selector && cargo build --locked --release --target x86_64-unknown-uefi

# What the installer writes on a disk (ADR-0058, step 2), laid out here on the build host as two
# FAT32 images. The system, for one slot: Limine, limine.conf without the install and update
# entries, the kernel and the user programs (not the installer). tools/slot_image.py makes it for the
# small slots of a converted disk as long as it fits there, and then for the large ones
# (LARGE_SLOT=1: at once, to try it). The selector, for the EFI system partition: Limine, the menu that starts a slot, and boot.conf. The
# installer replaces both of those files, so the menu here is only a place of the right size.
esp-image: kernel user driver-vm-guest x-server $(LIMINE_DIR) $(if $(SECURE_BOOT_KEY),selector)
	mkdir -p build
	python3 -I tests/check-shipped-kernel.py $(KERNEL)
	python3 -I tests/check-kernel-stack.py $(KERNEL)
	rm -rf $(SLOT) && mkdir -p $(SLOT)/EFI/BOOT $(SLOT)/boot/limine $(SLOT)/boot/user $(if $(DRIVER_VM)$(X11),$(SLOT)/licenses)
	cp $(LIMINE_DIR)/BOOTX64.EFI $(SLOT)/EFI/BOOT/BOOTX64.EFI
	awk '/^\/[^\/]/{ skip = ($$0 == "/Install or update") } !skip' "$(LIMINE_CONFIG)" | $(wallpaper_config) | $(apps_config) | $(boot_conf_config) | $(quiet_config) > build/limine-disk.conf
	cp build/limine-disk.conf $(SLOT)/boot/limine/limine.conf
	rm -rf $(PACKED)
	tools/strip-programs.sh $(PACKED) $(SYMBOLS) $(KERNEL)
	tools/strip-programs.sh $(PACKED)/user $(SYMBOLS) \
		$(foreach p,$(USER_PROGRAMS),user/$p/target/$(USER_TARGET)/release/$p) \
		$(foreach p,$(USER_WORKSPACE_PROGRAMS),$(call user_program,$p)) \
		$(foreach p,$(APP_PROGRAMS) $(APP_SERVICES),$(call app_program,$p))
	# Which cards the guests have drivers for (ADR-0071).
	cat $(DRIVER_LISTS) > $(PACKED)/user/driver-list
	# And which packages with such a guest can be fetched, for which cards.
	sh tools/driver-vm/package-list.sh $(wildcard tools/driver-vm/packages/*.txt) > $(PACKED)/user/driver-packages
	cp $(PACKED)/kernel $(SLOT)/boot/kernel
	cp $(PACKED)/user/* $(SLOT)/boot/user/
	cp $(FONT_REGULAR) $(SLOT)/boot/user/font-regular.ttf
	cp $(FONT_BOLD) $(SLOT)/boot/user/font-bold.ttf
	$(if $(WALLPAPER_PNG),cp "assets/wallpaper/$(WALLPAPER_PNG)" $(SLOT)/boot/user/wallpaper.png)
	$(if $(WALLPAPER_OVERLAY),cp "assets/logo/$(WALLPAPER_OVERLAY)" $(SLOT)/boot/user/overlay.png)
	$(if $(X11),cp $(addprefix $(X11)/,$(X11_PROGRAMS)) $(SLOT)/boot/user/)
	$(if $(X11),cp $(X11)/x11-licenses.txt $(SLOT)/licenses/x11.txt)
	$(if $(DRIVER_VM),cp $(addprefix $(DRIVER_VM)/,$(DRIVER_VM_GUEST)) $(SLOT)/boot/user/)
	$(if $(DRIVER_VM),cp $(DRIVER_VM)/driver-vm-licenses.txt $(SLOT)/licenses/driver-vm.txt)
	$(if $(SECURE_BOOT_KEY),python3 -I tools/secure_boot.py slot $(SLOT) "$(SECURE_BOOT_KEY)" "$(SECURE_BOOT_CERT)")
	python3 -I tools/slot_image.py $(SLOT) $(SYSTEM_IMAGE) $(if $(LARGE_SLOT),--large)
	fsck.fat -n $(SYSTEM_IMAGE)
	python3 -I tools/esp_sparse.py $(SYSTEM_IMAGE) $(SYSTEM_SPARSE)
	rm -f $(SELECTOR_IMAGE)
	mformat -C -i $(SELECTOR_IMAGE) -T 73728 -h 64 -s 32 -c 1 -F -v TOREN-ESP ::
	mmd -i $(SELECTOR_IMAGE) ::/EFI ::/EFI/BOOT ::/boot ::/boot/limine ::/toren
	$(if $(SECURE_BOOT_KEY),python3 -I tools/secure_boot.py program $(SELECTOR) build/selector-signed.efi "$(SECURE_BOOT_KEY)" "$(SECURE_BOOT_CERT)")
	mcopy -i $(SELECTOR_IMAGE) $(if $(SECURE_BOOT_KEY),build/selector-signed.efi,$(LIMINE_DIR)/BOOTX64.EFI) ::/EFI/BOOT/BOOTX64.EFI
	printf '%-511s\n' '# The installer writes the start menu here.' > build/limine-selector.conf
	mcopy -i $(SELECTOR_IMAGE) build/limine-selector.conf ::/boot/limine/limine.conf
	python3 -I tools/boot_conf.py build/boot.conf
	mcopy -i $(SELECTOR_IMAGE) build/boot.conf ::/toren/boot.conf
	fsck.fat -n $(SELECTOR_IMAGE)
	python3 -I tools/esp_sparse.py --selector $(SELECTOR_IMAGE) $(SELECTOR_SPARSE)

# Fetched once and checked every time.
driver-vm-guest:
	$(if $(DRIVER_VM),tools/driver-vm/fetch-guest.sh $(DRIVER_VM))

.PHONY: x-server
x-server:
	$(if $(X11),tools/driver-vm/fetch-guest.sh $(X11) tools/x11/image.txt)

# Asks Flathub for newer ones at most once a day.
linux-apps:
	$(if $(LINUX_APPS),mkdir -p $(dir $(LINUX_APPS_BUNDLE)))
	$(if $(LINUX_APPS),cargo run --quiet --locked --release --manifest-path tools/app-bundle/Cargo.toml -- $(LINUX_APPS_BUNDLE) $(LINUX_APPS))

# `fetch` that trusts an authority of toren-tls's tests, for the case `usb-net` (tests/run.sh), as the file TEST_FETCH.
test-fetch:
	RUSTFLAGS='$(USER_RUSTFLAGS)' cargo build --locked --manifest-path user/Cargo.toml --release --target $(USER_TARGET) --target-dir build/test-fetch -p fetch --features test-authority
	cp build/test-fetch/$(USER_TARGET)/release/fetch "$(TEST_FETCH)"

# `packages` that installs from the repository in toren-flatpak's tests, for the same case, as the file TEST_PACKAGES, and a
# `shell` that lets it reach the home network, where the test's server is, as TEST_SHELL.
test-packages:
	RUSTFLAGS='$(USER_RUSTFLAGS)' cargo build --locked --manifest-path user/Cargo.toml --release --target $(USER_TARGET) --target-dir build/test-fetch -p packages -p shell --features packages/test-repository,shell/test-repository
	cp build/test-fetch/$(USER_TARGET)/release/packages "$(TEST_PACKAGES)"
	cp build/test-fetch/$(USER_TARGET)/release/shell "$(TEST_SHELL)"

# `updater` that trusts the key in the file TEST_UPDATE_KEY too, for the case `update-file` (tests/run.sh), as the file TEST_UPDATER.
# And `update-check`, which also trusts the notice key TEST_NOTICE_KEY, for the case `usb-net`, as the file TEST_UPDATE_CHECK.
# And `tfs-server` with a higher security version, for `update-file`, as the file TEST_FILES.
test-updater:
	TOREN_UPDATE_TEST_KEY="$(abspath $(TEST_UPDATE_KEY))" TOREN_NOTICE_TEST_KEY="$(abspath $(TEST_NOTICE_KEY))" RUSTFLAGS='$(USER_RUSTFLAGS)' cargo build --locked --manifest-path user/Cargo.toml --release --target $(USER_TARGET) --target-dir build/test-updater -p updater --features test-key
	$(if $(TEST_UPDATER),cp build/test-updater/$(USER_TARGET)/release/updater "$(TEST_UPDATER)")
	$(if $(TEST_FILES),RUSTFLAGS='$(SSE_RUSTFLAGS)' cargo build --locked --manifest-path user/Cargo.toml --release --target $(SSE_TARGET) --target-dir build/test-updater -p tfs-server --features test-security && cp build/test-updater/$(SSE_TARGET)/release/tfs-server "$(TEST_FILES)")
	$(if $(TEST_UPDATE_CHECK),cp build/test-updater/$(USER_TARGET)/release/update-check "$(TEST_UPDATE_CHECK)")

SIGN_UPDATE := tools/sign-update/target/release/sign-update
UPDATE_FILE := build/toren.update.unsigned
OS_VERSION = $(shell sed -n 's/^version = "\(.*\)"$$/\1/p' kernel/Cargo.toml)
update-file: esp-image
	cargo build --locked --release --manifest-path tools/sign-update/Cargo.toml
	$(SIGN_UPDATE) pack $(SYSTEM_SPARSE) $(UPDATE_FILE) $(OS_VERSION) $(TOREN_COMMIT) $(TOREN_COMMIT_TIME)

installer: esp-image
	TOREN_SELECTOR_IMAGE=$(abspath $(SELECTOR_SPARSE)) TOREN_SYSTEM_IMAGE=$(abspath $(SYSTEM_SPARSE)) RUSTFLAGS='$(SSE_RUSTFLAGS)' cargo build --locked --manifest-path user/Cargo.toml --release --target $(SSE_TARGET) -p $(INSTALLER)
	python3 -I tools/system_size.py $(SYSTEM_IMAGE) $(SYSTEM_SPARSE) $(call user_program,$(INSTALLER))
	cp $(SYSTEM_SPARSE) $(INSTALLED_SYSTEM)
	truncate -s %4096 $(INSTALLED_SYSTEM)

# The installer with a system for large slots only, for the case `install-nvme` (tests/run.sh), and that system: the files
# `installer` and `system.image` in the folder TEST_INSTALLER. The system is a small one, in an image of that size.
test-large-installer:
	rm -rf build/large-slot && mkdir -p build/large-slot/boot/limine
	cp build/limine-disk.conf build/large-slot/boot/limine/limine.conf
	python3 -I tools/slot_image.py build/large-slot build/system-large.img --large
	python3 -I tools/esp_sparse.py build/system-large.img build/system-large.sparse
	TOREN_SELECTOR_IMAGE=$(abspath $(SELECTOR_SPARSE)) TOREN_SYSTEM_IMAGE=$(abspath build/system-large.sparse) RUSTFLAGS='$(SSE_RUSTFLAGS)' cargo build --locked --manifest-path user/Cargo.toml --release --target $(SSE_TARGET) -p $(INSTALLER)
	tools/strip-programs.sh build/large-slot build/large-slot/symbols $(call user_program,$(INSTALLER))
	mkdir -p "$(TEST_INSTALLER)"
	cp build/large-slot/$(INSTALLER) "$(TEST_INSTALLER)/installer"
	cp build/system-large.sparse "$(TEST_INSTALLER)/system.image"
	truncate -s %4096 "$(TEST_INSTALLER)/system.image"
	rm -rf build/large-slot build/system-large.img build/system-large.sparse

kernel-selftest:
	cd kernel && $(KERNEL_CARGO_ENV) cargo build --locked --release --target $(TARGET) --features selftest --target-dir target/selftest

kernel-cases:
	cd kernel && $(KERNEL_CARGO_ENV) cargo build --locked --release --target $(TARGET) --features test-cases --target-dir target/test-cases

$(LIMINE_DIR):
	rm -rf $@.part
	mkdir -p $@.part
	curl -fsSL --retry 3 --retry-all-errors -o $@.part/binary.tar.xz $(LIMINE_URL)
	echo "$(LIMINE_SHA256)  $@.part/binary.tar.xz" | sha256sum -c -
	tar -xf $@.part/binary.tar.xz -C $@.part --strip-components=1
	mv $@.part $@

LIMINE_CONFIG ?= limine.conf

# pack_iso <iso root directory> <ISO file>: adds Limine, signs it if there is a key, and makes the ISO.
define pack_iso
	cp $(addprefix $(LIMINE_DIR)/,limine-bios.sys limine-bios-cd.bin limine-uefi-cd.bin) $(1)/boot/limine/
	cp $(LIMINE_DIR)/BOOTX64.EFI $(LIMINE_DIR)/BOOTAA64.EFI $(1)/EFI/BOOT/
	$(if $(SECURE_BOOT_KEY),python3 -I tools/secure_boot.py iso $(1) "$(SECURE_BOOT_KEY)" "$(SECURE_BOOT_CERT)")
	xorriso -as mkisofs -R -r -J \
	   -b boot/limine/limine-bios-cd.bin -no-emul-boot -boot-load-size 4 -boot-info-table \
	   --efi-boot boot/limine/limine-uefi-cd.bin -efi-boot-part --efi-boot-image \
	   --protective-msdos-label $(1) -o $(2) 2>/dev/null
	tools/iso-logs.sh $(2)
endef

# What the programs on an ISO are built from: their licenses are on it as licenses/toren.txt.
LICENSED := kernel/Cargo.toml $(USER_PROGRAMS:%=user/%/Cargo.toml) user/Cargo.toml apps/Cargo.toml \
	user/wine-dialogs/ask/Cargo.toml user/wine-dialogs/dll/Cargo.toml boot/selector/Cargo.toml

# make_iso <kernel> <iso root directory> <ISO file> <folder for the kernel's symbols>
define make_iso
	rm -rf $(2)
	mkdir -p $(2)/boot/limine $(2)/EFI/BOOT $(2)/EFI/toren
	cp $(START_DISK) $(2)/EFI/toren/
	tools/strip-programs.sh $(2)/boot $(4) $(1)
	$(wallpaper_config) "$(LIMINE_CONFIG)" | $(apps_config) | $(first_config) > $(2)/boot/limine/limine.conf
	mkdir -p $(2)/boot/user
	cp $(PACKED)/user/* $(2)/boot/user/
	tools/strip-programs.sh $(2)/boot/user $(SYMBOLS) $(call user_program,$(INSTALLER))
	cp $(FONT_REGULAR) $(2)/boot/user/font-regular.ttf
	cp $(FONT_BOLD) $(2)/boot/user/font-bold.ttf
	$(if $(WALLPAPER_PNG),cp "assets/wallpaper/$(WALLPAPER_PNG)" $(2)/boot/user/wallpaper.png)
	$(if $(WALLPAPER_OVERLAY),cp "assets/logo/$(WALLPAPER_OVERLAY)" $(2)/boot/user/overlay.png)
	mkdir -p $(2)/licenses
	python3 -I tools/licenses.py $(2)/licenses/toren.txt $(LIMINE_DIR) $(LICENSED)
	$(if $(DRIVER_VM),cp $(addprefix $(DRIVER_VM)/,$(DRIVER_VM_GUEST)) $(2)/boot/user/)
	$(if $(DRIVER_VM),cp $(DRIVER_VM)/driver-vm-licenses.txt $(2)/licenses/driver-vm.txt)
	$(if $(X11),cp $(addprefix $(X11)/,$(X11_PROGRAMS)) $(2)/boot/user/)
	$(if $(X11),cp $(X11)/x11-licenses.txt $(2)/licenses/x11.txt)
	# Whole pages, both of these: the installer reads them where the boot loader puts them (kernel/src/fs.rs).
	cp $(INSTALLED_SYSTEM) $(2)/boot/user/system.image
	$(if $(LINUX_APPS),cp $(LINUX_APPS_BUNDLE) $(2)/boot/user/linux-apps.bundle)
	$(if $(LINUX_APPS),truncate -s %4096 $(2)/boot/user/linux-apps.bundle)
	$(if $(LINUX_APPS),cp tools/app-bundle/licenses.txt $(2)/licenses/linux-apps.txt)
	$(call pack_iso,$(2),$(3))
	@echo "Done: $(3)"
endef

iso: kernel user installer selector driver-vm-guest x-server linux-apps $(LIMINE_DIR)
	$(call make_iso,$(KERNEL),$(ISO_ROOT),$(ISO),$(SYMBOLS))

# An ISO of the folder ISO_ROOT as it is, for tests that change what is in it.
pack-iso: $(LIMINE_DIR)
	$(call pack_iso,$(ISO_ROOT),$(ISO))

# Starts signed and unsigned ISOs in QEMU with Secure Boot on (tests/secure_boot.py).
test-secure-boot: iso
	python3 -I tests/secure_boot.py $(ISO_ROOT) $(ISO)

iso-selftest: kernel-selftest user installer selector $(LIMINE_DIR)
	$(call make_iso,$(KERNEL_SELFTEST),build/iso_root_selftest,$(ISO_SELFTEST),$(SYMBOLS)/selftest)

# The hardware test ISO (docs/HWTEST.md): the self-test kernel, booting straight into
# `test=hwtest` (self-tests, stress, hardware report; disks read-only). Its limine.conf is the
# "Toren OS (text)" entry of limine.conf with `test=hwtest`, plus the same with `nousb`. Without
# settings-server and net-service, as tests/run.sh boots the self-tests: they measure resource ownership.
ISO_HWTEST := build/toren-$(ARCH)-hwtest.iso
IMG_HWTEST := build/toren-$(ARCH)-hwtest.img
# `private`: the installer, which is built first, has the ordinary menu. This file does not exist then.
iso-hwtest: private LIMINE_CONFIG := build/limine-hwtest.conf
iso-hwtest: kernel-selftest user installer selector $(LIMINE_DIR)
	python3 -I tests/check-shipped-kernel.py --hwtest $(KERNEL_SELFTEST)
	mkdir -p build
	awk '/^\//{ n = ($$0 == "/Toren OS (text)") ? 1 : 2 } !n { print; next } n == 1 && !/^\// && !/\/(settings-server|net-service)$$/ { body = body $$0 "\n" } \
	    END { sub(/cmdline: lang=en keymap=us/, "cmdline: lang=en keymap=us test=hwtest", body); \
	          printf "/Toren OS hardware test\n%s", body; usb = body; sub(/test=hwtest/, "test=hwtest nousb", usb); \
	          printf "/Toren OS hardware test (USB off)\n%s", usb; \
	          sub(/test=hwtest/, "test=core_threads_speed", body); \
	          printf "/Toren OS speed of the CPU protections\n%s", body }' limine.conf > $(LIMINE_CONFIG)
	grep -q 'test=hwtest nousb' $(LIMINE_CONFIG)
	grep -q 'test=core_threads_speed' $(LIMINE_CONFIG)
	$(call make_iso,$(KERNEL_SELFTEST),build/iso_root_hwtest,$(ISO_HWTEST),$(SYMBOLS)/selftest)

# The hardware test as a USB stick image (docs/HWTEST.md): GPT with a FAT32 boot partition
# (Limine for BIOS and UEFI, the hardware test files), a FAT32 partition named TOREN-LOGS,
# the only place the test writes its log, and a 1 MiB BIOS boot partition for Limine's BIOS stage.
# Written to a stick whole (dd, Rufus in DD mode). 197 MiB in all: docs/HWTEST.md promises that a
# 256 MB stick is enough.
img-hwtest: iso-hwtest
	$(MAKE) -C $(LIMINE_DIR) limine
	rm -f $(IMG_HWTEST) build/hwtest-boot.img build/hwtest-logs.img
	# What an installation needs. The test's menu has none, and it would take half of the partition.
	rm -f build/iso_root_hwtest/boot/user/system.image build/iso_root_hwtest/boot/user/$(INSTALLER)
	mformat -C -i build/hwtest-boot.img -T 262144 -h 64 -s 32 -F -v TOREN-TEST ::
	mcopy -s -i build/hwtest-boot.img build/iso_root_hwtest/boot build/iso_root_hwtest/EFI ::/
	mdel -i build/hwtest-boot.img ::/boot/limine/limine-bios-cd.bin ::/boot/limine/limine-uefi-cd.bin
	mformat -C -i build/hwtest-logs.img -T 131072 -h 64 -s 32 -F -v TOREN-LOGS ::
	fsck.fat -n build/hwtest-boot.img
	fsck.fat -n build/hwtest-logs.img
	truncate -s 197M $(IMG_HWTEST)
	sgdisk -o -n 1:4096:+128M -t 1:ef00 -c 1:TOREN-TEST -n 2:0:+64M -t 2:0700 -c 2:TOREN-LOGS \
	    -n 3:2048:4095 -t 3:ef02 -c 3:BIOS-BOOT $(IMG_HWTEST)
	dd if=build/hwtest-boot.img of=$(IMG_HWTEST) bs=1M seek=2 conv=notrunc status=none
	dd if=build/hwtest-logs.img of=$(IMG_HWTEST) bs=1M seek=130 conv=notrunc status=none
	rm -f build/hwtest-boot.img build/hwtest-logs.img
	$(LIMINE_DIR)/limine bios-install $(IMG_HWTEST)
	@echo "Done: $(IMG_HWTEST)"

# The internal guest test requires nested KVM.
test-virtual-guest-extended: GUEST_CASE := virtual_guest_extended
test-virtual-guest-restrictions: GUEST_CASE := virtual_guest_restrictions
# Guests started by a program, through the calls of ADR-0044.
test-virtual-machine: GUEST_CASE := virtual_machine
# A panic while a guest runs on the other CPU.
test-virtual-guest-panic: GUEST_CASE := crash:panic_guest
test-virtual-guest test-virtual-guest-extended test-virtual-guest-restrictions test-virtual-machine test-virtual-guest-panic:
	@test -r /dev/kvm && test -w /dev/kvm || { echo "The guest test requires access to /dev/kvm." >&2; exit 2; }
	@command -v qemu-system-x86_64 >/dev/null || { echo "The guest test requires qemu-system-x86_64." >&2; exit 2; }
	$(MAKE) iso-selftest ARCH=x86_64
	TEST_VIRTUAL_GUEST=1 TEST_GUEST_CASE=$(or $(GUEST_CASE),virtual_guest) bash tests/run.sh

# Linux in the driver VM (user/vm-host), with a guest built by tools/driver-vm (`make test` does it with the published one):
#   make test-driver-vm DRIVER_VM_LINUX=.../bzImage DRIVER_VM_RAMDISK=.../initramfs.gz
# With DRIVER_VM_FIRMWARE=... also the archive of firmware. `-wifi` needs it, and a guest with an imitated access point
# (tools/driver-vm/README.md).
test-driver-vm test-driver-vm-emulated: GUEST_CASE := driver_vm
# `-attack`: a guest that does its worst with the network card it is lent (ADR-0067).
test-driver-vm-wifi: GUEST_CASE := driver_vm_wifi
test-driver-vm-attack: GUEST_CASE := driver_vm_attack
# `-sound`: the sound guest (ADR-0071), which has a Linux and a RAM disk of its own.
test-driver-vm-sound: GUEST_CASE := driver_vm_sound
# Two of its cases use the kernel with test cases.
test-driver-vm-sound: kernel-cases
test-driver-vm-emulated test-driver-vm-wifi test-driver-vm-attack test-driver-vm-sound: GUEST_ACCEL := tcg
test-driver-vm test-driver-vm-emulated test-driver-vm-wifi test-driver-vm-attack test-driver-vm-sound:
	@test -f "$(DRIVER_VM_LINUX)" && test -f "$(DRIVER_VM_RAMDISK)" || { echo "Set DRIVER_VM_LINUX and DRIVER_VM_RAMDISK (tools/driver-vm/README.md)." >&2; exit 2; }
	$(MAKE) iso ARCH=x86_64 DRIVER_VM=
	DRIVER_VM_LINUX="$(DRIVER_VM_LINUX)" DRIVER_VM_RAMDISK="$(DRIVER_VM_RAMDISK)" DRIVER_VM_FIRMWARE="$(DRIVER_VM_FIRMWARE)" \
	    TEST_VIRTUAL_GUEST=1 TEST_GUEST_CASE=$(GUEST_CASE) TEST_GUEST_ACCEL=$(GUEST_ACCEL) bash tests/run.sh

# The desktop's Wi-Fi panel, with the same guest as `-wifi`. SCREENSHOTS=<directory> keeps pictures.
test-driver-vm-wifi-panel:
	@test -f "$(DRIVER_VM_LINUX)" && test -f "$(DRIVER_VM_RAMDISK)" || { echo "Set DRIVER_VM_LINUX and DRIVER_VM_RAMDISK (tools/driver-vm/README.md)." >&2; exit 2; }
	$(MAKE) iso ARCH=x86_64 DRIVER_VM= USER_FEATURES=gui-control-server/test-menu-trace
	TFS_UNLOCK_TEST_POOL="$(CURDIR)/build/wifi-panel-pool.raw" cargo test --locked --quiet --manifest-path user/Cargo.toml \
	    -p tfs-server write_unlock_test_pool -- --ignored
	python3 -I tests/driver_vm_wifi_panel.py build/iso_root "$(DRIVER_VM_LINUX)" "$(DRIVER_VM_RAMDISK)" \
	    build/wifi-panel-pool.raw build/test-virtual-guest/wifi-panel $(if $(SCREENSHOTS),--screenshots "$(SCREENSHOTS)")
	TFS_UNLOCK_TEST_POOL_PLAIN=1 TFS_UNLOCK_TEST_POOL="$(CURDIR)/build/wifi-panel-pool.raw" cargo test --locked --quiet \
	    --manifest-path user/Cargo.toml -p tfs-server write_unlock_test_pool -- --ignored
	python3 -I tests/driver_vm_wifi_panel.py build/iso_root "$(DRIVER_VM_LINUX)" "$(DRIVER_VM_RAMDISK)" \
	    build/wifi-panel-pool.raw build/test-virtual-guest/wifi-panel --plain

# The same network, joined in the installer's window (docs/INSTALLER.md, "The window"), and by the Toren that it installs.
test-driver-vm-wifi-install:
	@test -f "$(DRIVER_VM_LINUX)" && test -f "$(DRIVER_VM_RAMDISK)" || { echo "Set DRIVER_VM_LINUX and DRIVER_VM_RAMDISK (tools/driver-vm/README.md)." >&2; exit 2; }
	$(MAKE) iso ARCH=x86_64 LINUX_APPS= USER_FEATURES=gui-control-server/test-menu-trace APP_FEATURES=install-toren/test-trace
	python3 -I tests/driver_vm_wifi_install.py build/iso_root "$(DRIVER_VM_LINUX)" "$(DRIVER_VM_RAMDISK)" \
	    build/test-virtual-guest/wifi-install $(SCREENSHOTS)

# The desktop's volume panel (docs/SOUND.md), with the same guest as `-sound`. SCREENSHOTS=<directory> keeps pictures.
test-sound-panel:
	@test -f "$(DRIVER_VM_LINUX)" && test -f "$(DRIVER_VM_RAMDISK)" || { echo "Set DRIVER_VM_LINUX and DRIVER_VM_RAMDISK (tools/driver-vm/README.md)." >&2; exit 2; }
	$(MAKE) iso ARCH=x86_64 DRIVER_VM= USER_FEATURES=gui-control-server/test-menu-trace
	python3 -I tests/sound_panel.py build/iso_root "$(DRIVER_VM_LINUX)" "$(DRIVER_VM_RAMDISK)" \
	    build/test-virtual-guest/sound-panel $(if $(SCREENSHOTS),--screenshots "$(SCREENSHOTS)")

# A driver that is fetched after the start (docs/DRIVER_VM.md, "Driver packages"), with the same guest as `-sound`. SCREENSHOTS=<directory>
# keeps pictures.
test-driver-package: kernel-cases
	@test -f "$(DRIVER_VM_LINUX)" && test -f "$(DRIVER_VM_RAMDISK)" || { echo "Set DRIVER_VM_LINUX and DRIVER_VM_RAMDISK (tools/driver-vm/README.md)." >&2; exit 2; }
	$(MAKE) iso ARCH=x86_64 DRIVER_VM= LINUX_APPS= USER_FEATURES=gui-control-server/test-menu-trace,driver-service/test-service APP_FEATURES=settings/test-trace,install-toren/test-trace
	python3 tests/driver_package.py build/iso_root "$(KERNEL_CASES)" "$(DRIVER_VM_LINUX)" "$(DRIVER_VM_RAMDISK)" \
	    build/test-virtual-guest/driver-package $(if $(SCREENSHOTS),--screenshots "$(SCREENSHOTS)") --to 5 & first=$$!; \
	python3 tests/driver_package.py build/iso_root "$(KERNEL_CASES)" "$(DRIVER_VM_LINUX)" "$(DRIVER_VM_RAMDISK)" \
	    build/test-virtual-guest/driver-package-install $(if $(SCREENSHOTS),--screenshots "$(SCREENSHOTS)") --from 6 && wait $$first

# The same tests with AMD virtualization emulated by QEMU: any machine and CI can run them.
test-virtual-guest-emulated:
	$(MAKE) iso-selftest ARCH=x86_64
	TEST_VIRTUAL_GUEST=1 TEST_GUEST_ACCEL=tcg bash tests/run.sh

run: iso
	qemu-system-x86_64 $(QEMU_FLAGS) -serial stdio

run-selftest: iso-selftest
	qemu-system-x86_64 -M q35 -cpu max -m 512M -cdrom $(ISO_SELFTEST) -no-reboot -serial stdio

run-uefi: iso
	qemu-system-x86_64 $(QEMU_FLAGS) -bios $(OVMF) -serial stdio

run-serial: iso
	qemu-system-x86_64 $(QEMU_FLAGS) -nographic

check-arm:
	cd kernel && cargo build --locked --release --target $(TARGET_ARM)
	cd kernel && cargo build --locked --release --target $(TARGET_ARM) --features selftest --target-dir target/selftest
	cd kernel && cargo build --locked --release --target $(TARGET_ARM) --features test-cases --target-dir target/test-cases

# The user programs for aarch64, collected in one folder. Not the ones that are x86-64 only:
# linux-runtime (runs x86-64 Linux programs), vm-host, the installer, disk-manager, updater and update-check.
# core and alloc are built without position-independent code for this target, so their tables
# need relocations where the linker script puts them: user/aarch64.ld.
USER_TARGET_ARM := aarch64-unknown-none
USER_DIR_ARM := build/arm-user
USER_PROGRAMS_ARM := $(filter-out linux-runtime vm-host swap-service disk-manager updater update-check,$(USER_WORKSPACE_PROGRAMS))
USER_RUSTFLAGS_ARM := $(USER_RUSTFLAGS) $(foreach a,-pie --no-dynamic-linker -znotext -T$(abspath user/aarch64.ld) -zrelro -znow -zmax-page-size=4096,-C link-args=$(a))
user-arm: export RUSTFLAGS := $(USER_RUSTFLAGS_ARM)
user-arm:
	for p in $(USER_PROGRAMS); do (cd user/$$p && cargo build --locked --release --target $(USER_TARGET_ARM)) || exit 1; done
	cargo build --locked --manifest-path user/Cargo.toml --release --target $(USER_TARGET_ARM) --workspace --exclude $(INSTALLER) --exclude linux-runtime --exclude vm-host $(USER_CARGO_FLAGS)
	cargo build --locked --manifest-path apps/Cargo.toml --release --target $(USER_TARGET_ARM) --workspace
	rm -rf $(USER_DIR_ARM)
	mkdir -p $(USER_DIR_ARM)
	cp $(foreach p,$(USER_PROGRAMS),user/$(p)/target/$(USER_TARGET_ARM)/release/$(p)) \
	    $(addprefix user/target/$(USER_TARGET_ARM)/release/,$(USER_PROGRAMS_ARM)) \
	    $(addprefix apps/target/$(USER_TARGET_ARM)/release/,$(APP_PROGRAMS) $(APP_SERVICES)) $(USER_DIR_ARM)/
	python3 -I user/check-elf.py $(USER_DIR_ARM)/*
	cp $(FONT_REGULAR) $(USER_DIR_ARM)/font-regular.ttf
	cp $(FONT_BOLD) $(USER_DIR_ARM)/font-bold.ttf
	$(if $(WALLPAPER_PNG),cp "assets/wallpaper/$(WALLPAPER_PNG)" $(USER_DIR_ARM)/wallpaper.png)
	$(if $(WALLPAPER_OVERLAY),cp "assets/logo/$(WALLPAPER_OVERLAY)" $(USER_DIR_ARM)/overlay.png)

test-arm: check-arm user-arm $(LIMINE_DIR)
	AAVMF=$(AAVMF) LIMINE_DIR=$(LIMINE_DIR) USER_DIR=$(USER_DIR_ARM) tests/aarch64.sh

# Boots to the shell with a USB keyboard and mouse. The desktop:
# make run-arm CMDLINE_ARM="lang=en keymap=us gui-desktop"
IMG_ARM := build/toren-aarch64.img
CMDLINE_ARM ?= lang=en keymap=us
run-arm: check-arm user-arm $(LIMINE_DIR)
	LIMINE_DIR=$(LIMINE_DIR) tools/arm-image.sh $(IMG_ARM) kernel/target/$(TARGET_ARM)/release/kernel "$(CMDLINE_ARM)" $(USER_DIR_ARM)/*
	qemu-system-aarch64 -M virt,gic-version=2,acpi=off -cpu cortex-a76 -smp 4 -m 1G -bios $(AAVMF) \
	    -drive file=$(IMG_ARM),format=raw,if=virtio -device ramfb -no-reboot -serial stdio \
	    -device qemu-xhci -device usb-kbd -device usb-mouse

# Clippy on the kernel. Its warnings are only shown; what fails is a lint a
# module denies itself: `arithmetic_side_effects` in the modules where system
# calls arrive (DOS-229, docs/TESTING.md "Checked arithmetic"), and anything unused:
# in a self-test that can be a check whose answer nobody looks at.
kernel-lint:
	cd kernel && cargo clippy --locked --release --target x86_64-unknown-none -- -D unused
	cd kernel && cargo clippy --locked --release --target x86_64-unknown-none --features selftest -- -D unused
	cd kernel && cargo clippy --locked --release --target x86_64-unknown-none --features test-cases -- -D unused
	cd kernel && cargo clippy --locked --release --target $(TARGET_ARM) -- -D unused

# The tests build the kernels (release, with self-tests, and with test cases), check
# that they compile for aarch64, and boot them in QEMU.
test: iso iso-selftest kernel-cases test-build-checks
	OVMF=$(OVMF) tests/run.sh

# The part of `make test` that boots nothing (its own step in CI).
test-build-checks: check-arm
	tests/compile_fail.sh
	python3 -I tests/check-vmx-guest-mode.py

metrics:
	python3 -I tests/metrics.py trend $(KEYS)

metrics-add:
	@test -n "$(LABEL)" || { echo 'Set LABEL, e.g. make metrics-add LABEL="PR #15"'; exit 2; }
	python3 -I tests/metrics.py add "$(LABEL)"

# Two cargo runs: toren-app only builds for the Toren target, toren-gui's
# toolkit is the `app` feature without the headless default. Selecting both
# packages in one run is not possible (they are in different workspaces).
app-docs:
	cargo doc --manifest-path gui/Cargo.toml -p toren-gui --no-default-features --features app,bundled-font --no-deps
	cargo doc --manifest-path apps/Cargo.toml -p toren-app --target $(TARGET) --no-deps
	@echo "toolkit: gui/target/doc/toren_gui/app/index.html"
	@echo "backend: apps/target/$(TARGET)/doc/toren_app/index.html"

changelog-check:
	tools/changelog.sh check

changelog-preview:
	tools/changelog.sh preview

changelog-release:
	@test -n "$(VERSION)" || { echo 'Set VERSION, e.g. make changelog-release VERSION=0.4'; exit 2; }
	tools/changelog.sh release "$(VERSION)" $(DATE)

# The commit that a release is built from: the version that `ver` shows, and its section in CHANGELOG.md.
release-prepare: changelog-release
	sed -i '0,/^version = ".*"/s//version = "$(VERSION).0"/' kernel/Cargo.toml
	cargo update --quiet --offline --manifest-path kernel/Cargo.toml --package kernel
	git add kernel/Cargo.toml kernel/Cargo.lock
	@echo "Now write the summary in CHANGELOG.md, under ## [$(VERSION)]: it becomes the text of the release."

clean:
	cd kernel && cargo clean
	for p in $(USER_PROGRAMS); do (cd user/$$p && cargo clean); done
	cargo clean --manifest-path user/Cargo.toml
	cargo clean --manifest-path apps/Cargo.toml
	rm -rf build
