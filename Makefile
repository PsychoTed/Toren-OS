# Disruption OS – bygg och kör
#
#   make          bygger en startbar ISO (BIOS + UEFI)
#   make run      kör i QEMU med fönster (BIOS)
#   make run-uefi kör i QEMU med UEFI-firmware (OVMF)
#   make run-serial  kör utan fönster, terminalen blir systemets konsol
#   make check-arm   kontrollerar att kärnan kompilerar för aarch64
#   make test        automatiska tester i QEMU (BIOS + UEFI), se docs/TESTING.md
#   make metrics     visar resursmåttens utveckling (tests/metrics.tsv)
#   make metrics-add LABEL="PR #15"  lägger till senaste `make test`-mätningen
#   make changelog-check    kontrollerar ändringsloggens fragment (changelog.d/)
#   make changelog-preview  visar "Ej släppt" med fragmenten insamlade
#   make changelog-release VERSION=0.4  samlar in fragmenten i CHANGELOG.md

ARCH       ?= x86_64
KERNEL_FEATURES ?=
TARGET     := $(ARCH)-unknown-none
KERNEL     := kernel/target/$(TARGET)/release/kernel
ISO        := build/disruption-$(ARCH).iso
LIMINE_DIR ?= vendor/limine
LIMINE_TAG := v11.x-binary
OVMF       ?= /usr/share/ovmf/OVMF.fd
QEMU_FLAGS := -M q35 -cpu max -m 512M -cdrom $(ISO) -no-reboot

.PHONY: all kernel iso run run-uefi run-serial check-arm test metrics metrics-add \
        changelog-check changelog-preview changelog-release test-virtual-guest test-virtual-guest-extended test-virtual-guest-restrictions clean

all: iso

kernel:
	cd kernel && cargo build --release --target $(TARGET) $(if $(KERNEL_FEATURES),--features $(KERNEL_FEATURES))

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
	@echo "Klart: $(ISO)"

# Det interna gästprovet kräver nästlad virtualisering i KVM.
test-virtual-guest-extended: GUEST_CASE := virtual_guest_extended
test-virtual-guest-restrictions: GUEST_CASE := virtual_guest_restrictions
test-virtual-guest test-virtual-guest-extended test-virtual-guest-restrictions:
	@test -r /dev/kvm && test -w /dev/kvm || { echo "Gästprovet behöver åtkomst till /dev/kvm." >&2; exit 2; }
	@command -v qemu-system-x86_64 >/dev/null || { echo "Gästprovet behöver qemu-system-x86_64." >&2; exit 2; }
	$(MAKE) iso ARCH=x86_64 KERNEL_FEATURES=hypervisor
	TEST_VIRTUAL_GUEST=1 TEST_GUEST_CASE=$(or $(GUEST_CASE),virtual_guest) bash tests/run.sh

run: iso
	qemu-system-x86_64 $(QEMU_FLAGS) -serial stdio

run-uefi: iso
	qemu-system-x86_64 $(QEMU_FLAGS) -bios $(OVMF) -serial stdio

run-serial: iso
	qemu-system-x86_64 $(QEMU_FLAGS) -nographic

check-arm:
	cd kernel && cargo build --release --target aarch64-unknown-none

# Testerna bygger om ISO:n och kontrollerar att aarch64-stommen kompilerar.
test: iso check-arm
	tests/compile_fail.sh
	OVMF=$(OVMF) tests/run.sh

metrics:
	python3 -I tests/metrics.py trend $(KEYS)

metrics-add:
	@test -n "$(LABEL)" || { echo 'Ange LABEL, t.ex. make metrics-add LABEL="PR #15"'; exit 2; }
	python3 -I tests/metrics.py add "$(LABEL)"

changelog-check:
	tools/changelog.sh check

changelog-preview:
	tools/changelog.sh preview

changelog-release:
	@test -n "$(VERSION)" || { echo 'Ange VERSION, t.ex. make changelog-release VERSION=0.4'; exit 2; }
	tools/changelog.sh release "$(VERSION)" $(DATE)

clean:
	cd kernel && cargo clean
	rm -rf build
