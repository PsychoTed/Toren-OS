# Toren OS – build and run
#
#   make          builds a bootable ISO (BIOS + UEFI)
#   make run      runs in QEMU with a window (BIOS)
#   make run-uefi runs in QEMU with UEFI firmware (OVMF)
#   make run-serial  runs without a window, the terminal becomes the system console
#   make check-arm   checks that the kernel compiles for aarch64
#   make test        automated tests in QEMU (BIOS + UEFI), see docs/TESTING.md
#   make metrics     shows resource metrics over time (tests/metrics.tsv + tests/metrics.d/)
#   make metrics-add LABEL="PR #15"  adds the latest `make test` measurement (tests/metrics.d/pr-15.tsv)
#   make changelog-check    checks the changelog fragments (changelog.d/)
#   make changelog-preview  shows "Unreleased" with the fragments collected
#   make changelog-release VERSION=0.4  collects the fragments into CHANGELOG.md

ARCH       ?= x86_64
TARGET     := $(ARCH)-unknown-none
KERNEL     := kernel/target/$(TARGET)/release/kernel
ISO        := build/toren-$(ARCH).iso
LIMINE_DIR ?= vendor/limine
LIMINE_TAG := v11.x-binary
OVMF       ?= /usr/share/ovmf/OVMF.fd
QEMU_FLAGS := -M q35 -cpu max -m 512M -cdrom $(ISO) -no-reboot

.PHONY: all kernel iso run run-uefi run-serial check-arm test metrics metrics-add \
        changelog-check changelog-preview changelog-release clean

all: iso

kernel:
	cd kernel && cargo build --release --target $(TARGET)

$(LIMINE_DIR):
	git clone --depth 1 -b $(LIMINE_TAG) https://github.com/limine-bootloader/limine.git $(LIMINE_DIR)

iso: kernel $(LIMINE_DIR)
	rm -rf build/iso_root
	mkdir -p build/iso_root/boot/limine build/iso_root/EFI/BOOT
	cp $(KERNEL) build/iso_root/boot/kernel
	cp limine.conf build/iso_root/boot/limine/
	cp $(LIMINE_DIR)/limine-bios.sys $(LIMINE_DIR)/limine-bios-cd.bin \
	   $(LIMINE_DIR)/limine-uefi-cd.bin build/iso_root/boot/limine/
	cp $(LIMINE_DIR)/BOOTX64.EFI $(LIMINE_DIR)/BOOTAA64.EFI build/iso_root/EFI/BOOT/
	xorriso -as mkisofs -R -r -J \
	   -b boot/limine/limine-bios-cd.bin -no-emul-boot -boot-load-size 4 -boot-info-table \
	   -hfsplus -apm-block-size 2048 \
	   --efi-boot boot/limine/limine-uefi-cd.bin -efi-boot-part --efi-boot-image \
	   --protective-msdos-label build/iso_root -o $(ISO) 2>/dev/null
	@echo "Done: $(ISO)"

run: iso
	qemu-system-x86_64 $(QEMU_FLAGS) -serial stdio

run-uefi: iso
	qemu-system-x86_64 $(QEMU_FLAGS) -bios $(OVMF) -serial stdio

run-serial: iso
	qemu-system-x86_64 $(QEMU_FLAGS) -nographic

check-arm:
	cd kernel && cargo build --release --target aarch64-unknown-none

# The tests rebuild the ISO and check that the aarch64 skeleton compiles.
test: iso check-arm
	tests/compile_fail.sh
	OVMF=$(OVMF) tests/run.sh

metrics:
	python3 -I tests/metrics.py trend $(KEYS)

metrics-add:
	@test -n "$(LABEL)" || { echo 'Set LABEL, e.g. make metrics-add LABEL="PR #15"'; exit 2; }
	python3 -I tests/metrics.py add "$(LABEL)"

changelog-check:
	tools/changelog.sh check

changelog-preview:
	tools/changelog.sh preview

changelog-release:
	@test -n "$(VERSION)" || { echo 'Set VERSION, e.g. make changelog-release VERSION=0.4'; exit 2; }
	tools/changelog.sh release "$(VERSION)" $(DATE)

clean:
	cd kernel && cargo clean
	rm -rf build
