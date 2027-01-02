#!/usr/bin/env bash
# Automated QEMU tests for Toren OS. Run with `make test`.
#
# Each test case boots one of three kernels, most of them with `test=<case>` on
# the boot line (see kernel/src/test.rs): `selftest`, built with the cargo
# feature `selftest` (`make iso-selftest`); `cases`, built with `test-cases`
# (`make kernel-cases`); or `release`, the kernel that `make` puts on the ISO.
# Each case checks that it ran on the kernel it names, and that the self-test
# kernel has exactly the self-tests in tests/selftests.txt
# (docs/TESTING.md, "Three kernels"). The kernel exits QEMU through
# isa-debug-exit: code 33 = pass, 35 = fail. Anything else (timeout, triple
# fault, reboot) is also a failure. Logs end up in build/test/<case>.log.
#
# Afterwards the resource budget in tests/budget.txt is checked.
#
# Environment: OVMF (UEFI firmware), TEST_TIMEOUT (seconds per case),
# TEST_JOBS (QEMU instances in parallel), TEST_FILTER (only run cases whose
# name contains the text), TEST_GROUP (all, general, or timer), TEST_SHARD
# (`i/n`: part i of n of the selected cases, for parallel CI jobs), TEST_LIST=1
# (print the selected cases' names and stop, needs no build), TEST_IOMMU=intel or
# amd (every case gets such an IOMMU, except those that check a computer without one and those
# on QEMU's older machine type, which cannot have one).

set -u
cd "$(dirname "$0")/.."

OVMF=${OVMF:-/usr/share/ovmf/OVMF.fd}
TIMEOUT=${TEST_TIMEOUT:-180}
JOBS=${TEST_JOBS:-$(nproc 2>/dev/null || echo 2)}
FILTER=${TEST_FILTER:-}
GROUP=${TEST_GROUP:-all}
case "$GROUP" in
    all|general|timer) ;;
    *) echo "Invalid TEST_GROUP '$GROUP'." >&2; exit 2 ;;
esac
SHARD=${TEST_SHARD:-1/1}
[[ "$SHARD" =~ ^([1-9][0-9]*)/([1-9][0-9]*)$ ]] && [ "${BASH_REMATCH[1]}" -le "${BASH_REMATCH[2]}" ] ||
    { echo "Invalid TEST_SHARD '$SHARD' (expected i/n)." >&2; exit 2; }
LIST=${TEST_LIST:-0}
VIRTUAL_GUEST=${TEST_VIRTUAL_GUEST:-0}
VIRTUAL_GUEST_ACCEL=${TEST_GUEST_ACCEL:-kvm}
KERNEL=kernel/target/x86_64-unknown-none/release/kernel
KERNEL_SELFTEST=kernel/target/selftest/x86_64-unknown-none/release/kernel
KERNEL_CASES=kernel/target/test-cases/x86_64-unknown-none/release/kernel
ISO_ROOT=build/iso_root
ISO=build/toren-x86_64.iso
ISO_ROOT_SELFTEST=build/iso_root_selftest
SELFTESTS=$(grep -c '^[a-z]' tests/selftests.txt)
OUT=build/test
BUDGET=tests/budget.txt
if [ "$VIRTUAL_GUEST" = 1 ]; then
    OUT=build/test-virtual-guest
fi
# KERNEL_CASES without symbols, as a kernel lies on a disk: the system partition has no room for them (DOS-355).
KERNEL_INSTALLED=$OUT/installed/kernel

if [ "$LIST" != 1 ]; then
    if [ "$VIRTUAL_GUEST" != 1 ]; then
        [ -d "$ISO_ROOT" ] || { echo "Missing ISO staging directory: $ISO_ROOT." >&2; exit 2; }
        [ -d "$ISO_ROOT_SELFTEST" ] || { echo "Missing $ISO_ROOT_SELFTEST: run 'make iso-selftest' first." >&2; exit 2; }
        # The timer cases need no kernel with test cases: CI's job for them does not build one.
        [ "$GROUP" = timer ] || [ -f "$KERNEL_CASES" ] || { echo "Missing $KERNEL_CASES: run 'make kernel-cases' first." >&2; exit 2; }
        [ -f "$ISO" ] || { echo "Missing $ISO: run 'make iso' first." >&2; exit 2; }
        # The kernel says only how many it has, so compare the names with its source first.
        if ! diff <(grep '^[a-z]' tests/selftests.txt) <(grep -oE 'Test \{ id: "[a-z0-9_]+"' kernel/src/selftest.rs | cut -d'"' -f2 | LC_ALL=C sort) >&2; then
            echo "tests/selftests.txt (<) and kernel/src/selftest.rs (>) have different self-tests. The file has them in alphabetical order." >&2
            exit 2
        fi
        [ -f "$OVMF" ] || { echo "Missing UEFI firmware $OVMF (set OVMF=...)." >&2; exit 2; }
    fi
    rm -rf "$OUT" && mkdir -p "$OUT"
    if [ "$VIRTUAL_GUEST" != 1 ]; then
        if [ "$GROUP" != timer ]; then
            python3 -I tests/check-kernel-simd.py "$KERNEL_CASES" || exit 1
            python3 -I tests/check-shipped-kernel.py "$KERNEL" --cases "$KERNEL_CASES" || exit 1
            tools/strip-programs.sh "${KERNEL_INSTALLED%/*}" "${KERNEL_INSTALLED%/*}" "$KERNEL_CASES" || exit 1
        fi
        python3 -I tests/check-kernel-simd.py "$KERNEL" "$KERNEL_SELFTEST" || exit 1
    fi
fi

# Cases: name  firmware  cpu  cores  test value on the boot line  kernel
# -cpu max: all protections (SMEP, SMAP, UMIP, RDRAND). -cpu qemu64: none.
# -cpu max,-smap: for programs that use `iretq` themselves, as Wine does. QEMU 8.2 reads their stack as if the kernel
# did, which SMAP forbids. No real processor does that.
# -cpu Skylake-Client: an Intel CPU open to Meltdown, so with page table isolation
# (DOS-247). QEMU emulates no PCID: that half is only tried under KVM.
# Cores (-smp): 4 for most, 1 to check that a single core still works,
# 20 for more cores than MAX_CPUS (16): parking, and that bootloader
# memory is then not reclaimed (DOS-015).
# Kernel: `selftest` (self-tests built in), `release` (the shipped one) or `cases` (the shipped
# one plus the cases of kernel/src/test/cases.rs, which type into the shell and use disks).
# `install-by-hand` starts the ISO of `make iso` itself, unchanged, and types everything;
# `install-by-hand-usb` does it on a USB disk, `install-by-hand-stick` on the stick that has the ISO.
# `log-issues` starts the entry "Log issues" of the same ISO from a USB stick (tests/log_issues.py).
# `install-beside` puts it in free space beside another system's partitions, in the same way.
# `install-disks` chooses among three disks, and starts from two of them (tests/install_disks.py).
# `install-partitions` makes, formats and removes partitions, and then installs beside them (tests/install_partitions.py).
# The release cases boot the shipped kernel with the same checks minus the
# self-tests; its idle RAM and per-thread cost are what the budget measures.
# The shards of CI are dealt by `SECONDS_IN_CI` below, so the order here does not matter to them.
CASES="
selftest-bios            bios max     4 selftest        selftest
selftest-bios-smp1       bios max     1 selftest        selftest
selftest-uefi            uefi max     4 selftest        selftest
selftest-no-i8042        uefi max     4 selftest        selftest
selftest-bios-qemu64     bios qemu64  1 selftest        selftest
high-memory              uefi max     2 high_memory     selftest
pci-ecam                 uefi max     1 boot            release
pci-no-mcfg              bios max     1 boot            release
pci-mcfg-in-ram          bios max     1 boot            release
pci-device               uefi max     2 pci_device      selftest
pci-device-dmar          uefi max     2 pci_device      selftest
pci-device-legacy        uefi max     2 pci_device_legacy selftest
pci-device-legacy-iommu-intel uefi max 2 pci_device_legacy selftest
xhci-driver              uefi max     2 xhci_driver     selftest
xhci-driver-wrap         uefi max     2 xhci_driver_wrap selftest
xhci-driver-empty        uefi max     2 xhci_driver     selftest
virtio-blk-driver        uefi max     2 virtio_blk_driver selftest
ahci-driver              uefi max     2 ahci_driver     selftest
nvme-driver              uefi max     2 nvme_driver     selftest
sdhci-driver             uefi max     2 sdhci_driver    selftest
attack-iommu-intel       uefi max     2 iommu_attack    selftest
attack-iommu-intel-dma   uefi max     2 iommu_attack    selftest
attack-iommu-amd         uefi max     2 iommu_attack    selftest
attack-iommu-intel-off   uefi max     2 iommu_attack_off selftest
attack-no-iommu          uefi max     2 iommu_attack    selftest
session-launcher         bios max     2 session_launcher selftest
selftest-bios-epyc-rsb   bios EPYC,+ibpb 1 amd_rsb_fill  selftest
selftest-bios-intel      bios Skylake-Client 4 selftest  selftest
selftest-uefi-intel      uefi Skylake-Client 1 selftest  selftest
core-threads-leak        bios Skylake-Client 4,cores=2,threads=2 core_threads_leak selftest
core-threads-apart       uefi max     4,cores=2,threads=2 core_threads_apart selftest
core-threads-one-tests   bios max     4,cores=2,threads=2 core_threads_one_tests selftest
core-threads-one         bios max     4,cores=2,threads=2 core_threads_one release
core-threads-shared      uefi Skylake-Client 4,cores=2,threads=2 core_threads_shared release
core-threads-speed       uefi max     4,cores=2,threads=2 core_threads_speed selftest
core-threads-more        bios max     20,cores=10,threads=2 parked selftest
stress-intel             bios Skylake-Client 4 stress    selftest
crash-stack-intel        bios Skylake-Client 2 crash:stack selftest
crash-panic-smp-intel    bios Skylake-Client 4 crash:panic_smp selftest
selftest-uefi-qemu64     uefi qemu64  2 selftest        selftest
stress-bios              bios max     4 stress          selftest
json-bios                bios max     4 json            selftest
crash-ud                 bios max     2 crash:ud        selftest
crash-wx                 bios max     2 crash:wx        selftest
crash-hhdm               bios max     1 crash:hhdm      selftest
crash-relro              bios max     1 crash:relro     selftest
crash-nx                 bios max     1 crash:nx        selftest
crash-null               bios max     1 crash:null      selftest
crash-stack              bios max     2 crash:stack     selftest
crash-yield-locked       bios max     2 crash:yield_locked selftest
crash-double-free        bios max     2 crash:double_free selftest
crash-bad-order          bios max     1 crash:bad_order selftest
crash-switch-state       bios max     2 crash:switch_state selftest
crash-panic-smp          bios max     4 crash:panic_smp selftest
crash-panic-smp-uefi     uefi max     2 crash:panic_smp selftest
crash-tlb-timeout        bios max     2 crash:tlb_timeout selftest
crash-smap               bios max     1 crash:smap      selftest
crash-smep               bios max     1 crash:smep      selftest
crash-control-pin        bios max     1 crash:control_pin selftest
crash-wx-uefi            uefi max     4 crash:wx        selftest
parked-bios-smp20        bios max    20 parked          selftest
boot-map-fail            bios max     1 boot_map_fail   selftest
boot-map-fail-uefi       uefi max     1 boot_map_fail   selftest
ap-alloc-fail            bios max     4 ap_alloc_fail   selftest
timer-intel              bios Skylake-Client 2 boot       release
timer-amd                bios EPYC    2 boot           release
timer-cpuid-fixture      bios max     2 timer_cpuid    selftest
timer-cpuid-delayed      bios max     2 timer_cpuid_delayed selftest
timer-cpuid-mismatch     bios max     2 timer_cpuid_mismatch selftest
timer-pm                 bios max     2 timer_pm       selftest
timer-hpet               bios max     2 timer_hpet     selftest
timer-pit                bios max     2 timer_pit      selftest
timer-pit-retry          bios max     2 timer_pit_retry selftest
timer-no-source          bios max     1 timer_failure  selftest
release-boot-bios-smp1   bios max     1 boot            release
release-boot-bios        bios max     4 boot            release
release-boot-uefi        uefi max     4 boot            release
no-serial-iommu-intel    uefi max     2 boot            release
no-serial-iommu-amd      bios max     2 boot            release
boot-diag-pci            uefi max     2 boot_diag_pci   release
boot-diag-pci-off        uefi max     2 boot_diag_pci_off release
boot-diag-nosmp          uefi max     2 boot_diag_nosmp release
boot-diag-no-i8042       uefi max     2 boot_diag_no_i8042 release
boot-diag-nops2          uefi max     2 boot_diag_nops2 release
usb-keyboard-boot        uefi max     2 usb_keyboard_boot release
usb-keyboard-shell       uefi max     2 usb_keyboard_shell cases
usb-hub-shell            uefi max     2 usb_keyboard_shell cases
usb-stall-shell          uefi max     2 usb_keyboard_shell cases
usb-hardware-log         uefi max     2 usb_hardware_log cases
hwtest-usb-log           uefi max     2 hwtest          selftest
hwtest-skipped-acpi      uefi max     2 hwtest          selftest
release-boot-qemu64      bios qemu64  1 boot            release
release-json-bios        bios max     4 json            cases
tfs-ram                  bios max     2 tfs             cases
user-shell               bios max     2 user_shell      cases
linux-programs           uefi max     2 linux_programs  release
linux-libraries          uefi max     2 linux_programs  release
linux-typing             uefi max     2 linux_programs  release
linux-shell              uefi max     4 linux_shell     release
linux-confine            uefi max     4 linux_shell     release
linux-wine               uefi max,-smap 4 linux_wine    release
linux-windows            uefi max     4 linux_windows   release
linux-many-windows       uefi max     4 linux_windows   release
linux-gtk                uefi max     4 linux_windows   release
memory-full              uefi max     2 memory_full     release
usb-net                  uefi max     2 usb_net         release
network-time             uefi max     2 network_time    release
usb-log-save             bios max     2 usb_log_save    release
tfs-disk                 uefi max     2 tfs_disk        cases
tfs-disk-foreign         uefi max     2 tfs_disk        cases
tfs-disk-ahci            uefi max     2 tfs_disk        cases
tfs-disk-ahci-blank      uefi max     2 tfs_disk        cases
tfs-disk-gpt             uefi max     2 tfs_disk        cases
tfs-disk-gpt-backup      bios max     2 tfs_disk        cases
tfs-disk-iommu-intel     uefi max     2 tfs_disk        cases
tfs-disk-iommu-intel-past uefi max    2 tfs_disk        cases
tfs-disk-iommu-amd       uefi max     2 tfs_disk        cases
tfs-disk-iommu-intel-dma uefi max     2 tfs_disk        cases
swap                     uefi max     2 swap            cases
swap-nvme                uefi max     4 swap            cases
swap-fails               uefi max     2 swap_fails      cases
unreadable-virtio        uefi max     2 unreadable      cases
unreadable-ahci          uefi max     2 unreadable      cases
unreadable-nvme          uefi max     2 unreadable      cases
foreign-fs               bios max     2 foreign_fs      cases
foreign-fs-mbr           bios max     2 foreign_fs_mbr  cases
foreign-fs-mbr-nvme      bios max     2 foreign_fs_mbr  cases
tfs-unlock               uefi max     2 tfs_unlock      cases
tfs-unlock-recovery      uefi max     2 tfs_unlock_recovery cases
install-virtio           uefi max     2 install_virtio  cases
driver-vm                uefi max,+svm,+npt 2 driver_vm     release
driver-vm-usb            bios max,+svm,+npt 2 driver_vm_usb release
driver-vm-restart        bios max,+svm,+npt 2 driver_vm_restart cases
driver-vm-restart-hub    bios max,+svm,+npt 2 driver_vm_restart cases
driver-vm-restart-pci-iommu-intel bios max,+svm,+npt 2 driver_vm_restart cases
driver-vm-pci-iommu-intel bios max,+svm,+npt 2 driver_vm_pci release
driver-vm-pci-iommu-amd  uefi max,+svm,+npt 2 driver_vm_pci release
driver-vm-pci-two-iommu-intel bios max,+svm,+npt 2 driver_vm_pci release
driver-vm-lend-iommu-intel bios max,+svm,+npt 2 driver_vm_lend cases
driver-vm-lend-two-iommu-intel bios max,+svm,+npt 2 driver_vm_lend cases
driver-vm-refused-iommu-intel bios max,+svm,+npt 2 driver_vm_refused cases
driver-vm-refused-iommu-intel-dma bios max,+svm,+npt 2 driver_vm_refused cases
driver-vm-pci-link-iommu-intel bios max,+svm,+npt 2 driver_vm_pci release
driver-vm-lend-link-iommu-intel bios max,+svm,+npt 2 driver_vm_lend cases
driver-vm-lend-reset-iommu-intel bios max,+svm,+npt 2 driver_vm_lend cases
driver-vm-refused-no-iommu bios max,+svm,+npt 2 driver_vm_refused cases
driver-vm-refused-list-no-iommu bios max,+svm,+npt 2 driver_vm_refused_list cases
driver-vm-refused-unknown-no-iommu bios max,+svm,+npt 2 driver_vm_refused cases
driver-vm-lend-beside-iommu-intel bios max,+svm,+npt 2 driver_vm_lend cases
driver-vm-lend-iommu-intel-dma bios max,+svm,+npt 2 driver_vm_lend cases
driver-vm-pci-no-iommu bios max,+svm,+npt 2 driver_vm_pci release
driver-vm-pci-link-no-iommu bios max,+svm,+npt 2 driver_vm_pci release
driver-vm-lend-no-iommu bios max,+svm,+npt 2 driver_vm_lend cases
driver-vm-lend-link-no-iommu bios max,+svm,+npt 2 driver_vm_lend cases
driver-vm-cards-no-iommu bios max,+svm,+npt 2 driver_vm_cards cases
driver-vm-cards-iommu-intel bios max,+svm,+npt 2 driver_vm_cards cases
install-ahci             uefi max     2 install_ahci    cases
install-nvme             uefi max     2 install_ahci    cases
install-by-hand          uefi max     2 install_by_hand release
install-by-hand-usb      uefi max     2 install_by_hand release
install-by-hand-stick    uefi max     2 install_by_hand release
install-cancel           uefi max     2 install_cancel  cases
log-issues               uefi max     2 log_issues      release
install-plain            uefi max     2 install_plain   cases
install-refused          uefi max     2 install_refused cases
update-refused           uefi max     2 update_refused  cases
update-file              uefi max     2 update_file     release
update-watch             uefi max     2 update_watch    release
poweroff-tfs             uefi max     2 poweroff        cases
reboot                   bios max     2 reboot          cases
reboot-uefi              uefi max     2 reboot          cases
release-crash-wx         bios max     2 crash:wx        release
release-crash-relro      bios max     1 crash:relro     release
release-panic-smp        bios max     4 crash:panic_smp release
linux-filter             uefi max     4 linux_shell     release
core-threads-barrier     bios EPYC     4,cores=2,threads=2 core_threads_barrier selftest
install-beside           uefi max     2 install_beside  release
install-disks            uefi max     2 install_disks   release
install-partitions       uefi max     2 install_partitions release
"

if [ "${TEST_RAM_MATRIX:-0}" = 1 ]; then
    CASES="
ram-2G                   uefi max     2 selftest        selftest
ram-4G                   uefi max     2 high_memory     selftest
ram-5G                   uefi max     2 high_memory     selftest
ram-16G                  uefi max     2 high_memory     selftest
ram-64G                  uefi max     2 high_memory     selftest
ram-sparse               uefi max     2 sparse_memory   selftest
"
    JOBS=1
fi

if [ "$VIRTUAL_GUEST" = 1 ]; then
    if [ "${TEST_GUEST_CASE:-}" = driver_vm ]; then
        guest_cpu=host
        [ "$VIRTUAL_GUEST_ACCEL" = tcg ] && guest_cpu=max,+svm,+npt
        CASES="
driver-vm                  bios $guest_cpu 1 driver_vm                  release
driver-vm-usb              bios $guest_cpu 1 driver_vm_usb              release
driver-vm-pci-iommu-intel  bios $guest_cpu 2 driver_vm_pci              release
"
    elif [ "${TEST_GUEST_CASE:-}" = driver_vm_attack ]; then
        CASES="
driver-vm-attack-iommu-intel bios max,+svm,+npt 2 driver_vm_attack      release
driver-vm-attack-iommu-amd bios max,+svm,+npt 2 driver_vm_attack        release
driver-vm-attack-no-iommu bios max,+svm,+npt 2 driver_vm_attack        release
driver-vm-attack-sound-iommu-intel bios max,+svm,+npt 2 driver_vm_attack_sound release
"
    elif [ "${TEST_GUEST_CASE:-}" = driver_vm_wifi ]; then
        CASES="
driver-vm-wifi             bios max,+svm,+npt 1 driver_vm_wifi             release
driver-vm-wifi-known       bios max,+svm,+npt 1 driver_vm_wifi_known       release
driver-vm-wifi-plain       bios max,+svm,+npt 1 driver_vm_wifi_plain       release
driver-vm-wifi-lent-iommu-intel bios max,+svm,+npt 2 driver_vm_wifi_lent    release
"
    elif [ "${TEST_GUEST_CASE:-}" = driver_vm_sound ]; then
        CASES="
driver-vm-sound-iommu-intel bios max,+svm,+npt 2 driver_vm_sound        release
driver-vm-sound-iommu-amd  uefi max,+svm,+npt 2 driver_vm_sound        release
driver-vm-sound-play-iommu-intel bios max,+svm,+npt 2 driver_vm_play_sound release
driver-vm-sound-linux-iommu-intel uefi max,+svm,+npt 2 driver_vm_linux_sound release
driver-vm-lend-sound-iommu-intel bios max,+svm,+npt 2 driver_vm_lend_sound cases
driver-vm-refused-sound-no-iommu bios max,+svm,+npt 2 driver_vm_refused_sound cases
driver-vm-package-sound-iommu-intel bios max,+svm,+npt 2 driver_vm_package_sound cases
"
        # They play in real time on a processor that QEMU emulates: beside others a slow computer fails them (DOS-373).
        JOBS=1
    elif [ "$VIRTUAL_GUEST_ACCEL" = tcg ]; then
        # Emulated AMD virtualization, so any machine can run it. Intel's is not emulated by QEMU.
        CASES="
virtual-guest              bios max,+svm,+npt 1 virtual_guest              selftest
virtual-guest-extended     bios max,+svm,+npt 1 virtual_guest_extended     selftest
virtual-guest-restrictions bios max,+svm,+npt 1 virtual_guest_restrictions selftest
virtual-machine            bios max,+svm,+npt 1 virtual_machine            selftest
virtual-machine-smp        bios max,+svm,+npt 2 virtual_machine            selftest
crash-panic-guest          bios max,+svm,+npt 2 crash:panic_guest          selftest
"
    elif [ "${TEST_GUEST_CASE:-}" = crash:panic_guest ]; then
        CASES="crash-panic-guest bios host 2 crash:panic_guest selftest"
    else
        CASES="virtual-guest bios host 1 ${TEST_GUEST_CASE:-virtual_guest} selftest"
    fi
    FILTER=${TEST_FILTER:-}
fi

# Build one ISO per kernel and test value (only limine.conf differs).
make_iso() {
    local value=$1 kernel=$2 dir="$OUT/iso-$2-${1//:/-}" root=$ISO_ROOT
    local cmdline="test=$value"
    case "$value" in
        driver_vm_refused) cmdline="test=$value cards=shielded" ;;
        boot_diag_pci) cmdline="test=boot boottrace" ;;
        boot_diag_pci_off) cmdline="test=boot boottrace pci=off" ;;
        iommu_attack_off) cmdline="test=iommu_attack iommu=off" ;;
        boot_diag_nosmp) cmdline="test=boot boottrace nosmp" ;;
        # From the file, below.
        core_threads_one) cmdline="test=boot" ;;
        # QEMU without KVM has no IBRS, so the kernel only counts what it would have done.
        core_threads_leak) cmdline="test=selftest ibrs=pretend" ;;
        core_threads_barrier) cmdline="test=selftest ibrs=pretend-barrier" ;;
        core_threads_shared) cmdline="test=boot threads=shared barrier=on" ;;
        core_threads_apart) cmdline="test=selftest threads=apart" ;;
        core_threads_one_tests) cmdline="test=selftest threads=one" ;;
        boot_diag_no_i8042) cmdline="test=boot boottrace" ;;
        boot_diag_nops2) cmdline="test=boot boottrace nops2" ;;
        usb_hardware_log) cmdline="test=usb_keyboard_shell hwlog" ;;
        install_virtio|install_ahci|install_cancel|install_plain) cmdline="test=$value install" ;;
        update|update_cancel|update_refused) cmdline="test=$value update" ;;
        update_large|update_damaged) cmdline="test=update_refused update" ;;
    esac
    [ "$kernel" = selftest ] && root=$ISO_ROOT_SELFTEST
    [ -f "$dir.iso" ] && return
    cp -r "$root" "$dir"
    # The installer keeps the system it carries, with the shipped kernel: that is what these cases install.
    [ "$kernel" = cases ] && { cp "$KERNEL_CASES" "$dir/boot/kernel" || exit 2; }
    if [[ "$value" != driver_vm* ]]; then
        # Without it Toren's own driver has the USB network adapter.
        rm -f "$dir/boot/user"/driver-vm-*
    elif [[ "$value" = driver_vm*_sound ]]; then
        # The sound guest alone, or the one that attacks in its place.
        rm -f "$dir/boot/user"/driver-vm-*
        cp "$DRIVER_VM_LINUX" "$dir/boot/user/driver-vm-sound-linux" || exit 2
        cp "$DRIVER_VM_RAMDISK" "$dir/boot/user/driver-vm-sound-ramdisk" || exit 2
    elif [ -n "${DRIVER_VM_LINUX:-}" ]; then
        cp "$DRIVER_VM_LINUX" "$dir/boot/user/driver-vm-linux"
        cp "$DRIVER_VM_RAMDISK" "$dir/boot/user/driver-vm-ramdisk"
        # The archive belongs to its guest.
        rm -f "$dir/boot/user/driver-vm-firmware"
        [ -z "${DRIVER_VM_FIRMWARE:-}" ] || cp "$DRIVER_VM_FIRMWARE" "$dir/boot/user/driver-vm-firmware" || exit 2
    fi
    if [ "$value" = driver_vm_package_sound ]; then
        # The same guest as a driver package: the system has no guest for sound itself, only a list that says what the package is.
        mv "$dir/boot/user/driver-vm-sound-linux" "$dir/boot/user/package-linux" && mv "$dir/boot/user/driver-vm-sound-ramdisk" "$dir/boot/user/package-ramdisk" || exit 2
        printf 'release test\ndevices sound\n' > "$dir.package"
        for file in linux ramdisk; do
            echo "file $file $(stat -c %s "$dir/boot/user/package-$file") $(sha384sum "$dir/boot/user/package-$file" | cut -d' ' -f1) $file" >> "$dir.package"
        done
        sh tools/driver-vm/package-list.sh "$dir.package" > "$dir/boot/user/driver-packages" || exit 2
    fi
    # A list that cannot be read: without it this card would be lent.
    if [ "$value" = driver_vm_refused_list ]; then
        printf '\377\n' > "$dir/boot/user/driver-list"
        printf 'package\n' > "$dir/boot/user/driver-packages"
    fi
    # An image has the guest for sound too, and a test kernel lends sound when it is there: that has cases of its own.
    [[ "$kernel" = cases && "$value" = driver_vm* && "$value" != driver_vm*_sound ]] && rm -f "$dir/boot/user"/driver-vm-sound-*
    # The installer with a system for large slots only.
    [ "$value" != update_large ] || cp "$LARGE_INSTALLER"/* "$dir/boot/user/" || exit 2
    # One wrong byte in the middle of the system, as from a stick that is read wrongly.
    if [ "$value" = update_damaged ]; then
        python3 -I -c 'import sys
with open(sys.argv[1], "r+b") as file:
    at = file.seek(0, 2) // 2
    file.seek(at)
    byte = file.read(1)[0]
    file.seek(at)
    file.write(bytes([byte ^ 1]))' "$dir/boot/user/system.image" || exit 2
    fi
    if [ "$value" = linux_programs ]; then
        # The ordinary boot, with test programs of linux/ beside Toren's own.
        cmdline="lang=en keymap=us"
        cp "$LINUX_PROGRAMS"/* "$dir/boot/user/"
    fi
    [[ "$value" = @(usb_net|network_time) ]] && { cp "$LINUX_NETWORK"/* "$dir/boot/user/" || exit 2; }
    [ "$value" = usb_net ] && { cp "$TEST_FETCH" "$dir/boot/user/fetch" && cp "$TEST_PACKAGES" "$dir/boot/user/packages" && cp "$TEST_SHELL" "$dir/boot/user/shell" && cp "$TEST_UPDATE_CHECK" "$dir/boot/user/update-check" || exit 2; }
    [[ "$value" = @(linux_shell|linux_wine|linux_windows|memory_full) ]] && cmdline="lang=en keymap=us"
    # The ordinary boot: the network service starts with the desktop's services.
    [[ "$value" = @(usb_net|network_time|usb_log_save|driver_vm_usb|driver_vm_pci|driver_vm_attack*|driver_vm_sound|driver_vm_play_sound|driver_vm_linux_sound|driver_vm_wifi*) ]] && cmdline="lang=en keymap=us"
    # tests/driver_vm_sound.py listens to the first step.
    [[ "$value" = @(driver_vm_sound|driver_vm_attack_sound) ]] && cmdline+=" sound-tone=5:1024,512"
    # What Linux says is in the hardware log, which this shows on the screen.
    [[ "$value" = @(driver_vm_usb|driver_vm_pci|driver_vm_attack*|driver_vm_sound) ]] && cmdline+=" hwlog"
    printf 'timeout: 0\n\n/Toren OS (test)\n    protocol: limine\n    path: boot():/boot/kernel\n    kaslr: yes\n    cmdline: %s\n' \
        "$cmdline" > "$dir/boot/limine/limine.conf"
    # The install and update boots get exactly the programs of the real boot entry, so a disk
    # driver missing there fails its case (DOS-263).
    local entry=
    [[ "$cmdline" = *" install" ]] && entry='//Install Toren OS (text)'
    [[ "$cmdline" = *" update" ]] && entry='//Update Toren OS'
    if [[ "$value" = @(core_threads_one|core_threads_shared) ]]; then
        # The boot line wins over the file, which says the same in both.
        mkdir -p "$dir/toren"
        printf '%s\n' 'threads = "one"' 'barrier = "off"' > "$dir/toren/boot.conf"
        echo '    module_path: boot():/toren/boot.conf' >> "$dir/boot/limine/limine.conf"
    fi
    [ -n "$entry" ] && entry_modules "$entry" "$root/boot/limine/limine.conf" >> "$dir/boot/limine/limine.conf"
    # Kernel selftests measure resource ownership without desktop services.
    # The settings integration tests boot the normal GUI configuration.
    local m
    for m in "$dir"/boot/user/*; do
        [ -n "$entry" ] && break
        # Only for the installer's boots, and large.
        [ "${m##*/}" = system.image ] && continue
        if [[ "$kernel" = selftest && "${m##*/}" = @(settings-server|net-service) ]]; then
            continue
        fi
        [ -f "$m" ] && printf '    module_path: boot():/boot/user/%s\n' "${m##*/}" >> "$dir/boot/limine/limine.conf"
    done
    xorriso -as mkisofs -R -r -J \
        -b boot/limine/limine-bios-cd.bin -no-emul-boot -boot-load-size 4 -boot-info-table \
        -hfsplus -apm-block-size 2048 \
        --efi-boot boot/limine/limine-uefi-cd.bin -efi-boot-part --efi-boot-image \
        --protective-msdos-label "$dir" -o "$dir.iso" >/dev/null 2>&1
}

# The module lines of boot entry $1 in the limine.conf $2.
entry_modules() {
    awk -v title="$1" '/^\//{ on = ($0 == title) } on && /^    module_path: /' "$2"
}

# tfs-recovery on an installed disk (see the install cases). Output in
# $OUT/<case>-recovery.log.
tfs_recovery_check() {
    local name=$1 disk=$2 log="$OUT/$1-recovery.log" out="$OUT/$1-recovery"
    local before words listing
    before=$(sha256sum < "$disk")
    rm -rf "$out" && mkdir -p "$out"
    {
        "$TFS_RECOVERY" --secret-stdin "$disk" info <<< "test" &&
            "$TFS_RECOVERY" --secret-stdin "$disk" cp /a.txt "$out/a.txt" <<< "test" &&
            grep -qx 'persisted across reboot' "$out/a.txt" || return 1
        # The grid the installer printed: 24 numbered words in four columns.
        words=$(awk '/Your recovery key/ { n = 0; delete w; on = 1; next }
                     on && /Write these 24 words/ { on = 0; next }
                     on { gsub(/\033\[[0-9;]*m/, ""); for (i = 1; i < NF; i++)
                          if ($i ~ /^[0-9]+$/ && $i >= 1 && $i <= 24) w[$i] = $(i + 1) }
                     END { for (i = 1; i <= 24; i++) printf "%s ", w[i] }' "$OUT/$name.log")
        [[ $(wc -w <<< "$words") = 24 ]] || { echo "no recovery key in $name.log"; return 1; }
        listing=$("$TFS_RECOVERY" --secret-stdin "$disk" ls / <<< "$words") || return 1
        echo "$listing"
        grep -qE ' a\.txt$' <<< "$listing" || return 1
        # File times are wall-clock time from the RTC, not time since boot (DOS-214).
        grep -q ' 1970-' <<< "$listing" && { echo "file times from 1970"; return 1; }
        "$TFS_RECOVERY" --secret-stdin "$disk" ls / <<< "wrong"
        [[ $? = 3 ]] || return 1
        [[ $(sha256sum < "$disk") = "$before" ]] || { echo "the disk changed"; return 1; }
    } > "$log" 2>&1
}

# One more boot of the case that calls it, on the same machine and disk: serial output in
# $OUT/<case>-$1.log, from the ISO $2 if there is one, else from the disk alone.
extra_boot() {
    local cd=()
    # UEFI follows `bootindex`, not `-boot`: the disk could start too.
    [ -n "${2:-}" ] && cd=(-drive "if=none,id=stick,media=cdrom,readonly=on,file=$2" -device ide-cd,drive=stick,bootindex=0)
    timeout "$TIMEOUT" qemu-system-x86_64 -M "$machine" -cpu "$cpu" -m "$memory" -smp "$smp" \
        "${devices[@]}" "${cd[@]}" -no-reboot -display none -serial "file:$OUT/$name-$1.log" \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 "${fwflag[@]}" >/dev/null 2>&1
    local rc=$?
    [[ $rc = 33 ]] && return
    # 0: the guest reset itself (-no-reboot), 124: timeout, 134 and 139: QEMU crashed.
    echo "TEST: boot $1 ended with QEMU exit code $rc" >> "$OUT/$name-$1.log"
    return 1
}

# `install-by-hand`: the ISO of `make iso`, a disk, and a keyboard (tests/install_by_hand.py).
install_by_hand_case() {
    local name=$1 cpu=$2 smp=$3 dir="$OUT/$1" start=$SECONDS verdict=OK usb=()
    [[ "$name" = install-by-hand-@(usb|stick) ]] && usb=("--${name##*-}")
    rm -rf "$dir" && mkdir -p "$dir"
    timeout $((5 * TIMEOUT)) python3 -I tests/install_by_hand.py "${usb[@]}" "$dir" "$ISO" "$ISO_ROOT/boot/kernel" \
        qemu-system-x86_64 -M q35 -cpu "$cpu" -m 512M -smp "$smp" -bios "$OVMF" \
        > "$OUT/$name.log" 2>&1 || verdict="FAIL (the end of $OUT/$name.log says where)"
    rm -f "$dir"/*.raw "$dir"/*.img
    echo "33 33" > "$OUT/$name.rc"
    echo "$name|$verdict|$((SECONDS - start))" > "$OUT/$name.result"
}

# `log-issues`: the same ISO as a USB stick, and a keyboard (tests/log_issues.py).
log_issues_case() {
    local name=$1 cpu=$2 smp=$3 dir="$OUT/$1" start=$SECONDS verdict=OK
    rm -rf "$dir" && mkdir -p "$dir"
    timeout $((5 * TIMEOUT)) python3 -I tests/log_issues.py "$dir" "$ISO" \
        qemu-system-x86_64 -M q35 -cpu "$cpu" -m 512M -smp "$smp" -bios "$OVMF" \
        > "$OUT/$name.log" 2>&1 || verdict="FAIL (the end of $OUT/$name.log says where)"
    rm -f "$dir"/*.raw
    echo "33 33" > "$OUT/$name.rc"
    echo "$name|$verdict|$((SECONDS - start))" > "$OUT/$name.result"
}

# `install-beside`: the same ISO and keyboard, on a disk that another system shares
# (tests/install_beside.py).
install_beside_case() {
    local name=$1 cpu=$2 smp=$3 dir="$OUT/$1" start=$SECONDS verdict=OK
    rm -rf "$dir" && mkdir -p "$dir"
    timeout $((5 * TIMEOUT)) python3 -I tests/install_beside.py "$dir" "$ISO" \
        qemu-system-x86_64 -M q35 -cpu "$cpu" -m 512M -smp "$smp" \
        > "$OUT/$name.log" 2>&1 || verdict="FAIL (the end of $OUT/$name.log says where)"
    rm -f "$dir"/*.raw "$dir"/*.fd
    echo "33 33" > "$OUT/$name.rc"
    echo "$name|$verdict|$((SECONDS - start))" > "$OUT/$name.result"
}

# `install-partitions`: the same, on a disk where a person makes partitions first (tests/install_partitions.py).
install_partitions_case() {
    local name=$1 cpu=$2 smp=$3 dir="$OUT/$1" start=$SECONDS verdict=OK
    rm -rf "$dir" && mkdir -p "$dir"
    timeout $((5 * TIMEOUT)) python3 -I tests/install_partitions.py "$dir" "$ISO" \
        qemu-system-x86_64 -M q35 -cpu "$cpu" -m 512M -smp "$smp" \
        > "$OUT/$name.log" 2>&1 || verdict="FAIL (the end of $OUT/$name.log says where)"
    rm -f "$dir"/*.raw "$dir"/*.fd
    echo "33 33" > "$OUT/$name.rc"
    echo "$name|$verdict|$((SECONDS - start))" > "$OUT/$name.result"
}

# `install-disks`: the same, in a computer with three disks (tests/install_disks.py).
install_disks_case() {
    local name=$1 cpu=$2 smp=$3 dir="$OUT/$1" start=$SECONDS verdict=OK
    rm -rf "$dir" && mkdir -p "$dir"
    timeout $((5 * TIMEOUT)) python3 -I tests/install_disks.py "$dir" "$ISO" user/foreign-fs/tests/images \
        qemu-system-x86_64 -M q35 -cpu "$cpu" -m 512M -smp "$smp" \
        > "$OUT/$name.log" 2>&1 || verdict="FAIL (the end of $OUT/$name.log says where)"
    rm -f "$dir"/*.raw "$dir"/*.fd
    echo "33 33" > "$OUT/$name.rc"
    echo "$name|$verdict|$((SECONDS - start))" > "$OUT/$name.result"
}

# One checksum for the installed disk $1: the files on its ESP and every byte outside it. Not the
# whole image: OVMF without variable storage writes its variables to the file NvVars on the ESP.
installed_sum() {
    local files="$1.files"
    rm -rf "$files" && mkdir "$files" && mcopy -s -m -i "$1@@1M" ::/ "$files" || return 1
    rm -f "$files/NvVars"
    python3 -I tests/gpt_disk.py keep "$1" 1 || return 1
    { cat "$1.kept"; (cd "$files" && find . -type f -print0 | sort -z | xargs -0 sha256sum); } | sha256sum
    rm -rf "$files"
}

# Whether the FAT images $1 and $2 hold the same files, except the boot settings and what OVMF
# keeps there, and any more of the files named $3: a block that the installer leaves out shows what the disk held before (DOS-268).
same_files() {
    local dir="$1.files" ok=0
    rm -rf "$dir" && mkdir -p "$dir/a" "$dir/b" &&
        mcopy -s -m -i "$1" ::/ "$dir/a" && mcopy -s -m -i "$2" ::/ "$dir/b" &&
        diff -r -x boot.conf -x NvVars -x "${3:-boot.conf}" "$dir/a" "$dir/b" >/dev/null && ok=1
    rm -rf "$dir"
    [ "$ok" = 1 ]
}

# The first line of the start menu of the installed disk $1: which slot is the usual one, and what
# the other one holds (user/boot-slots.rs).
menu_of() {
    mtype -i "$1@@1M" ::/boot/limine/limine.conf | sed -n 's/^# TOREN-SLOTS-1 //p'
}

# Whether the system in partition $2 of the installed disk $1 is the one the installer carries.
new_system() {
    local slot="$OUT/$name-slot.img" ok=0
    python3 -I tests/gpt_disk.py extract "$1" "$2" "$slot" && fsck.fat -n "$slot" >/dev/null &&
        same_files "$slot" build/system.img && ok=1
    rm -f "$slot"
    [ "$ok" = 1 ]
}

# Whether partition 1 of the installed disk $1 is the selector the installer carries; the menu is
# `menu_of`'s.
new_selector() {
    local esp="$OUT/$name-selector.img" ok=0
    python3 -I tests/gpt_disk.py extract "$1" 1 "$esp" && fsck.fat -n "$esp" >/dev/null &&
        same_files "$esp" build/selector.img limine.conf && ok=1
    rm -f "$esp"
    [ "$ok" = 1 ]
}

# `installed_sum` of `disk`, and what lies where the last slot of a converted disk is. On a disk from before the slots that is
# free space in its first partition. Of a disk whose conversion was cut off all but the last sector: OVMF repairs the damaged
# copy of the partition table there by itself.
untouched_sum() {
    mdir -i "$disk@@1M" ::/ >/dev/null 2>&1 || { head -c -512 "$disk" | sha256sum; return; }
    installed_sum "$disk" && tail -c +$((147 * 1048576 + 1)) "$disk" | head -c $((110 * 1048576)) | sha256sum
}

# Whether `update` with the ISO of $1 says $2 on `disk` and writes nothing. $3: when, for the log.
update_refuses() {
    local sum
    sum=$(untouched_sum) || { echo "untouched_sum"; return 1; }
    extra_boot "$1-$3" "$OUT/iso-cases-$1.iso" && grep -aqF "$2" "$OUT/$name-$1-$3.log" ||
        { echo "$1 was not refused ($3)"; return 1; }
    [[ $(untouched_sum) = "$sum" ]] || { echo "$1 changed the disk ($3)"; return 1; }
    # OVMF's own list of what to start, which that start with only the stick in it changed: its shell would now come before the disk.
    mdel -i "$disk@@1M" ::/NvVars 2>/dev/null
    return 0
}

# "Update Toren OS" (ADR-0058) on the disk an install case made and wrote /a.txt to. Called by
# run_case_once; $1 is the disk, $2 the test's limine.conf for a slot. Says `pass` or what is wrong.
update_check() {
    local disk=$1 conf=$2 log="$OUT/$name-update.log" before too_large="too large for this disk's system partitions"
    if [[ "$name" = install-ahci ]]; then
        # A wrong code, and then a file system from a version this one does not know.
        before=$(installed_sum "$disk") || { echo "installed_sum"; return; }
        extra_boot update-cancel "$OUT/iso-cases-update_cancel.iso" &&
            grep -aqF 'is not the code that `update` shows: nothing was written' "$OUT/$name-update-cancel.log" ||
            { echo "a wrong update code"; return; }
        [[ $(installed_sum "$disk") = "$before" ]] || { echo "a wrong update code changed the disk"; return; }
        python3 -I tests/gpt_disk.py tfs-newer "$disk" || { echo "tfs-newer"; return; }
        before=$(installed_sum "$disk") || { echo "installed_sum"; return; }
        extra_boot update-newer "$OUT/iso-cases-update_refused.iso" &&
            grep -aqF 'cannot use the files on the disk' "$OUT/$name-update-newer.log" ||
            { echo "files of a newer version were not refused"; return; }
        [[ $(installed_sum "$disk") = "$before" ]] || { echo "a refused update changed the disk"; return; }
        echo pass
        return
    fi
    if [[ "$name" = install-plain ]]; then
        # The new version goes into the free slot, on trial. Nothing else on the disk changes but
        # the menu, and the disk starts the version it had.
        python3 -I tests/gpt_disk.py keep "$disk" 1,4 || { echo "keep"; return; }
        # Another boot loader in the first partition is replaced too. As long as the right one: how many clusters are free is
        # not written down again, and `fsck.fat` would say so.
        mcopy -n -i "$disk@@1M" ::/EFI/BOOT/BOOTX64.EFI "$disk.efi" &&
            printf 'another one' | dd of="$disk.efi" bs=1 seek=4096 conv=notrunc status=none &&
            mcopy -o -i "$disk@@1M" "$disk.efi" ::/EFI/BOOT/BOOTX64.EFI && ! new_selector "$disk" || { echo "another boot loader"; return; }
        rm -f "$disk.efi"
        extra_boot update "$OUT/iso-cases-update.iso" &&
            grep -aqF 'installer: replacing the program that shows the first start menu' "$log" && ! grep -aqF WARNING "$log" &&
            grep -aqF 'installer: done. The new version is on the disk.' "$log" &&
            grep -aqF 'At start: language sv, keyboard se.' "$log" || { echo "the update boot"; return; }
        python3 -I tests/gpt_disk.py kept "$disk" 1,4 ||
            { echo "the update wrote outside the start partition and the free slot"; return; }
        [[ $(menu_of "$disk") = "a trial" ]] && new_system "$disk" 4 || { echo "the new version in slot B"; return; }
        new_selector "$disk" || { echo "the boot loader was not replaced"; return; }
        # OVMF keeps its boot order in this file, and the start from the stick took the disk out of it.
        mdel -i "$disk@@1M" ::/NvVars || { echo "NvVars"; return; }
        extra_boot usual && grep -aqE '^TEST: tfs_disk phase=read pass' "$OUT/$name-usual.log" ||
            { echo "the version the disk had did not start after the update"; return; }
        [[ $(menu_of "$disk") = "a trial" ]] || { echo "the usual version changed the menu"; return; }
        # Chosen in the menu, the new one starts as for a person, and takes over after a minute.
        python3 -I tests/gpt_disk.py choose "$disk" || { echo "choose"; return; }
        local works='the new version works and is the usual one from now on' trial="$OUT/$name-trial.log" qemu n
        qemu-system-x86_64 -M "$machine" -cpu "$cpu" -m "$memory" -smp "$smp" "${devices[@]}" -no-reboot \
            -display none -serial "file:$trial" "${fwflag[@]}" >/dev/null 2>&1 &
        qemu=$!
        for ((n = 0; n < TIMEOUT; n++)); do
            grep -aqF "$works" "$trial" 2>/dev/null && break
            sleep 1
        done
        kill "$qemu" 2>/dev/null
        wait "$qemu" 2>/dev/null
        grep -aqF "$works" "$trial" && grep -aqF 'started for a try' "$trial" &&
            [[ $(menu_of "$disk") = "b previous" ]] || { echo "the new version did not become the usual one"; return; }
        echo pass
        return
    fi
    # A disk from before the slots gets them, and an older system with settings of its own is
    # replaced. `install-virtio`: the same, cut off while the table was written, and finished here.
    python3 -I tests/gpt_disk.py to-old "$disk" && before=$(python3 -I tests/gpt_disk.py tfs "$disk") ||
        { echo "to-old"; return; }
    if [[ "$name" = install-virtio ]]; then
        python3 -I tests/gpt_disk.py cut "$disk" || { echo "cut"; return; }
        # A system for large slots must not send its user to a new installation: the files are still there.
        update_refuses update_large "write the earlier version of Toren to a stick" cut || return
    fi
    if [[ "$name" = install-nvme ]]; then
        update_refuses update_damaged "the system on the stick is damaged" before &&
            update_refuses update_large "$too_large" before || return
    fi
    extra_boot update "$OUT/iso-cases-update.iso" &&
        grep -aqF 'installer: done. Toren OS is updated, and from now on' "$log" &&
        grep -aqF 'At start: language sv, keyboard se.' "$log" || { echo "the update boot"; return; }
    if [[ "$name" = install-virtio ]]; then
        grep -aqF 'An earlier update of this disk was cut off' "$log" || { echo "the cut-off update was not seen"; return; }
    fi
    python3 -I tests/gpt_disk.py installed "$disk" converted || { echo "the converted table"; return; }
    [[ $(python3 -I tests/gpt_disk.py tfs "$disk") = "$before" ]] ||
        { echo "the conversion changed the Toren partition or its entry"; return; }
    [[ $(menu_of "$disk") = "b none" ]] && new_system "$disk" 4 && new_selector "$disk" || { echo "the new system in slot B, or the start partition"; return; }
    if [[ "$name" = install-nvme ]]; then
        update_refuses update_large "$too_large" after || return
        mtype -i "$disk@@1M" ::/toren/boot.conf | grep -qx 'time = "off"' || { echo "a boot setting was lost"; return; }
    fi
    mcopy -o -i "$disk@@147M" "$conf" ::/boot/limine/limine.conf && mcopy -o -i "$disk@@147M" "$KERNEL_INSTALLED" ::/boot/kernel &&
        extra_boot updated &&
        grep -aqE '^TEST: tfs_disk phase=read pass' "$OUT/$name-updated.log" &&
        grep -aqF 'Boot settings (toren/boot.conf): lang=sv keymap=se' "$OUT/$name-updated.log" ||
        { echo "the updated disk lost the file or its settings, or did not start"; return; }
    echo pass
}

# `update-watch`: the desktop looks for updates by itself (ADR-0058 section 8), against a server of the test's own.
update_watch_case() {
    local name=$1 cpu=$2 smp=$3 dir="$OUT/$1" start=$SECONDS verdict=OK
    rm -rf "$dir" && mkdir -p "$dir"
    timeout $((3 * TIMEOUT)) python3 -I tests/update_watch.py "$dir" "$TEST_UPDATE_CHECK" "$NOTICES" \
        qemu-system-x86_64 -M q35,i8042=off -cpu "$cpu" -m 1G -smp "$smp" -bios "$OVMF" -no-reboot -display none -vga std \
        > "$OUT/$name.log" 2>&1 || verdict="FAIL (the end of $OUT/$name.log says where)"
    rm -f "$dir"/*.raw "$dir"/*.img
    echo "33 33" > "$OUT/$name.rc"
    echo "$name|$verdict|$((SECONDS - start))" > "$OUT/$name.result"
}
# `update-file`: signed update files on USB sticks (ADR-0058 step 3). tests/update_file.py makes the
# disk and the files, boots the disk by itself several times and judges it all.
update_file_case() {
    local name=$1 cpu=$2 smp=$3 dir="$OUT/$1" start=$SECONDS verdict=OK
    rm -rf "$dir" && mkdir -p "$dir"
    # What its server answers is its own: `usb-net` changes the other answer, and can run at the same time.
    TOREN_TEST_NOTICE="$dir/answer" TOREN_TEST_UPDATE="$dir/update" \
        timeout $((5 * TIMEOUT)) python3 -I tests/update_file.py "$dir" "$TEST_UPDATER" "$NEXT_UPDATER" "$NEXT_CHECK" "$TEST_SHELL" "$TEST_FILES" "$SIGN_UPDATE" \
        "$UPDATE_KEYS"/{test,other}.key "$NOTICES/secret" \
        qemu-system-x86_64 -M q35,i8042=off -cpu "$cpu" -m 512M -smp "$smp" -bios "$OVMF" -no-reboot -display none \
        > "$OUT/$name.log" 2>&1 || verdict="FAIL (the end of $OUT/$name.log says where)"
    rm -f "$dir"/*.raw "$dir"/*.img "$dir/update"
    echo "33 33" > "$OUT/$name.rc"
    echo "$name|$verdict|$((SECONDS - start))" > "$OUT/$name.result"
}

run_case_once() {
    [[ "$1" = update-watch ]] && { update_watch_case "$1" "$3" "$4"; return; }
    [[ "$1" = update-file ]] && { update_file_case "$1" "$3" "$4"; return; }
    [[ "$1" = install-partitions ]] && { install_partitions_case "$1" "$3" "$4"; return; }
    [[ "$1" = install-disks ]] && { install_disks_case "$1" "$3" "$4"; return; }
    [[ "$1" = install-beside ]] && { install_beside_case "$1" "$3" "$4"; return; }
    [[ "$1" = log-issues ]] && { log_issues_case "$1" "$3" "$4"; return; }
    [[ "$1" = install-by-hand* ]] && { install_by_hand_case "$1" "$3" "$4"; return; }
    local name=$1 fw=$2 cpu=$3 smp=$4 value=$5 kernel=$6 iso="$OUT/iso-$6-${5//:/-}.iso" elf=$KERNEL
    [ "$kernel" = selftest ] && elf=$KERNEL_SELFTEST
    [ "$kernel" = cases ] && elf=$KERNEL_CASES
    local fwflag=() accelerator=() devices=() machine=q35 memory=512M
    if [[ "$name" = boot-diag-no-i8042 || "$name" = selftest-no-i8042 || "$name" = usb-keyboard-shell ||
        "$name" = @(usb-hub-shell|usb-stall-shell|usb-hardware-log|usb-log-save) ]]; then
        machine=q35,i8042=off
    elif [[ "$name" = high-memory ]]; then
        machine=q35,max-ram-below-4g=2G
        memory=5G
    elif [[ "$name" = linux-wine ]]; then
        # With 512 MiB Wine's background programs leave no room for others.
        memory=768M
        # It took 109 s alone and 171 s beside others.
        local TIMEOUT=$((2 * TIMEOUT))
    elif [[ "$name" = ram-sparse ]]; then
        machine=q35,max-ram-below-4g=2G
        memory=16G
    elif [[ "$name" = ram-* ]]; then
        machine=q35,max-ram-below-4g=2G
        memory=${name#ram-}
    elif [[ "$name" = pci-no-mcfg || "$name" = pci-mcfg-in-ram ]]; then
        # An older PC without the ACPI table that says where PCI Express is (MCFG).
        machine=pc
    fi
    if [[ "$name" = usb-keyboard-boot ]]; then
        devices=(-device pcie-root-port,id=pci-test-port
            -device nec-usb-xhci,bus=pci-test-port,id=xhci,msi=on
            -device usb-kbd,bus=xhci.0)
    elif [[ "$name" = @(usb-keyboard-shell|usb-hardware-log) ]]; then
        # No PS/2 at all: every key must come through the USB driver.
        devices=(-device pcie-root-port,id=pci-test-port
            -device nec-usb-xhci,bus=pci-test-port,id=xhci,msi=on
            -device usb-kbd,bus=xhci.0,port=1,id=usbkbd
            -device usb-mouse,bus=xhci.0,port=2)
    elif [[ "$name" = usb-stall-shell ]]; then
        # A keyboard that refuses requests for data, as some real ones do and QEMU's own never does (#529).
        devices=(-device pcie-root-port,id=pci-test-port
            -device nec-usb-xhci,bus=pci-test-port,id=xhci,msi=on
            -chardev "socket,id=keyboard,path=$OUT/$name.usb,server=on,wait=off"
            -device usb-redir,chardev=keyboard,bus=xhci.0,port=1
            -device usb-mouse,bus=xhci.0,port=2)
    elif [[ "$name" = usb-hub-shell ]]; then
        # The same, behind hubs: keyboard on port 1 of a hub on QEMU USB 2
        # port 1 (xHCI root port 5), mouse on port 2 of a second hub on that
        # hub's port 3 (two tiers). Five more mice there: nine devices at the same time (#649).
        devices=(-device pcie-root-port,id=pci-test-port
            -device nec-usb-xhci,bus=pci-test-port,id=xhci,msi=on
            -device usb-hub,bus=xhci.0,port=1
            -device usb-kbd,bus=xhci.0,port=1.1,id=usbkbd
            -device usb-hub,bus=xhci.0,port=1.3
            -device usb-mouse,bus=xhci.0,port=1.3.2
            -device usb-mouse,bus=xhci.0,port=1.3.3 -device usb-mouse,bus=xhci.0,port=1.3.4
            -device usb-mouse,bus=xhci.0,port=1.3.5 -device usb-mouse,bus=xhci.0,port=1.3.6
            -device usb-mouse,bus=xhci.0,port=1.3.7)
    elif [[ "$name" = @(usb-net|driver-vm-usb|driver-vm-restart|driver-vm-restart-hub) ]]; then
        # QEMU's own network behind the adapter, which nothing outside sees, with a web server on three ports: HTTP,
        # and HTTPS with a certificate from the authority that TEST_FETCH trusts and from another.
        local web="guestfwd=tcp:10.0.2.100" answer="cmd:python3 -I tests/http_answer.py"
        devices=(-device qemu-xhci,id=xhci
            -netdev "user,id=net0,restrict=on,$web:80-$answer,$web:443-$answer p256,$web:444-$answer rsa"
            -device usb-net,id=adapter,netdev=net0,bus=xhci.0)
        [[ "$name" = *-hub ]] && devices=("${devices[@]:0:2}" -device usb-hub,bus=xhci.0,port=1 "${devices[@]:2}") && devices[-1]+=,port=1.2
    elif [[ "$name" = driver-vm-@(*-sound|sound)-* ]]; then
        # A sound controller in the chipset's chip, as in real computers. QEMU looks at its clock often enough for 512 frames.
        devices=(-nic none -device ich9-intel-hda,addr=0x1f.6 -device hda-output,audiodev=ears
            -audiodev "wav,id=ears,path=$OUT/$name.wav,out.frequency=48000,timer-period=1000")
    elif [[ "$name" = driver-vm-@(pci|lend|cards|attack|refused|restart-pci|wifi-lent)-* ]]; then
        # The same network behind a card on PCI, which can reset itself, or with `-link` is reset through its port.
        # (QEMU's e1000e has no reset of its own either, but its MSI fails Linux's test on plain QEMU too.)
        local card=igb
        [[ "$name" = *-@(link|reset)-* ]] && card+=,x-pcie-flr-init=off
        # No guest has a driver for this one.
        [[ "$name" = *-unknown-* ]] && card=e1000
        local web="guestfwd=tcp:10.0.2.100" answer="cmd:python3 -I tests/http_answer.py" bus=wired
        # QEMU 8.2's AMD unit looks for a device behind a port under the wrong number (docs/adr/0062).
        [[ "$name" = *-iommu-amd ]] && bus=pcie.0,addr=0x10
        # No port above it that could reset it.
        [[ "$name" = *-@(reset|unknown)-* ]] && bus=pcie.0,addr=0x10
        devices=(-device pcie-root-port,id=wired,chassis=1
            -netdev "user,id=net0,restrict=on,$web:80-$answer,$web:443-$answer p256,$web:444-$answer rsa"
            -device "$card,netdev=net0,bus=$bus,multifunction=on")
        # A second card, which the first can reach, on a network of its own.
        [[ "$name" = *-two-* ]] && devices+=(-netdev user,id=net1,restrict=on -device "igb,netdev=net1,bus=wired,addr=0.1")
        # A device with a driver of Toren's own that the card can reach.
        [[ "$name" = driver-vm-@(refused|lend-beside)-iommu-intel ]] && devices+=(-device qemu-xhci,bus=wired,addr=0.1)
    elif [[ "$name" = network-time ]]; then
        # tests/net_time.py is the network behind the adapter.
        rm -f "$OUT/$name.net" "$OUT/$name.qemu"
        devices=(-device qemu-xhci,id=xhci -device usb-net,id=adapter,netdev=net0,bus=xhci.0
            -netdev "dgram,id=net0,local.type=unix,local.path=$OUT/$name.qemu,remote.type=unix,remote.path=$OUT/$name.net")
    elif [[ "$name" = usb-log-save ]]; then
        # The sticks that tests/log_save.py plugs in, and an SATA and an NVMe disk with a TOREN-LOGS
        # partition each, which nothing may touch. BIOS: OVMF keeps its variables (NvVars) in a file
        # on the first FAT partition it finds.
        local fat="$OUT/$name-fat.raw" image drive
        rm -f "$fat"
        truncate -s 64M "$fat" || return 1
        mformat -i "$fat" -T 131072 -h 64 -s 32 -F -v TOREN-LOGS :: || return 1
        devices=(-device qemu-xhci,id=xhci,p2=8,p3=8 -device usb-kbd,bus=xhci.0,port=1)
        for image in other logs logs2 twice slow sata nvme; do
            drive="$OUT/$name-$image.raw"
            rm -f "$drive"
            python3 -I tests/gpt_disk.py stick "$drive" "$fat" || return 1
            [ "$image" = other ] && { sgdisk -c 2:PICTURES "$drive" >/dev/null || return 1; }
            [ "$image" = twice ] && { sgdisk -c 1:TOREN-LOGS "$drive" >/dev/null || return 1; }
            devices+=(-drive "if=none,id=$image,format=raw,file=$drive$([ "$image" = slow ] && echo ,throttling.bps-write=4000)")
        done
        rm -f "$fat"
        (cd "$OUT" && sha256sum "$name"-{other,logs2,twice,sata,nvme}.raw > "$name.sha256") || return 1
        devices+=(-device ide-hd,drive=sata,bus=ide.1 -device nvme,serial=1,drive=nvme -boot d)
    elif [[ "$name" = pci-ecam ]]; then
        devices=(-device pcie-root-port,id=pci-test-port -device qemu-xhci,bus=pci-test-port)
    elif [[ "$name" = pci-mcfg-in-ram ]]; then
        # An MCFG whose one segment (buses 0-255) lies at 256 MiB, in the middle of the RAM: the
        # kernel must refuse it without touching it, and say so.
        printf '\0\0\0\0\0\0\0\0\0\0\0\x10\0\0\0\0\0\0\0\xff\0\0\0\0' > "$OUT/$name.mcfg" || return 1
        devices=(-acpitable "sig=MCFG,rev=1,oem_id=TOREN,oem_table_id=TEST,data=$OUT/$name.mcfg")
    elif [[ "$name" = pci-device-legacy* ]]; then
        devices=(-device pcie-root-port,id=pci-test-port
            -device pcie-pci-bridge,bus=pci-test-port,id=legacy-pci
            -device nec-usb-xhci,bus=legacy-pci,msi=on)
    elif [[ "$name" = pci-device* ]]; then
        # Older QEMU exposes the MSI option on the NEC model only.
        devices=(-device pcie-root-port,id=pci-test-port
            -device nec-usb-xhci,bus=pci-test-port,msi=on
            -device e1000e,romfile= -device pcie-root-port,id=pci-timeout-port,chassis=2
            -device qemu-xhci,bus=pci-timeout-port
            -device pcie-root-port,id=pci-storm-port,chassis=3
            -device nec-usb-xhci,bus=pci-storm-port,msi=on)
    fi
    if [[ "$name" = xhci-driver* ]]; then
        devices=(-device pcie-root-port,id=xhci-port
            -device nec-usb-xhci,bus=xhci-port,id=xhci,msi=on,p2=4,p3=2)
        if [[ "$name" = xhci-driver || "$name" = xhci-driver-wrap ]]; then
            local usb_disk="$OUT/$name-usb.raw"
            rm -f "$usb_disk"
            truncate -s 1M "$usb_disk" || return 1
            devices+=(-device usb-kbd,bus=xhci.0,port=1 -device usb-mouse,bus=xhci.0,port=3
                -drive "if=none,id=usb-test-disk,format=raw,file=$usb_disk"
                -device usb-storage,bus=xhci.0,port=2,drive=usb-test-disk)
        fi
    fi
    if [[ "$name" = hwtest-* ]]; then
        # The hardware test saves its log on a USB stick (DOS-235): GPT, partition 2 is
        # TOREN-LOGS, as on the stick image (`make img-hwtest`).
        local stick="$OUT/$name-stick.raw" logs="$OUT/$name-logs.raw"
        rm -f "$stick" "$logs"
        truncate -s 64M "$logs" || return 1
        mformat -i "$logs" -T 131072 -h 64 -s 32 -F -v TOREN-LOGS :: || return 1
        python3 -I tests/gpt_disk.py stick "$stick" "$logs" || return 1
        rm -f "$logs"
        devices=(-device qemu-xhci,id=xhci
            -drive "if=none,id=stick,format=raw,file=$stick"
            -device usb-storage,bus=xhci.0,drive=stick)
    fi
    if [[ "$name" = hwtest-skipped-acpi ]]; then
        # 60 more SSDTs (one no-op each): past the kernel's limits for tables (64) and for AML
        # tables (48). It must say so, not just use fewer (docs/HARDWARE_PORTABILITY.md).
        local aml="$OUT/$name.aml" i
        printf '\xa3' > "$aml" || return 1
        for i in {1..60}; do
            devices+=(-acpitable "sig=SSDT,rev=2,oem_id=TOREN,oem_table_id=T$i,data=$aml")
        done
    fi
    if [[ "$name" = virtio-blk-driver ]]; then
        # Modern-only virtio-blk on its own PCIe port, backed by a scratch
        # image whose sector 0 holds the marker the driver checks.
        local blk_disk="$OUT/$name-disk.raw"
        rm -f "$blk_disk"
        truncate -s 1M "$blk_disk" || return 1
        printf 'TOREN-VIRTIO-BLK-TEST' | dd of="$blk_disk" conv=notrunc status=none || return 1
        devices=(-device pcie-root-port,id=virtio-port
            -drive "if=none,id=virtio-test-disk,format=raw,file=$blk_disk"
            -device virtio-blk-pci,bus=virtio-port,drive=virtio-test-disk,disable-legacy=on,disable-modern=off)
    fi
    if [[ "$name" = ahci-driver ]]; then
        # Two disks on q35's own AHCI controller (the boot CD is ATAPI on it):
        # first a foreign one (MBR signature), which the driver must not
        # write, then the scratch disk whose sector 0 holds the test marker.
        local foreign="$OUT/$name-foreign.raw" scratch="$OUT/$name-disk.raw"
        rm -f "$foreign" "$scratch"
        truncate -s 1M "$foreign" "$scratch" || return 1
        printf '\x55\xaa' | dd of="$foreign" bs=1 seek=510 conv=notrunc status=none || return 1
        printf 'TOREN-AHCI-TEST' | dd of="$scratch" conv=notrunc status=none || return 1
        sha256sum "$foreign" > "$OUT/$name-foreign.sha256"
        devices=(-drive "if=none,id=ahci-foreign,format=raw,file=$foreign"
            -device ide-hd,bus=ide.4,drive=ahci-foreign
            -drive "if=none,id=ahci-test,format=raw,file=$scratch"
            -device ide-hd,bus=ide.5,drive=ahci-test)
    fi
    if [[ "$name" = nvme-driver ]]; then
        # One QEMU NVMe controller (MSI-X only) whose block 0 holds the test
        # marker; 1 MiB of 512-byte blocks. A second namespace, which the driver
        # must name and leave alone.
        local scratch="$OUT/$name-disk.raw" unused="$OUT/$name-unused.raw"
        rm -f "$scratch" "$unused"
        truncate -s 1M "$scratch" "$unused" || return 1
        printf 'TOREN-NVME-TEST' | dd of="$scratch" conv=notrunc status=none || return 1
        devices=(-drive "if=none,id=nvme-test,format=raw,file=$scratch"
            -device nvme,id=nvme-ctrl,serial=TOREN0001,drive=nvme-test
            -drive "if=none,id=nvme-unused,format=raw,file=$unused"
            -device nvme-ns,bus=nvme-ctrl,nsid=2,drive=nvme-unused)
    fi
    # QEMU's teaching device, which copies to any address that it is told.
    [[ "$name" = attack-* ]] && devices=(-device edu,dma_mask=0x1fffffffff)
    if [[ "$name" = sdhci-driver ]]; then
        # A memory card of 4 MiB, which counts in bytes (tests/aarch64.sh has a large one).
        local scratch="$OUT/$name-disk.raw"
        rm -f "$scratch"
        truncate -s 4M "$scratch" || return 1
        printf 'TOREN-SDHCI-TEST' | dd of="$scratch" conv=notrunc status=none || return 1
        devices=(-device sdhci-pci -drive "if=none,id=sd-test,format=raw,file=$scratch" -device sd-card,drive=sd-test)
    fi
    if [[ "$name" = @(linux-programs|linux-libraries) ]]; then
        # Programs to start from files: Toren copies them from the FAT in partition 2 to the file
        # service (which keeps files in RAM, without a partition of its own).
        local tfs_disk="$OUT/$name-disk.raw" fat="$OUT/$name-fat.raw"
        rm -f "$tfs_disk" "$fat"
        truncate -s 40M "$fat" || return 1
        mformat -i "$fat" -T 81920 -h 64 -s 32 -F :: || return 1
        mcopy -i "$fat" "$LINUX_PROGRAMS/linux-hello" ::/hello || return 1
        mcopy -i "$fat" "$LINUX_DISK"/* ::/ || return 1
        python3 -I tests/gpt_disk.py stick "$tfs_disk" "$fat" || return 1
        rm -f "$fat"
        devices=(-device pcie-root-port,id=virtio-port
            -drive "if=none,id=tfs-disk,format=raw,file=$tfs_disk"
            -device virtio-blk-pci,bus=virtio-port,drive=tfs-disk,disable-legacy=on,disable-modern=off)
    fi
    if [[ "$name" = @(linux-shell|linux-confine|linux-filter|linux-wine|linux-windows|linux-many-windows|linux-gtk|driver-vm-sound-linux-*) ]]; then
        # The files are already on the Toren partition: copying them there one by one takes minutes.
        local tfs_disk="$OUT/$name-disk.raw" pool="$OUT/$name-pool.raw" files="$LINUX_WINE"
        [[ "$name" = @(linux-shell|linux-confine|linux-filter) ]] && files="$LINUX_SHELL"
        [[ "$name" = @(linux-windows|linux-many-windows) ]] && files="$LINUX_WINDOWS"
        [[ "$name" = linux-gtk ]] && files="$LINUX_GTK"
        [[ "$name" = driver-vm-sound-linux-* ]] && files="$LINUX_SOUND"
        rm -f "$tfs_disk" "$pool"
        local blocks=32768 apps=()
        [ "$name" = linux-wine ] && blocks=81920
        [[ "$name" = @(linux-shell|linux-confine|linux-filter) ]] && apps=("TFS_LINUX_APPS=$PWD/$LINUX_APPS")
        [ "$name" = linux-windows ] && apps=("TFS_LINUX_APPS=$PWD/$LINUX_WINDOWS_APPS")
        [[ "$name" = driver-vm-sound-linux-* ]] && apps=("TFS_LINUX_APPS=$PWD/$LINUX_SOUND_APPS")
        env "${apps[@]}" TFS_LINUX_BLOCKS=$blocks TFS_LINUX_FOLDER="$PWD/$files" TFS_LINUX_POOL="$PWD/$pool" cargo test --locked --quiet \
            --release --manifest-path user/Cargo.toml -p tfs-server write_linux_test_pool -- --ignored \
            > "$OUT/$name-pool.log" 2>&1 || return 1
        python3 -I tests/gpt_disk.py sealed "$tfs_disk" "$pool" || return 1
        rm -f "$pool"
        devices+=(-device pcie-root-port,id=virtio-port
            -drive "if=none,id=tfs-disk,format=raw,file=$tfs_disk"
            -device virtio-blk-pci,bus=virtio-port,drive=tfs-disk,disable-legacy=on,disable-modern=off)
    fi
    local boot1_devices=()
    if [[ "$name" = tfs-disk-ahci* ]]; then
        # The file service on a SATA disk. `tfs-disk-ahci`: the first boot
        # formats a blank image through virtio-blk (the only disk the file
        # service may format on its own), the second must mount it through
        # AHCI. `tfs-disk-ahci-blank`: a blank SATA disk is never formatted.
        local tfs_disk="$OUT/$name-disk.raw"
        rm -f "$tfs_disk"
        truncate -s 64M "$tfs_disk" || return 1
        sha256sum "$tfs_disk" > "$OUT/$name-disk.sha256"
        boot1_devices=(-device pcie-root-port,id=virtio-port
            -drive "if=none,id=tfs-disk,format=raw,file=$tfs_disk"
            -device virtio-blk-pci,bus=virtio-port,drive=tfs-disk,disable-legacy=on,disable-modern=off)
        devices=(-drive "if=none,id=tfs-disk,format=raw,file=$tfs_disk"
            -device ide-hd,bus=ide.4,drive=tfs-disk)
    elif [[ "$name" = foreign-fs* ]]; then
        # Foreign file systems in the disk's other partitions (docs/FOREIGN_FS.md), from the
        # user/foreign-fs test images. `foreign-fs`: GPT with FAT32, ext4, NTFS, exFAT and an
        # empty Toren partition; no byte outside the Toren partition may change.
        # `foreign-fs-mbr`: MBR only, FAT16 at LBA 63 and two logical partitions (ext2,
        # exFAT); no Toren partition, so not one byte may change. `foreign-fs-mbr-nvme`: the
        # same disk on an NVMe controller (read-only driver, started after AHCI finds no disk).
        # Both boot with BIOS from the CD: OVMF writes its variables (NvVars) into the first
        # FAT file system it finds, which would change the FAT32 partition behind Toren's back.
        local tfs_disk="$OUT/$name-disk.raw"
        rm -f "$tfs_disk" "$tfs_disk.outside"
        if [[ "$name" = foreign-fs-mbr* ]]; then
            # The NVMe variant's EBR chain ends in a damaged link: same partitions, plus a warning.
            local chain=()
            [[ "$name" = foreign-fs-mbr-nvme ]] && chain=(damaged)
            python3 -I tests/gpt_disk.py foreign-mbr "$tfs_disk" user/foreign-fs/tests/images "${chain[@]}" || return 1
        else
            python3 -I tests/gpt_disk.py foreign "$tfs_disk" user/foreign-fs/tests/images || return 1
        fi
        sha256sum "$tfs_disk" > "$OUT/$name-disk.sha256"
        devices=(-device pcie-root-port,id=virtio-port
            -drive "if=none,id=tfs-disk,format=raw,file=$tfs_disk"
            -device virtio-blk-pci,bus=virtio-port,drive=tfs-disk,disable-legacy=on,disable-modern=off
            -boot order=d)
        if [[ "$name" = foreign-fs-mbr-nvme ]]; then
            devices=(-drive "if=none,id=tfs-disk,format=raw,file=$tfs_disk"
                -device nvme,serial=TOREN0002,drive=tfs-disk -boot order=d)
        fi
    elif [[ "$name" = tfs-disk-gpt* ]]; then
        # The partition layer on a disk shared with others (made by sgdisk): an
        # EFI system and a Windows partition full of data, and an empty Toren
        # partition. `tfs-disk-gpt` boots twice (format and write, then read)
        # and no byte outside the Toren partition may change.
        # `tfs-disk-gpt-backup`: the primary header is damaged, so the backup
        # is used and the disk is only read (not one byte changes). It boots
        # with BIOS: OVMF restores a damaged primary GPT from the backup
        # itself (as the UEFI specification asks), before Toren sees it.
        local tfs_disk="$OUT/$name-disk.raw"
        rm -f "$tfs_disk" "$tfs_disk.outside"
        local corrupt=()
        [[ "$name" = tfs-disk-gpt-backup ]] && corrupt=(--corrupt-primary)
        python3 -I tests/gpt_disk.py build "$tfs_disk" "${corrupt[@]}" || return 1
        sha256sum "$tfs_disk" > "$OUT/$name-disk.sha256"
        devices=(-device pcie-root-port,id=virtio-port
            -drive "if=none,id=tfs-disk,format=raw,file=$tfs_disk"
            -device virtio-blk-pci,bus=virtio-port,drive=tfs-disk,disable-legacy=on,disable-modern=off)
        # SeaBIOS would boot the disk (its protective MBR has a boot signature).
        [[ "$name" = tfs-disk-gpt-backup ]] && devices+=(-boot order=d)
    elif [[ "$name" = swap* ]]; then
        # Toren TFS and a swap partition (ADR-0039). Three programs use 600 MiB of the 512. `swap-fails`: one place in the swap
        # partition cannot be written.
        local swap_disk="$OUT/$name-disk.raw" swap_drive
        rm -f "$swap_disk"
        python3 -I tests/gpt_disk.py swap "$swap_disk" || return 1
        swap_drive="if=none,id=swap-disk,format=raw,file=$swap_disk"
        if [[ "$name" = swap-fails ]]; then
            swap_drive="if=none,id=swap-disk,format=raw,file.driver=blkdebug,file.image.driver=file,file.image.filename=$swap_disk"
            swap_drive+=",file.inject-error.0.event=none,file.inject-error.0.iotype=write,file.inject-error.0.errno=5"
            swap_drive+=",file.inject-error.0.sector=$(python3 -I tests/gpt_disk.py middle "$swap_disk" 2)"
        fi
        devices=(-device pcie-root-port,id=virtio-port -drive "$swap_drive,werror=report,rerror=report")
        if [[ "$name" = swap-nvme ]]; then
            devices+=(-device nvme,bus=virtio-port,drive=swap-disk,serial=swap)
        else
            devices+=(-device virtio-blk-pci,bus=virtio-port,drive=swap-disk,disable-legacy=on,disable-modern=off)
        fi
        # Alone it takes a third of this.
        local TIMEOUT=$((3 * TIMEOUT))
    elif [[ "$name" = tfs-unlock* || "$name" = driver-vm-wifi-@(known|plain) ]]; then
        # An encrypted pool (password `test`, recovery key 0x42, made on the host by
        # tfs-server's ignored test `write_unlock_test_pool`) in the Toren partition of a GPT
        # disk; the kernel case types the password or the recovery words into `unlock`.
        local tfs_disk="$OUT/$name-disk.raw" pool="$OUT/$name-pool.raw"
        rm -f "$tfs_disk" "$pool"
        # Not encrypted, for the one case.
        local plain=()
        [[ "$name" = driver-vm-wifi-plain ]] && plain=(TFS_UNLOCK_TEST_POOL_PLAIN=1)
        env "${plain[@]}" TFS_UNLOCK_TEST_POOL="$PWD/$pool" cargo test --locked --quiet --manifest-path user/Cargo.toml \
            -p tfs-server write_unlock_test_pool -- --ignored > "$OUT/$name-pool.log" 2>&1 || return 1
        python3 -I tests/gpt_disk.py sealed "$tfs_disk" "$pool" || return 1
        rm -f "$pool"
        devices=(-device pcie-root-port,id=virtio-port
            -drive "if=none,id=tfs-disk,format=raw,file=$tfs_disk"
            -device virtio-blk-pci,bus=virtio-port,drive=tfs-disk,disable-legacy=on,disable-modern=off)
        [ "$fw" = bios ] && devices+=(-boot order=d)
    elif [[ "$name" = unreadable-* ]]; then
        # The file service's disk, blank. The first boot writes three files, and in the second one the disk cannot read the one in the middle.
        local bad_disk="$OUT/$name-disk.raw"
        rm -f "$bad_disk"
        truncate -s 64M "$bad_disk" || return 1
        boot1_devices=(-device pcie-root-port,id=virtio-port
            -drive "if=none,id=bad-disk,format=raw,file=$bad_disk"
            -device virtio-blk-pci,bus=virtio-port,drive=bad-disk,disable-legacy=on,disable-modern=off)
    elif [[ "$name" = tfs-disk* || "$name" = poweroff-tfs ]]; then
        # The file service's disk: 64 MiB. `tfs-disk` starts blank (the server
        # formats it) and boots twice; `tfs-disk-foreign` carries an MBR boot
        # signature, so the server must leave it untouched and use RAM.
        local tfs_disk="$OUT/$name-disk.raw"
        rm -f "$tfs_disk"
        truncate -s 64M "$tfs_disk" || return 1
        if [[ "$name" = tfs-disk-foreign ]]; then
            printf '\x55\xaa' | dd of="$tfs_disk" bs=1 seek=510 conv=notrunc status=none || return 1
            sha256sum "$tfs_disk" > "$OUT/$name-disk.sha256"
        fi
        devices=(-device pcie-root-port,id=virtio-port
            -drive "if=none,id=tfs-disk,format=raw,file=$tfs_disk"
            -device virtio-blk-pci,bus=virtio-port,drive=tfs-disk,disable-legacy=on,disable-modern=off)
    fi
    if [[ "$name" = install-* || "$name" = update-refused ]]; then
        # The installer (docs/INSTALLER.md). `install-virtio`: a blank 2 GiB
        # virtio disk. The others: a SATA disk laid out like a Windows install
        # filling it; `install-ahci` erases it after the typed code (as does
        # `install-nvme`, the same disk behind an NVMe controller: writes
        # through nvme-driver in the install boot and in both later boots),
        # `install-plain` chooses a disk that is not encrypted on a virtio disk holding
        # only an old encrypted install's key area,
        # `install-cancel` types a wrong code and `install-refused` runs
        # `install` in a normal boot: neither may change one byte. `update-refused` is the
        # "Update Toren OS" boot with that Windows disk: nor may it.
        local inst_disk="$OUT/$name-disk.raw"
        rm -f "$inst_disk"
        if [[ "$name" = install-virtio || "$name" = install-plain ]]; then
            truncate -s 2G "$inst_disk" || return 1
            if [[ "$name" = install-plain ]]; then
                # Left over from an earlier encrypted install: the magic of TFS key area A
                # (block 1 of the Toren partition at 577 MiB) with no partition table. The
                # unencrypted format must clear it, or the new pool reads as encrypted.
                printf 'TFS-KEYS' | dd of="$inst_disk" bs=1 seek=$((577 * 1024 * 1024 + 4096)) conv=notrunc status=none || return 1
            fi
            devices=(-device pcie-root-port,id=virtio-port
                -drive "if=none,id=inst-disk,format=raw,file=$inst_disk"
                -device virtio-blk-pci,bus=virtio-port,drive=inst-disk,disable-legacy=on,disable-modern=off)
        else
            python3 -I tests/gpt_disk.py windows "$inst_disk" || return 1
            if [[ "$name" = install-nvme ]]; then
                devices=(-drive "if=none,id=inst-disk,format=raw,file=$inst_disk"
                    -device nvme,serial=TOREN0003,drive=inst-disk)
            else
                devices=(-drive "if=none,id=inst-disk,format=raw,file=$inst_disk"
                    -device ide-hd,bus=ide.4,drive=inst-disk)
            fi
        fi
        sha256sum "$inst_disk" > "$OUT/$name-disk.sha256"
    fi
    if [[ "$name" = ram-* ]]; then
        machine+=,memory-backend=matrix-ram
        devices+=(-object "memory-backend-ram,id=matrix-ram,size=$memory,reserve=off")
    fi
    if [[ "$name" = pci-device-dmar || "$name" = *-iommu-intel* || "$name" = *-iommu-amd ||
        ( -n "${TEST_IOMMU:-}" && "$name" != @(*-iommu-*|*-no-iommu|tfs-disk-ahci|pci-no-mcfg|pci-mcfg-in-ram) ) ]]; then
        # An IOMMU with `-dma` cannot check interrupts.
        local intremap=on
        [[ "$name" = *-iommu-intel-dma ]] && intremap=off
        if [[ "$name" = *-iommu-amd || ( "${TEST_IOMMU:-}" = amd && "$name" != @(pci-device-dmar|*-iommu-intel*) ) ]]; then
            # QEMU 10.2 lets every device through without this, and says nothing about it. 8.2 has no such option.
            local remap=''
            qemu-system-x86_64 -device amd-iommu,help 2>&1 | grep -q '^ *dma-remap=' && remap=,dma-remap=on
            devices+=(-device "amd-iommu,intremap=$intremap$remap")
        else
            devices+=(-device "intel-iommu,intremap=$intremap")
        fi
        # SeaBIOS leaves this one running. Not with a keyboard: what the test types would go there.
        [ "$name" = driver-vm-pci-two-iommu-intel ] && devices+=(-device usb-ehci,id=ehci,addr=0x11 -device usb-mouse,bus=ehci.0)
        # Virtual devices go past the IOMMU unless told not to: `-past` checks that Toren sees it.
        [[ "$name" = *-past ]] || devices+=(-global virtio-device.iommu_platform=on)
        if [ "$name" = tfs-disk-iommu-intel ]; then
            # Devices that may reach each other: behind two ports of one chip that can send
            # everything up, behind two that cannot, and behind a switch that cannot.
            local port
            for port in 0 1; do
                devices+=(-device "pcie-root-port,id=up$port,addr=0x10.$port,multifunction=on,chassis=1$port"
                    -device "pci-testdev,bus=up$port"
                    -device "pcie-root-port,id=short$port,addr=0x11.$port,multifunction=on,chassis=2$port,disable-acs=on"
                    -device "pci-testdev,bus=short$port")
            done
            devices+=(-device pcie-root-port,id=above,addr=0x12.0,chassis=30 -device x3130-upstream,id=switch,bus=above)
            for port in 0 1; do
                devices+=(-device "xio3130-downstream,id=down$port,bus=switch,addr=$port.0,chassis=4$port"
                    -device "pci-testdev,bus=down$port")
            done
            # For `hwinfo`: a sound controller in the chipset's chip, as in real computers, and a second display alone behind a port.
            devices+=(-device ich9-intel-hda,addr=0x1f.6
                -device pcie-root-port,id=second,addr=0x13.0,chassis=50 -device secondary-vga,bus=second)
        fi
    fi
    [ "$VIRTUAL_GUEST" = 1 ] && accelerator=(-accel "$VIRTUAL_GUEST_ACCEL")
    # Timer cases (DOS-057): guest time from the instruction count, not the
    # host clock. Under TCG the TSC, LAPIC timer, ACPI PM timer, HPET and PIT
    # otherwise all follow host time, so a host that deschedules the vCPU
    # thread inside a calibration sample's bracket makes the kernel
    # (correctly) reject that sample; with 4 of 7 rejected it (correctly)
    # falls back to another reference, and the case fails for a reason that
    # is not in the kernel. `shift=2` is 4 ns per instruction, `sleep=off`
    # warps over idle time instead of waiting for it.
    [[ "$name" == timer-* ]] && accelerator=(-icount shift=2,sleep=off)
    [ "$fw" = uefi ] && fwflag=(-bios "$OVMF")
    local start=$SECONDS
    rm -f "$OUT/$name.mon" "$OUT/$name.hang" "$OUT/$name.log"
    local first_boot=33
    if [[ "$name" = poweroff-tfs ]]; then
        # First boot: write /s.txt and run `shutdown`. QEMU must end through
        # ACPI S5 (QMP reason "guest-shutdown", exit code 0); the case's own
        # boot below must read the file back.
        timeout "$TIMEOUT" qemu-system-x86_64 -M "$machine" -cpu "$cpu" -m "$memory" -smp "$smp" \
            -cdrom "$iso" "${devices[@]}" -no-reboot -display none \
            -qmp "unix:$OUT/$name-boot1.qmp,server=on,wait=off" \
            -serial "file:$OUT/$name-boot1.log" \
            -device isa-debug-exit,iobase=0xf4,iosize=0x04 "${fwflag[@]}" >/dev/null 2>&1 &
        local boot1_pid=$!
        python3 -I tests/qmp_events.py "$OUT/$name-boot1.qmp" "$TIMEOUT" > "$OUT/$name-boot1.events" 2>&1
        wait "$boot1_pid"
        first_boot=$?
    fi
    if [[ "$name" = tfs-disk || "$name" = tfs-disk-ahci || "$name" = tfs-disk-gpt || "$name" = unreadable-* ]]; then
        # First boot: format the blank disk and write /a.txt. The case's own
        # boot below is the second one, which must read the file back.
        [[ ${#boot1_devices[@]} -eq 0 ]] && boot1_devices=("${devices[@]}")
        timeout "$TIMEOUT" qemu-system-x86_64 -M "$machine" -cpu "$cpu" -m "$memory" -smp "$smp" \
            -cdrom "$iso" "${boot1_devices[@]}" -no-reboot -display none \
            -serial "file:$OUT/$name-boot1.log" \
            -device isa-debug-exit,iobase=0xf4,iosize=0x04 "${fwflag[@]}" >/dev/null 2>&1
        first_boot=$?
    fi
    if [[ "$name" = unreadable-* ]]; then
        local bad_sectors bad_sector bad_drive bad_number=0
        # The file's text is there more than once: where it was written first, and where its tree ended up.
        bad_sectors=$(python3 -I tests/gpt_disk.py find "$OUT/$name-disk.raw" "the one in the middle") || return 1
        bad_drive="if=none,id=bad-disk,format=raw,rerror=report,file.driver=blkdebug,file.image.driver=file"
        bad_drive+=",file.image.filename=$OUT/$name-disk.raw"
        for bad_sector in $bad_sectors; do
            bad_drive+=",file.inject-error.$bad_number.event=none,file.inject-error.$bad_number.iotype=read"
            bad_drive+=",file.inject-error.$bad_number.errno=5,file.inject-error.$bad_number.sector=$bad_sector"
            bad_number=$((bad_number + 1))
        done
        devices=(-drive "$bad_drive")
        case "$name" in
            *-virtio) devices+=(-device pcie-root-port,id=virtio-port
                -device virtio-blk-pci,bus=virtio-port,drive=bad-disk,disable-legacy=on,disable-modern=off) ;;
            *-ahci) devices+=(-device ide-hd,bus=ide.4,drive=bad-disk) ;;
            *-nvme) devices+=(-device nvme,serial=TOREN0003,drive=bad-disk -boot order=d) ;;
        esac
    fi
    # `ap-alloc-fail` has given sporadic triple faults in CI before the kernel
    # printed anything (DOS-035): also log every interrupt and exception
    # (`int`), so the end of the QEMU log shows the exception chain before the
    # triple fault. Only here, and only until the kernel has written its first line: every interrupt is a page
    # of text, which made the self-tests after it take twice as long (DOS-312).
    local qmp=()
    [[ "$name" = reboot* ]] && qmp=(-qmp "unix:$OUT/$name.qmp,server=on,wait=off")
    # The last one counts.
    [[ "$name" = driver-vm-wifi-@(known|plain) ]] && qmp=(-action reboot=reset)
    # QEMU's own network card would start the guest at once. These need one that starts when somebody asks for Wi-Fi.
    [[ "$name" = driver-vm-wifi?(-known|-plain) ]] && qmp+=(-nic none)
    # Most computers have no COM1 (DOS-295). The exit code is then all that such a case can tell.
    local serial="file:$OUT/$name.log"
    [[ "$name" = no-serial-* ]] && serial=none && : > "$OUT/$name.log"
    local dflags=cpu_reset,guest_errors
    [ "$name" = ap-alloc-fail ] && dflags=$dflags,int
    timeout "$TIMEOUT" qemu-system-x86_64 -M "$machine" "${accelerator[@]}" -cpu "$cpu" -m "$memory" -smp "$smp" \
        -cdrom "$iso" "${devices[@]}" -no-reboot -display none -monitor "unix:$OUT/$name.mon,server,nowait" \
        -serial "$serial" "${qmp[@]}" \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 "${fwflag[@]}" \
        -d "$dflags" -D "$OUT/$name.qemu.log" >/dev/null 2>"$OUT/$name.stderr" &
    local qpid=$!
    if [ "$name" = ap-alloc-fail ]; then
        (
            until grep -aqs '^TEST: ' "$OUT/$name.log"; do
                kill -0 "$qpid" 2>/dev/null || exit
                sleep 0.2
            done
            python3 -I tests/qemu_log.py "$OUT/$name.mon" cpu_reset,guest_errors
        ) &
    fi
    # Shortly before the timeout: where is each core? (DOS-035)
    (
        sleep $((TIMEOUT - 30))
        if kill -0 "$qpid" 2>/dev/null; then
            python3 -I tests/qemu_hang.py "$OUT/$name.mon" "$OUT/$name.log" "$elf" > "$OUT/$name.hang" 2>&1
        fi
    ) &
    local wpid=$!
    # The scripts that type get as long as QEMU, so that one that hangs fails its case and not the whole run.
    local input_pid="" events_pid=""
    if [[ "$name" = reboot* ]]; then
        python3 -I tests/qmp_events.py "$OUT/$name.qmp" "$TIMEOUT" > "$OUT/$name.events" 2>&1 &
        events_pid=$!
    fi
    if [[ "$name" = xhci-driver || "$name" = usb-keyboard-boot || "$name" = usb-keyboard-shell ||
        "$name" = @(usb-hub-shell|usb-hardware-log) ]]; then
        timeout "$TIMEOUT" python3 -I tests/xhci_input.py "$OUT/$name.mon" "$OUT/$name.log" "$name" >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = usb-stall-shell ]]; then
        timeout "$TIMEOUT" python3 -I tests/usb_stall_keyboard.py "$OUT/$name.usb" "$OUT/$name.mon" "$OUT/$name.log" >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = linux-programs ]]; then
        timeout "$TIMEOUT" python3 -I tests/linux_programs.py "$OUT/$name.mon" "$OUT/$name.log" "$LINUX_PROGRAMS" "$LINUX_DISK" >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = @(linux-libraries|linux-typing) ]]; then
        timeout "$TIMEOUT" python3 -I tests/linux_programs.py "$OUT/$name.mon" "$OUT/$name.log" "$LINUX_PROGRAMS" "$LINUX_DISK" "${name#linux-}" >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = linux-shell ]]; then
        timeout "$TIMEOUT" python3 -I tests/linux_programs.py "$OUT/$name.mon" "$OUT/$name.log" "$LINUX_SHELL" "$LINUX_SHELL" shell >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = @(linux-confine|linux-filter) ]]; then
        timeout "$TIMEOUT" python3 -I tests/linux_programs.py "$OUT/$name.mon" "$OUT/$name.log" "$LINUX_SHELL" "$LINUX_SHELL" "${name#linux-}" >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = linux-wine ]]; then
        timeout "$TIMEOUT" python3 -I tests/linux_programs.py "$OUT/$name.mon" "$OUT/$name.log" "$LINUX_WINE" "$LINUX_WINE" wine >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = @(linux-windows|linux-many-windows|linux-gtk) ]]; then
        timeout "$TIMEOUT" python3 -I tests/linux_windows.py "$OUT/$name.mon" "$OUT/$name.log" "${name#linux-}" >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = memory-full ]]; then
        timeout "$TIMEOUT" python3 -I tests/memory_full.py "$OUT/$name.mon" "$OUT/$name.log" >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = @(usb-net|driver-vm-usb|driver-vm-pci-*) ]]; then
        timeout "$TIMEOUT" python3 -I tests/usb_net.py "$OUT/$name.mon" "$OUT/$name.log" "$name" >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = driver-vm-restart* ]]; then
        timeout "$TIMEOUT" python3 -I tests/driver_vm_restart.py "$OUT/$name.mon" "$OUT/$name.log" "$name" >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = driver-vm-attack-* ]]; then
        # QEMU 8.2's AMD unit stops accesses but never reports one.
        local unit="${name##*-}"
        [[ "$name" = *-no-iommu ]] && unit=none
        [ "$unit" = amd ] && ! qemu-system-x86_64 -device amd-iommu,help 2>&1 | grep -q '^ *dma-remap=' && unit=amd-silent
        local card=()
        [[ "$name" = *-sound-* ]] && card=(sound)
        timeout "$TIMEOUT" python3 -I tests/driver_vm_attack.py "$OUT/$name.mon" "$OUT/$name.log" "$unit" "${card[@]}" >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = driver-vm-sound-* ]]; then
        timeout "$TIMEOUT" python3 -I tests/driver_vm_sound.py "$OUT/$name.mon" "$OUT/$name.log" $(grep -oE 'play|linux' <<< "$name") >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = network-time ]]; then
        timeout "$TIMEOUT" python3 -I tests/net_time.py "$OUT/$name.mon" "$OUT/$name.log" "$OUT/$name.net" "$OUT/$name.qemu" >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = usb-log-save ]]; then
        python3 -I tests/log_save.py "$OUT/$name.mon" "$OUT/$name.log" >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = driver-vm-wifi* ]]; then
        local known=()
        [[ "$name" = driver-vm-wifi-known ]] && known=("$OUT/$name-disk.raw")
        [[ "$name" = driver-vm-wifi-plain ]] && known=("$OUT/$name-disk.raw" plain)
        [[ "$name" = driver-vm-wifi-lent-* ]] && known=(lent)
        timeout "$TIMEOUT" python3 -I tests/driver_vm_wifi.py "$OUT/$name.mon" "$OUT/$name.log" "${known[@]}" >"$OUT/$name.input" 2>&1 &
        input_pid=$!
    fi
    if [[ "$name" = hwtest-* ]]; then
        # The hardware test ends in the shell, not by leaving QEMU: stop it once it has said
        # whether the log was saved. The checks below judge the run.
        while kill -0 "$qpid" 2>/dev/null; do
            if grep -aqE 'Log (not )?saved: .*[.)]' "$OUT/$name.log" 2>/dev/null; then
                kill "$qpid" 2>/dev/null
                break
            fi
            sleep 1
        done
    fi
    wait "$qpid"
    local rc=$?
    # QEMU ends with 0 when it is told to stop.
    [[ "$name" = hwtest-* && "$rc" = 0 ]] && rc=33
    local input_rc=0
    if [[ -n "$input_pid" ]]; then
        wait "$input_pid" || input_rc=$?
    fi
    # These end when their input script has judged the run and stopped QEMU.
    [[ "$name" = @(linux-programs|linux-libraries|linux-typing|linux-shell|linux-confine|linux-filter|linux-wine|linux-windows|linux-many-windows|linux-gtk|memory-full|usb-net|network-time|usb-log-save|driver-vm-usb|driver-vm-restart*|driver-vm-pci-*|driver-vm-attack-*|driver-vm-sound-*|driver-vm-wifi*) && "$rc" = 0 && "$input_rc" = 0 ]] && rc=33
    # A file service that refuses the memory only makes everything slower, which no other check sees.
    if [[ "$name" = linux-* && "$rc" = 33 ]] && grep -qa "linux: large writes take the slow way" "$log"; then
        echo "$name: large writes did not go through shared memory"
        rc=35
    fi
    [[ -n "$events_pid" ]] && wait "$events_pid"
    kill "$wpid" 2>/dev/null
    wait "$wpid" 2>/dev/null
    # The exit codes of QEMU itself, for `run_case`'s retry (DOS-192/194).
    echo "$rc $first_boot" > "$OUT/$name.rc"
    local secs=$((SECONDS - start)) verdict
    case $rc in
        33) verdict=OK ;;
        35) verdict="FAIL" ;;
        124) verdict="TIMEOUT (${TIMEOUT} s)" ;;
        *) verdict="FAIL (QEMU code $rc)" ;;
    esac
    if [[ "$name" = xhci-driver && "$verdict" = OK ]] &&
        # A USB 2 device is reset when the one before it has been set up, never two together (DOS-378).
        ! awk '/^xhci-driver: root port [0-9]+ USB 2 reset complete/ { if (waits && waits != $4) bad = 1; waits = $4; resets++ }
               /^xhci-driver: root port [0-9]+ connected usb_major=2/ { if ($4 == waits) waits = 0 }
               END { exit bad || resets < 2 }' "$OUT/$name.log"; then
        verdict="FAIL (two USB 2 devices at address 0 together)"
    fi
    if [[ "$name" = xhci-driver && "$verdict" = OK ]]; then
        if [[ "$input_rc" != 0 ]] ||
            ! grep -aqE 'root port 3 DCI=3 reports received=(1[6-9]|[2-9][0-9]|[1-9][0-9]{2,}) input=true' "$OUT/$name.log" ||
            ! grep -aqE 'root port 5 DCI=3 reports received=[1-9][0-9]* input=true' "$OUT/$name.log"; then
            verdict="FAIL (HID reports or transfer ring wrap missing)"
        fi
    fi
    if [[ "$name" = hwtest-* && "$verdict" = OK ]]; then
        # The test passed, and the log it wrote is in the stick's TOREN-LOGS partition, whole
        # and in a file system fsck finds clean, with nothing outside the partition changed.
        local logs="$OUT/$name-logs.raw" saved="$OUT/$name-saved.txt"
        rm -f "$saved"
        if ! grep -aqF 'TEST: hwtest result pass' "$OUT/$name.log"; then
            verdict="FAIL (the hardware test did not pass)"
        elif ! grep -aqF 'Log saved: TOREN-LOGS' "$OUT/$name.log"; then
            verdict="FAIL (the log was not saved)"
        elif ! python3 -I tests/gpt_disk.py extract "$OUT/$name-stick.raw" 2 "$logs" ||
            ! fsck.fat -n "$logs" > "$OUT/$name-fsck.log" 2>&1 ||
            ! mcopy -n -i "$logs" '::/*.txt' "$saved" ||
            ! grep -aqF 'TEST: hwtest result pass' "$saved"; then
            verdict="FAIL (the saved log is not whole on the stick)"
        elif ! python3 -I tests/gpt_disk.py outside "$OUT/$name-stick.raw" 2; then
            verdict="FAIL (the stick changed outside TOREN-LOGS)"
        elif [[ "$name" = hwtest-usb-log ]] && ! grep -aqF 'TEST: hwtest skipped=0' "$saved"; then
            verdict="FAIL (hardware data skipped on a plain machine)"
        elif [[ "$name" = hwtest-skipped-acpi ]] && {
            ! grep -aqE '^Skipped: ACPI table names: 64 of [0-9]+ used \(limit 64\)' "$OUT/$name.log" ||
                ! grep -aqE '^Skipped: ACPI AML tables: 48 of [0-9]+ used \(limit 48\)' "$OUT/$name.log" ||
                ! grep -aqE 'Warning.*ACPI AML tables: 48 of [0-9]+ used' "$saved" ||
                ! grep -aqE 'TEST: hwtest skipped=[1-9]' "$saved"
        }; then
            verdict="FAIL (skipped ACPI tables not reported in the boot log, hwinfo and the summary)"
        fi
    fi
    if [[ "$name" = virtio-blk-driver && "$verdict" = OK ]]; then
        # The writes must have reached the image file: sectors 1..=4 and the
        # last sector hold the driver's pattern, sector 0 keeps the marker.
        if ! grep -aqF 'virtio-blk: write and read back OK' "$OUT/$name.log" ||
            ! grep -aqF 'virtio-blk: out-of-range requests refused' "$OUT/$name.log" ||
            ! grep -aqF 'was reset and can be used again' "$OUT/$name.log" ||
            ! grep -aqE 'virtio-blk: interrupts=([1-9][0-9]*) requests=\1([^0-9]|$)' "$OUT/$name.log" ||
            ! grep -aqF 'msix_off=true' "$OUT/$name.log" ||
            ! python3 -I -c '
import sys
data = open(sys.argv[1], "rb").read()
def pattern(sector):
    return bytes((((sector & 0xff) * 31) ^ i ^ 0x5a) & 0xff for i in range(512))
last = len(data) // 512 - 1
ok = data.startswith(b"TOREN-VIRTIO-BLK-TEST") and all(
    data[s * 512:(s + 1) * 512] == pattern(s) for s in (1, 2, 3, 4, last))
sys.exit(0 if ok else 1)
' "$OUT/$name-disk.raw"; then
            verdict="FAIL (virtio-blk writes, queue interrupts or MSI-X retirement missing)"
        fi
    fi
    if [[ "$name" = ahci-driver && "$verdict" = OK ]]; then
        # The writes reached the scratch image; the foreign disk is unchanged.
        if ! grep -aqF 'ahci: write, read back and flush OK' "$OUT/$name.log" ||
            ! grep -aqF 'ahci: out-of-range requests refused' "$OUT/$name.log" ||
            ! grep -aqE 'ahci: interrupts=([1-9][0-9]*) requests=\1([^0-9]|$)' "$OUT/$name.log" ||
            ! grep -aqE 'ahci: port [0-9]+: disk model="QEMU HARDDISK" .* size=1 MiB' "$OUT/$name.log" ||
            ! grep -aqF 'no test marker; not touched' "$OUT/$name.log" ||
            ! sha256sum --status -c "$OUT/$name-foreign.sha256" ||
            ! python3 -I -c '
import sys
data = open(sys.argv[1], "rb").read()
def pattern(sector):
    return bytes((((sector & 0xff) * 31) ^ i ^ 0x5a) & 0xff for i in range(512))
last = len(data) // 512 - 1
ok = data.startswith(b"TOREN-AHCI-TEST") and all(
    data[s * 512:(s + 1) * 512] == pattern(s) for s in (1, 2, 3, 4, last))
sys.exit(0 if ok else 1)
' "$OUT/$name-disk.raw"; then
            verdict="FAIL (AHCI writes, interrupts, or the foreign disk)"
        fi
    fi
    # QEMU has ended the recording.
    if [[ "$name" = driver-vm-sound-* && "$verdict" = OK ]] &&
        ! python3 -I tools/driver-vm/sound-tone.py listen "$OUT/$name.wav" 5 >>"$OUT/$name.input" 2>&1; then
        verdict="FAIL (the recording does not have the tone)"
    fi
    if [[ "$name" = driver-vm-lend-* && "$name" != *-sound-* && "$verdict" = OK ]]; then
        # Before and after each of the last two guests, or of all four, no reset reached the card. In the others one did.
        local last='round=3 .* only_stopped=0'
        [ "$name" = driver-vm-lend-link-iommu-intel ] && last='round=5 .* only_stopped=4'
        [ "$name" = driver-vm-lend-reset-iommu-intel ] && last='round=3 .* only_stopped=8'
        [ "$name" = driver-vm-lend-link-no-iommu ] && last='round=5 .* only_stopped=4'
        # What the user is told about it.
        local missing=''
        [[ "$name" = *-no-iommu ]] && missing='no IOMMU is on'
        [[ "$name" = *-iommu-intel-dma ]] && missing='the IOMMU does not check interrupts'
        [[ "$name" = *-beside-* ]] && missing='it can reach a device in use'
        if ! grep -aqE "^Driver VM: gets the network card 0000:[0-9a-f:.]+${missing:+, less protected: $missing}([^0-9a-f,]|\$)" "$OUT/$name.log"; then
            verdict="FAIL (the log does not say how the network card is protected)"
        fi
        if ! grep -aqE "^TEST: driver_vm_lend $last([^0-9]|\$)" "$OUT/$name.log"; then
            verdict="FAIL (the network card was reset in another way than expected)"
        fi
    fi
    if [[ "$name" = driver-vm-refused-* && "$verdict" = OK ]]; then
        local why='Some((NoIommu, None))'
        # No card was a candidate.
        [[ "$name" = driver-vm-refused-@(list|unknown)-no-iommu ]] && why=None
        [ "$name" = driver-vm-refused-iommu-intel-dma ] && why='Some((InterruptsUnchecked, None))'
        [ "$name" = driver-vm-refused-iommu-intel ] && why='Some((Neighbour, Some((0, 1, 0, 1))))'
        if ! grep -aqF "TEST: driver_vm_refused none=true why=$why" "$OUT/$name.log" ||
            { [ "$name" = driver-vm-refused-iommu-intel ] &&
                ! grep -aqF 'TEST: driver_vm_refused other_way=true back=true usb=true' "$OUT/$name.log"; }; then
            verdict="FAIL (the network card was not refused, or for another reason)"
        fi
        if [ "$name" = driver-vm-refused-list-no-iommu ] && ! grep -aqF 'PCI: driver-packages is missing or damaged, so no driver can be fetched' "$OUT/$name.log"; then
            verdict="FAIL (nothing about the damaged list of packages)"
        fi
        if [ "$name" = driver-vm-refused-list-no-iommu ] && ! grep -aqF 'PCI: driver-list is missing or damaged, so no virtual machine gets a card' "$OUT/$name.log"; then
            verdict="FAIL (the log does not say that the list is damaged)"
        fi
    fi
    if [ "$name" = driver-vm-pci-two-iommu-intel ] && [ "$verdict" = OK ] &&
        ! sed 's/\r$//' "$OUT/$name.log" | awk '
            /^USB: 0000:00:11\.0 EHCI taken from the firmware in [0-9]+ ms, owned=(true|false) forced=false running=true$/ { taken = 1 }
            /^IOMMU: 1 of 1 unit\(s\) on/ { in_time = taken }
            /^IOMMU: stopped 0000:00:11\.0 / { stopped = 1 }
            END { exit !in_time || stopped }'; then
        verdict="FAIL (the USB 2 controller was not taken from the firmware before the IOMMU was on)"
    fi
    if [[ "$name" = attack-* && "$verdict" = OK ]]; then
        # The same attack does its harm without an IOMMU: so the test would see it.
        local held=open interrupts=open
        [[ "$name" = attack-iommu-@(intel|intel-dma|amd) ]] && held=protected
        [[ "$name" = attack-iommu-@(intel|amd) ]] && interrupts=checked
        # QEMU 8.2's AMD unit stops accesses but never reports one.
        local reports=no
        [[ "$name" = attack-iommu-intel?(-dma) ]] && reports=yes
        if ! grep -aqE "^TEST: iommu_attack pass $held" "$OUT/$name.log" ||
            ! grep -aqF "TEST: iommu_attack interrupts are $interrupts" "$OUT/$name.log" ||
            { [ "$interrupts" = checked ] && [ "$reports" = yes ] &&
                ! grep -aqE '^IOMMU: stopped [0-9a-f:.]+ from sending an interrupt \(reason ' "$OUT/$name.log"; } ||
            # One write to memory that the device never had, and one to what it had before it was detached.
            { [ "$reports" = yes ] &&
                [ "$(grep -acE '^IOMMU: stopped 0000:[0-9a-f]{2}:[0-9a-f]{2}\.0 from writing to 0x[0-9a-f]+000 \(reason ' "$OUT/$name.log")" -lt 2 ]; }; then
            verdict="FAIL (the device was not held: expected $held)"
        elif [ "$reports" = yes ] && [ "$(grep -ac '^IOMMU: .* went on, and no driver has it, so it was turned off' "$OUT/$name.log")" != 1 ]; then
            verdict="FAIL (a device without a driver that goes on is to be turned off, and that said once)"
        fi
    fi
    if [[ "$name" = sdhci-driver && "$verdict" = OK ]]; then
        # The writes reached the image, and retirement stopped the card's clock.
        if ! grep -aqF 'sdhci: write, read back and flush OK' "$OUT/$name.log" ||
            ! grep -aqF 'sdhci: out-of-range requests refused' "$OUT/$name.log" ||
            ! grep -aqE 'sdhci: disk model="SD card QEMU!" .* size=4 MiB' "$OUT/$name.log" ||
            [ "$(grep -acF 'halted=true' "$OUT/$name.log")" != 2 ] ||
            ! python3 -I -c '
import sys
data = open(sys.argv[1], "rb").read()
def pattern(sector):
    return bytes((((sector & 0xff) * 31) ^ i ^ 0x5a) & 0xff for i in range(512))
last = len(data) // 512 - 1
written = [1, 2, 3, 4, last] + list(range(8, 136))
ok = data.startswith(b"TOREN-SDHCI-TEST") and all(
    data[s * 512:(s + 1) * 512] == (pattern(s) if s in written else bytes(512)) for s in range(1, last + 1))
sys.exit(0 if ok else 1)
' "$OUT/$name-disk.raw"; then
            verdict="FAIL (SD card writes or retirement)"
        fi
    fi
    if [[ "$name" = nvme-driver && "$verdict" = OK ]]; then
        # The writes reached the image (blocks 1..=4, the 64 KiB PRP-list run
        # 8..=135, the last block); retirement disabled the controller and
        # masked MSI-X.
        if ! grep -aqF 'nvme: write, read back and flush OK' "$OUT/$name.log" ||
            ! grep -aqF 'nvme: 64 KiB transfer through a PRP list OK' "$OUT/$name.log" ||
            ! grep -aqF 'nvme: out-of-range requests refused' "$OUT/$name.log" ||
            ! grep -aqF 'nvme: read-only refuses writes' "$OUT/$name.log" ||
            ! grep -aqE 'nvme: interrupts=([1-9][0-9]*) requests=\1([^0-9]|$)' "$OUT/$name.log" ||
            ! grep -aq 'nvme: 448 KiB transfer as 4 commands at once OK' "$OUT/$name.log" ||
            ! grep -aqE 'nvme: disk model="QEMU NVMe Ctrl" serial="TOREN0001" .* size=1 MiB' "$OUT/$name.log" ||
            ! grep -aqF 'msix_off=true halted=true' "$OUT/$name.log" ||
            ! grep -aqF 'was reset and can be used again' "$OUT/$name.log" ||
            ! grep -aqF 'nvme: WARNING only namespace 1 is used; 1 more not used: [2]' "$OUT/$name.log" ||
            ! cmp -s -n 1048576 "$OUT/$name-unused.raw" /dev/zero ||
            ! python3 -I -c '
import sys
data = open(sys.argv[1], "rb").read()
def pattern(sector):
    return bytes((((sector & 0xff) * 31) ^ i ^ 0x5a) & 0xff for i in range(512))
last = len(data) // 512 - 1
ok = data.startswith(b"TOREN-NVME-TEST") and all(
    data[s * 512:(s + 1) * 512] == pattern(s) for s in [1, 2, 3, 4, last] + list(range(8, 136)) + list(range(512, 1408)))
sys.exit(0 if ok else 1)
' "$OUT/$name-disk.raw"; then
            verdict="FAIL (NVMe writes, interrupts or retirement)"
        fi
    fi
    if [[ "$name" = reboot* ]]; then
        # `reboot` must restart through the ACPI reset register (q35: 0xCF9),
        # never fall through to the later methods. -no-reboot turns the reset
        # into QEMU's exit (code 0).
        if [[ $rc = 0 ]] &&
            grep -aqE '^TEST: reboot requested' "$OUT/$name.log" &&
            grep -aqF 'Files: saved, file service stopped' "$OUT/$name.log" &&
            grep -aqF 'Restart: ACPI reset register' "$OUT/$name.log" &&
            ! grep -aqF 'Restart: keyboard controller' "$OUT/$name.log" &&
            grep -aqE '"event": "SHUTDOWN".*"reason": "guest-reset"' "$OUT/$name.events"; then
            verdict=OK
        else
            verdict="FAIL (no restart through the ACPI reset register; QEMU code $rc)"
        fi
    fi
    if [[ "$name" = poweroff-tfs && "$verdict" = OK ]]; then
        local boot1="$OUT/$name-boot1.log"
        if [[ "$first_boot" != 0 ]] ||
            ! grep -aqE '^TEST: poweroff phase=write pass' "$boot1" ||
            ! grep -aqF 'Files: saved, file service stopped' "$boot1" ||
            ! grep -aqF 'Power off: ACPI S5' "$boot1" ||
            grep -aqF 'Power off failed' "$boot1" ||
            ! grep -aqE '"event": "SHUTDOWN".*"reason": "guest-shutdown"' "$OUT/$name-boot1.events" ||
            ! grep -aqF 'tfs-server: mounted TFS volume '"'"'home'"'"' from disk' "$OUT/$name.log" ||
            grep -aqF 'formatting' "$OUT/$name.log" ||
            ! grep -aqE '^TEST: poweroff phase=read pass' "$OUT/$name.log"; then
            verdict="FAIL (shutdown did not power off through ACPI S5 or lost the last write; first boot code $first_boot)"
        fi
    fi
    if [[ "$name" = tfs-disk-ahci && "$verdict" = OK ]]; then
        local boot1="$OUT/$name-boot1.log"
        # Without the disk the first boot keeps its files in RAM, and its own test still passes.
        if ! grep -aqF 'tfs-server: TFS volume '"'"'home'"'"' created on disk' "$boot1"; then
            verdict="FAIL (the first boot did not format the virtio disk; its code $first_boot)"
        elif [[ "$first_boot" != 33 ]] ||
            ! grep -aqE '^TEST: tfs_disk phase=write pass' "$boot1" ||
            ! grep -aqF 'Disk: AHCI' "$OUT/$name.log" ||
            ! grep -aqF 'ahci: partition table: locked, written only from the install boot' "$OUT/$name.log" ||
            grep -aqF 'refused: the partition table areas' "$boot1" "$OUT/$name.log" ||
            ! grep -aqF 'tfs-server: mounted TFS volume '"'"'home'"'"' from disk' "$OUT/$name.log" ||
            grep -aqF 'formatting' "$OUT/$name.log" ||
            ! grep -aqE '^TEST: tfs_disk phase=read pass' "$OUT/$name.log"; then
            verdict="FAIL (TFS pool not mounted through AHCI; first boot code $first_boot)"
        fi
    fi
    if [[ "$name" = tfs-disk-ahci-blank && "$verdict" = OK ]]; then
        if ! grep -aqF 'ahci: no partition table; Toren never writes one to a real disk on its own' "$OUT/$name.log" ||
            ! grep -aqF 'no Toren partition to use' "$OUT/$name.log" ||
            ! grep -aqF 'tfs-server: WARNING files are kept in RAM' "$OUT/$name.log" ||
            ! grep -aqE '^TEST: tfs_disk phase=write pass' "$OUT/$name.log" ||
            ! sha256sum --status -c "$OUT/$name-disk.sha256"; then
            verdict="FAIL (a blank SATA disk was formatted or changed)"
        fi
    fi
    if [[ "$name" = unreadable-* && "$verdict" = OK ]]; then
        if [[ "$first_boot" != 33 ]] || ! grep -aqF 'TEST: unreadable phase=read' "$OUT/$name.log" ||
            ! grep -aqE '^TEST: [a-z-]+: WARNING .*: [0-9]+ sectors from [0-9]+' "$OUT/$name.log" ||
            grep -aqF 'refusing further requests' "$OUT/$name.log"; then
            verdict="FAIL (one sector that cannot be read was not all that the disk lost; first boot code $first_boot)"
        fi
    fi
    if [[ "$name" = tfs-disk && "$verdict" = OK ]]; then
        local boot1="$OUT/$name-boot1.log"
        if [[ "$first_boot" != 33 ]] ||
            ! grep -aqF 'virtio-blk: blank virtual test disk: writing a GPT with one Toren partition' "$boot1" ||
            ! grep -aqF 'tfs-server: the disk is empty: formatting it as a new TFS pool' "$boot1" ||
            ! python3 -I tests/gpt_disk.py verify "$OUT/$name-disk.raw" ||
            ! grep -aqE '^ +1  Toren TFS +Toren TFS +2048 +62\.0 MiB  served' "$OUT/$name.log" ||
            ! grep -aqE '^TEST: tfs_disk lsblk pass' "$OUT/$name.log" ||
            ! grep -aqF 'tfs-server: TFS volume '"'"'home'"'"' created on disk' "$boot1" ||
            ! grep -aqE '^TEST: tfs_disk phase=write pass' "$boot1" ||
            ! grep -aqF 'tfs-server: mounted TFS volume '"'"'home'"'"' from disk' "$OUT/$name.log" ||
            grep -aqF 'formatting' "$OUT/$name.log" ||
            ! grep -aqE '^TEST: tfs_disk phase=read pass' "$OUT/$name.log"; then
            verdict="FAIL (TFS on disk did not persist across a reboot; first boot code $first_boot)"
        fi
    fi
    if [[ "$name" = tfs-disk-foreign && "$verdict" = OK ]]; then
        if ! grep -aqF 'virtio-blk: MBR partition table without GPT (0 partition(s)): listed read-only, not served' "$OUT/$name.log" ||
            ! grep -aqF 'no Toren partition to use' "$OUT/$name.log" ||
            ! grep -aqF 'MBR (no GPT): read-only, not used' "$OUT/$name.log" ||
            ! grep -aqF 'tfs-server: WARNING files are kept in RAM' "$OUT/$name.log" ||
            ! grep -aqE '^TEST: tfs_disk phase=write pass' "$OUT/$name.log" ||
            ! sha256sum --status -c "$OUT/$name-disk.sha256"; then
            verdict="FAIL (a disk with other data was used or changed)"
        fi
    fi
    if [[ "$name" = tfs-disk-gpt && "$verdict" = OK ]]; then
        local boot1="$OUT/$name-boot1.log"
        if [[ "$first_boot" != 33 ]] ||
            ! grep -aqF 'virtio-blk: GPT with 3 partition(s); serving partition 3 (Toren TFS, 7931 blocks of 4 KiB)' "$boot1" ||
            ! grep -aqF 'tfs-server: the disk is empty: formatting it as a new TFS pool' "$boot1" ||
            grep -aqF 'writing a GPT' "$boot1" ||
            ! grep -aqE '^TEST: tfs_disk phase=write pass' "$boot1" ||
            ! grep -aqF 'tfs-server: mounted TFS volume '"'"'home'"'"' from disk' "$OUT/$name.log" ||
            ! grep -aqE '^TEST: tfs_disk phase=read pass' "$OUT/$name.log" ||
            ! grep -aqE '^ +1  EFI system +EFI +2048 +16\.0 MiB[[:space:]]*$' "$OUT/$name.log" ||
            ! grep -aqE '^ +2  Microsoft basic data +Windows +34816 +16\.0 MiB[[:space:]]*$' "$OUT/$name.log" ||
            ! grep -aqE '^ +3  Toren TFS +Toren +67584 +30\.9 MiB  served[[:space:]]*$' "$OUT/$name.log" ||
            ! grep -aqE '^TEST: tfs_disk lsblk pass' "$OUT/$name.log" ||
            ! python3 -I tests/gpt_disk.py outside "$OUT/$name-disk.raw"; then
            verdict="FAIL (TFS in a GPT partition: not persisted, or bytes outside it changed; first boot code $first_boot)"
        fi
    fi
    if [[ "$name" = swap* && "$verdict" = OK ]]; then
        if ! python3 -I tests/gpt_disk.py swapped "$OUT/$name-disk.raw" >> "$OUT/$name.log"; then
            verdict="FAIL (the swap partition was not used, or is not encrypted)"
        elif [[ "$name" = swap-fails ]] && ! grep -aqF 'swap-service: ' "$OUT/$name.log"; then
            verdict="FAIL (nothing was said of the disk's fault)"
        fi
        rm -f "$OUT/$name-disk.raw"
    fi
    if [[ "$name" = tfs-disk-gpt-backup && "$verdict" = OK ]]; then
        if ! grep -aqF 'virtio-blk: GPT with 3 partition(s); serving partition 3 (Toren TFS, 7931 blocks of 4 KiB, read-only)' "$OUT/$name.log" ||
            ! grep -aqF 'virtio-blk: WARNING the partition table is not intact (primary GPT damaged, using the backup)' "$OUT/$name.log" ||
            ! grep -aqF 'tfs-server: WARNING the disk is empty but read-only' "$OUT/$name.log" ||
            ! grep -aqF 'warning: primary GPT damaged, using the backup; Toren only reads this disk' "$OUT/$name.log" ||
            ! grep -aqE '^ +3  Toren TFS +Toren +67584 +30\.9 MiB  served \(read-only\)[[:space:]]*$' "$OUT/$name.log" ||
            ! grep -aqE '^TEST: tfs_disk phase=write pass' "$OUT/$name.log" ||
            ! sha256sum --status -c "$OUT/$name-disk.sha256"; then
            verdict="FAIL (the backup GPT was not used read-only, or the disk changed)"
        fi
    fi
    # `hwinfo`: the hardware report docs/HARDWARE.md asks for.
    if [[ "$name" = tfs-disk-ahci && "$verdict" = OK ]]; then
        if ! grep -aqE '^Toren OS [0-9.]+ \(commit [0-9a-f]{12}\)  x86_64  Limine ' "$OUT/$name.log" ||
            ! grep -aqE '^CPU       [^ ]' "$OUT/$name.log" ||
            ! grep -aqE '^          [A-Za-z]{12} family 0x[0-9a-f]+ model 0x[0-9a-f]+ stepping [0-9]+, 2/2 cores' "$OUT/$name.log" ||
            ! grep -aqE '^RAM       [1-9][0-9]* MiB usable, [1-9][0-9]* MiB free' "$OUT/$name.log" ||
            ! grep -aqF 'Firmware  UEFI 64-bit, Secure Boot not read (unsigned ISO: off or own keys)' "$OUT/$name.log" ||
            ! grep -aqE '^Security  Basic: no IOMMU; NX\+ WP\+ .* W\^X ok' "$OUT/$name.log" ||
            ! grep -aqE '^ACPI      [1-9][0-9]* tables, IOMMU table: none' "$OUT/$name.log" ||
            ! grep -aqE '^IOMMU     none found: ' "$OUT/$name.log" ||
            ! grep -aqE '^PCI       [1-9][0-9]* functions[[:space:]]*$' "$OUT/$name.log" ||
            ! grep -aqE '^  00:1f\.2 8086:2922 SATA     driver serves disk \(pid [0-9]+\)' "$OUT/$name.log" ||
            ! grep -aqE '^  00:02\.0 8086:10d3 Ethernet no driver' "$OUT/$name.log" ||
            ! grep -aqE '^ {20}Intel 82574L' "$OUT/$name.log" ||
            ! grep -aqE '^  00:01\.0 1234:1111 display  no driver \(firmware framebuffer\)' "$OUT/$name.log" ||
            ! grep -aqE '^ {20}has the screen, no MSI, reset: none, memory 16M 4K, group unknown' "$OUT/$name.log" ||
            ! grep -aqE '^disk 0: ahci, model QEMU HARDDISK' "$OUT/$name.log" ||
            ! grep -aqE '^  1 partition\(s\), one served' "$OUT/$name.log"; then
            verdict="FAIL (hwinfo report lines missing)"
        fi
    fi
    if [[ "$name" = tfs-disk-gpt-backup && "$verdict" = OK ]]; then
        if ! grep -aqF 'Firmware  BIOS/CSM, Secure Boot n/a' "$OUT/$name.log" ||
            ! grep -aqE '^  [0-9a-f]{2}:[0-9a-f]{2}\.0 1af4:1042 storage  driver serves disk \(pid [0-9]+\)' "$OUT/$name.log" ||
            ! grep -aqE '^  00:1f\.2 8086:2922 SATA     driver not started' "$OUT/$name.log"; then
            verdict="FAIL (hwinfo report lines missing)"
        fi
    fi
    # `hwinfo` shows the IOMMU and what its registers say, and the disk works as without one
    # (ADR-0062).
    if [[ "$name" = tfs-disk-iommu-* && "$verdict" = OK ]]; then
        local table=DMAR maker='Intel VT-d'
        local on=1 no='' unit='fed90000 for listed devices on, checks interrupts, version 1\.0, cap [1-9a-f][0-9a-f]{8,15} ecap [1-9a-f][0-9a-f]*'
        if [[ "$name" = tfs-disk-iommu-amd ]]; then
            table=IVRS maker=AMD-Vi
            unit='fed80000 for listed devices on, checks interrupts, features [1-9a-f][0-9a-f]*'
        elif [[ "$name" = *-dma ]]; then
            no=', no interrupt remapping'
            unit='fed90000 for listed devices on, .*interrupts not checked: not offered by the firmware.*, version 1\.0, cap .*'
        fi
        if ! grep -aqE '^TEST: tfs_disk phase=write pass' "$OUT/$name.log" ||
            ! grep -aqE '^Security  Basic: ' "$OUT/$name.log" ||
            ! grep -aqE "^ACPI      [1-9][0-9]* tables, IOMMU table: $table[[:space:]]*\$" "$OUT/$name.log" ||
            ! grep -aqE "^IOMMU     $maker, $on of 1 unit\(s\) on, 0 reserved range\(s\), [0-9]+ KiB tables$no[[:space:]]*\$" "$OUT/$name.log" ||
            ! grep -aqE "^  $unit[[:space:]]*\$" "$OUT/$name.log" ||
            grep -aqF 'Skipped: IOMMU' "$OUT/$name.log"; then
            verdict="FAIL (the IOMMU is not described as it is)"
        fi
        # The chipset's disk controller and SMBus are one chip in all these machines.
        local groups='0000:00:1f.2, 0000:00:1f.3'
        [ "$name" = tfs-disk-iommu-intel ] && groups+=", 0000:00:1f.6"$'\n'"0000:04:00.0, 0000:05:00.0"$'\n'"0000:08:00.0, 0000:09:00.0"
        if [ "$(sed -n 's/\r$//; s/^IOMMU: not protected from each other: //p' "$OUT/$name.log" | sort)" != "$groups" ]; then
            verdict="FAIL (not the groups of devices that reach each other)"
        fi
        if [ "$name" = tfs-disk-iommu-intel ] && ! sed 's/\r$//' "$OUT/$name.log" | awk '
            /^  00:01\.0 1234:1111 display / { want = "has the screen, no MSI, reset: none, memory 16M 4K, alone" }
            /^  0a:00\.0 1234:1111 display  no driver$/ { want = "no MSI, reset: port, memory 16M 4K, alone" }
            /^  00:1f\.6 8086:293e sound / { want = "MSI, reset: none, memory 16K, with 00:1f.2 00:1f.3" }
            want != "" && $0 == sprintf("%20s", "") want { found++; want = "" }
            END { exit found != 3 }'; then
            verdict="FAIL (hwinfo does not say what lending a display or sound controller takes)"
        fi
    fi
    if [[ "$name" = foreign-fs* && "$verdict" = OK ]]; then
        # Each copy's CRC-32 is the one of the file the images were made from (pattern.bin:
        # be58128e, big.bin: 91f8b90d), read back from TFS.
        local fs fails=0
        local all="fat32 ext4 ntfs exfat" big=/big.bin
        [[ "$name" = foreign-fs-mbr* ]] && all="fat16 ext2 exfat"
        local driver=virtio-blk
        [[ "$name" = *-nvme ]] && driver=nvme
        for fs in $all; do
            grep -aqF "copied /Docs/sub/deep/pattern.bin (9.7 KiB, CRC-32 be58128e, read back) to /$fs.bin" "$OUT/$name.log" || fails=1
        done
        grep -aqF "copied /big.bin (300.0 KiB, CRC-32 91f8b90d, read back) to $big" "$OUT/$name.log" || fails=1
        if [[ "$name" = foreign-fs ]]; then
            if ! grep -aqF 'virtio-blk: GPT with 5 partition(s); serving partition 5 (Toren TFS' "$OUT/$name.log" ||
                ! grep -aqE '^  1 +40\.0 MiB  Microsoft basic data +FAT "TORENTEST"[[:space:]]*$' "$OUT/$name.log" ||
                ! grep -aqE '^  2 +8\.0 MiB  Linux filesystem +ext2/3/4 "torentest"[[:space:]]*$' "$OUT/$name.log" ||
                ! grep -aqE '^  3 +16\.0 MiB  Microsoft basic data +NTFS "TORENTEST"' "$OUT/$name.log" ||
                ! grep -aqE '^  4 +8\.0 MiB  Microsoft basic data +exFAT "TORENTEST"' "$OUT/$name.log" ||
                ! grep -aqE '^  5 +54\.9 MiB  Toren TFS +Toren \(not read here\)[[:space:]]*$' "$OUT/$name.log" ||
                ! python3 -I tests/gpt_disk.py outside "$OUT/$name-disk.raw" 1,4,5; then
                fails=1
            fi
            # FAT writing on partition 1 (FAT32): dosfstools finds it clean and consistent, and
            # mtools reads the file Toren wrote back with the right CRC-32; the file removed
            # again and the shell's directory are as they must be.
            local part1="$OUT/$name-part1.raw"
            if ! python3 -I tests/gpt_disk.py extract "$OUT/$name-disk.raw" 1 "$part1" ||
                ! fsck.fat -n "$part1" > "$OUT/$name-fsck.log" 2>&1 ||
                grep -aqiE 'dirty|lost|differ|wrong|reclaim' "$OUT/$name-fsck.log" ||
                [[ "$(MTOOLS_SKIP_CHECK=1 mtype -i "$part1" ::/Toren/big.bin | python3 -Ic 'import sys,zlib; print("%08x" % zlib.crc32(sys.stdin.buffer.read()))')" != 91f8b90d ]] ||
                MTOOLS_SKIP_CHECK=1 mdir -i "$part1" ::/Toren 2>/dev/null | grep -aqi gone ||
                ! MTOOLS_SKIP_CHECK=1 mdir -i "$part1" ::/FromShell > /dev/null 2>&1; then
                cat "$OUT/$name-fsck.log"
                fails=1
            fi
            # exFAT writing on partition 4: exfatprogs finds it clean (Toren's own read-back
            # checked the CRC-32 already; no independent exFAT file reader runs unprivileged).
            local part4="$OUT/$name-part4.raw"
            if ! python3 -I tests/gpt_disk.py extract "$OUT/$name-disk.raw" 4 "$part4" ||
                ! fsck.exfat -n -v "$part4" > "$OUT/$name-fsck-exfat.log" 2>&1 ||
                ! grep -aqF ': clean.' "$OUT/$name-fsck-exfat.log" ||
                grep -aqiE 'corrupt|error|dirty' "$OUT/$name-fsck-exfat.log"; then
                cat "$OUT/$name-fsck-exfat.log"
                fails=1
            fi
            grep -aqF "wrote /big.bin (300.0 KiB, CRC-32 91f8b90d, read back) to /Toren/big.bin" "$OUT/$name.log" || fails=1
            grep -aqF "created /FromShell" "$OUT/$name.log" || fails=1
        else
            if ! grep -aqF "$driver: MBR partition table without GPT (4 partition(s)): listed read-only, not served" "$OUT/$name.log" ||
                ! grep -aqE '^  1 +16\.0 MiB  FAT12/16 +FAT "TORENTEST"' "$OUT/$name.log" ||
                ! grep -aqE '^  2 +47\.0 MiB  extended +\(holds the logical partitions\)' "$OUT/$name.log" ||
                ! grep -aqE '^  5 +4\.0 MiB  Linux +ext2/3/4 "torentest"' "$OUT/$name.log" ||
                ! grep -aqE '^  6 +8\.0 MiB  NTFS/exFAT +exFAT "TORENTEST"' "$OUT/$name.log" ||
                ! sha256sum --status -c "$OUT/$name-disk.sha256"; then
                fails=1
            fi
            # A complete list prints no warning; a damaged EBR chain warns in the driver's log
            # and in `foreign list`.
            local damaged='the list of logical partitions is damaged, some may be missing here'
            if [[ "$name" = foreign-fs-mbr-nvme ]]; then
                grep -aqF "$driver: WARNING $damaged" "$OUT/$name.log" &&
                    grep -aqF "  warning: $damaged" "$OUT/$name.log" || fails=1
            elif grep -aqF "$damaged" "$OUT/$name.log"; then
                fails=1
            fi
        fi
        if [[ "$driver" = nvme ]] && { ! grep -aqE '^Disk: NVMe [0-9a-f:.]+ driver serves 1 disk\(s\)' "$OUT/$name.log" ||
            ! grep -aqE '^Disk: AHCI [0-9a-f:.]+ has no ATA disk' "$OUT/$name.log" ||
            ! grep -aqE '^nvme: disk model="QEMU NVMe Ctrl" serial="TOREN0002" ' "$OUT/$name.log"; }; then
            fails=1
        fi
        # The FAT/exFAT write endpoint (`block-fat`): written and restored on each disk, NVMe
        # included (the unchanged image above proves the restore).
        local writable="1 4" denied="2 3 5" part
        [[ "$name" = foreign-fs-mbr* ]] && writable="1 6" denied="5"
        for part in $writable; do
            grep -aqF "fatcheck: partition $part: write, read back and restore pass" "$OUT/$name.log" || fails=1
        done
        for part in $denied; do
            grep -aqF "fatdeny: partition $part: refused" "$OUT/$name.log" || fails=1
        done
        # `foreign ls <first> /Docs/sub` typed into the user shell.
        grep -aqE '^d +0 B  [0-9-]{10} [0-9:]{5}  deep/' "$OUT/$name.log" || fails=1
        [[ $fails = 0 ]] || verdict="FAIL (foreign file systems: listing, copies, the shell command or an unchanged disk)"
    fi
    if [[ ( "$name" = install-virtio || "$name" = install-ahci || "$name" = install-nvme || "$name" = install-plain ) && "$verdict" = OK ]]; then
        # Installed: the table and the ESP are checked from the host, then the
        # disk boots twice on its own (no ISO, OVMF without NVRAM entries):
        # the first boot writes /a.txt into the installed pool, the second
        # reads it back. The pool is encrypted: each boot finds it locked and
        # unlocks it with the password the install case chose (`install-plain`:
        # not encrypted, mounted at once, no recovery key shown). The selector starts slot A
        # ($esp). Only that slot's limine.conf (`test=tfs_disk` on the boot line) and kernel (the one
        # with that case) are changed for the test, after the partitions were checked. An installed
        # disk with nothing changed: `install-by-hand`.
        local disk="$OUT/$name-disk.raw" esp="$OUT/$name-esp.img" conf="$OUT/$name-limine.conf"
        local boots_ok=1 n boot_rc=none
        local enc_ok=1
        if [[ "$name" = install-plain ]]; then
            if grep -aqF 'Your recovery key' "$OUT/$name.log" ||
                ! grep -aqF 'The disk will not be encrypted.' "$OUT/$name.log" ||
                ! grep -aqF 'formatting the Toren partition (TFS, not encrypted)' "$OUT/$name.log"; then
                enc_ok=0
            fi
        elif ! grep -aqF 'The recovery key is written down.' "$OUT/$name.log" ||
            ! grep -aqF 'formatting the Toren partition (encrypted TFS)' "$OUT/$name.log"; then
            enc_ok=0
        fi
        # Each thing that is wrong is named: this has failed now and then before the first boot (DOS-264).
        local wrong="" said
        [[ "$enc_ok" = 1 ]] || wrong+="; what it said about encryption"
        for said in 'The network card is less protected on this computer' 'change everything on this computer.' \
            'install mode: the disk is listed' 'installer: done.' 'installer: boot settings: language sv, keyboard se' \
            'After the code you choose: encrypted'; do
            grep -aqF "$said" "$OUT/$name.log" || wrong+="; not in the log: $said"
        done
        grep -aqE '^TEST: install questions pass' "$OUT/$name.log" || wrong+="; not in the log: TEST: install questions pass"
        python3 -I tests/gpt_disk.py installed "$disk" || wrong+="; partition table"
        if python3 -I tests/gpt_disk.py extract "$disk" 1 "$esp" && fsck.fat -n "$esp" >/dev/null; then
            [[ $(menu_of "$disk") = "a none" ]] || wrong+="; start menu: $(menu_of "$disk")"
            same_files "$esp" build/selector.img limine.conf || wrong+="; files of the selector"
            mtype -i "$esp" ::/toren/boot.conf | grep -qx 'lang = "sv"' || wrong+="; language in boot.conf"
            mtype -i "$esp" ::/toren/boot.conf | grep -qx 'keymap = "se"' || wrong+="; keyboard in boot.conf"
            mdir -i "$esp" ::/toren/boot.conf | grep -qE ' 512 .* boot\.conf$' || wrong+="; size of boot.conf"
        else
            wrong+="; partition 1"
        fi
        if python3 -I tests/gpt_disk.py extract "$disk" 3 "$esp" && fsck.fat -n "$esp" >/dev/null; then
            mtype -i "$esp" ::/boot/limine/limine.conf | grep -qx '/Toren OS' || wrong+="; no Toren OS in the system's menu"
            mtype -i "$esp" ::/boot/limine/limine.conf | grep -qx '    module_path: boot(001):/toren/boot.conf' || wrong+="; no boot.conf in the system's menu"
            mtype -i "$esp" ::/boot/limine/limine.conf | grep -qE '^//?(Install|Update|Set up|Start) ' && wrong+="; installation in the system's menu"
            same_files "$esp" build/system.img || wrong+="; files of the system"
        else
            wrong+="; partition 3"
        fi
        [[ -z "$wrong" ]] || boots_ok=0
        if [[ "$boots_ok" = 1 ]]; then
            printf 'timeout: 0\n\n/Toren OS (test)\n    protocol: limine\n    path: boot():/boot/kernel\n    kaslr: yes\n    cmdline: test=tfs_disk\n    module_path: boot(1):/toren/boot.conf\n' > "$conf"
            for m in $(mdir -b -i "$esp" ::/boot/user); do
                printf '    module_path: boot():/boot/user/%s\n' "${m##*/}" >> "$conf"
            done
            mcopy -o -i "$disk@@65M" "$conf" ::/boot/limine/limine.conf &&
                mcopy -o -i "$disk@@65M" "$KERNEL_INSTALLED" ::/boot/kernel || boots_ok=0
        fi
        for n in 1 2; do
            [[ "$boots_ok" = 1 ]] || break
            timeout "$TIMEOUT" qemu-system-x86_64 -M "$machine" -cpu "$cpu" -m "$memory" -smp "$smp" \
                "${devices[@]}" -no-reboot -display none -serial "file:$OUT/$name-disk$n.log" \
                -device isa-debug-exit,iobase=0xf4,iosize=0x04 "${fwflag[@]}" >/dev/null 2>&1
            boot_rc=$?
            [[ $boot_rc = 33 ]] || boots_ok=0
        done
        # Nothing shields QEMU's own network card here: the installer says so and asks if it may be used. Yes, except
        # in `install-plain`.
        local cards="-"
        [[ "$name" = install-plain ]] && cards=shielded
        local opened="tfs-server: encrypted pool unlocked" locked="tfs-server: the TFS pool on the disk is encrypted: locked until unlocked"
        if [[ "$name" = install-plain ]]; then
            opened="tfs-server: mounted TFS volume 'home' from disk"
            locked="$opened"
        fi
        if [[ "$boots_ok" != 1 ]] ||
            ! grep -aqF "$locked" "$OUT/$name-disk1.log" ||
            ! grep -aqF "$opened" "$OUT/$name-disk1.log" ||
            ! grep -aqE '^TEST: tfs_disk phase=write pass' "$OUT/$name-disk1.log" ||
            ! grep -aqF 'Boot settings (toren/boot.conf): lang=sv keymap=se' "$OUT/$name-disk1.log" ||
            ! grep -aqE "^Boot settings .* cards=$cards([^a-z]|\$)" "$OUT/$name-disk1.log" ||
            ! grep -aqF "$opened" "$OUT/$name-disk2.log" ||
            ! grep -aqE '^TEST: tfs_disk phase=read pass' "$OUT/$name-disk2.log" ||
            { [[ "$name" != install-plain ]] && tail -c +$((577 * 1024 * 1024 + 1)) "$disk" | grep -aqF 'persisted across reboot'; } ||
            grep -aqF 'formatting' "$OUT/$name-disk1.log" "$OUT/$name-disk2.log"; then
            verdict="FAIL (installed disk: table, ESP, or booting from it alone; exit code of QEMU in the last such boot: $boot_rc$wrong)"
        fi
        # The driver VM is on the installed disk too, and its Linux starts from there.
        if [[ "$name" = install-virtio && "$verdict" = OK ]]; then
            sed 's/test=tfs_disk/test=driver_vm/' "$conf" > "$conf.driver-vm"
            local listed
            listed=$(mtype -i "$esp" ::/boot/limine/limine.conf | grep -cE '/(vm-host|driver-vm-linux|driver-vm-ramdisk)$')
            mcopy -o -i "$disk@@65M" "$conf.driver-vm" ::/boot/limine/limine.conf
            timeout "$TIMEOUT" qemu-system-x86_64 -M "$machine" -cpu "$cpu,+svm,+npt" -m "$memory" -smp "$smp" \
                "${devices[@]}" -no-reboot -display none -serial "file:$OUT/$name-driver-vm.log" \
                -device isa-debug-exit,iobase=0xf4,iosize=0x04 "${fwflag[@]}" >/dev/null 2>&1
            if [[ $? != 33 || "$listed" -lt 3 ]] || (( listed % 3 )) ||
                ! grep -aqF 'TEST: driver_vm pass' "$OUT/$name-driver-vm.log"; then
                verdict="FAIL (the driver VM on the installed disk)"
            fi
        fi
        # NVMe: the install boot and both boots from the disk use nvme-driver,
        # each after the empty AHCI controller's driver ended (DOS-201).
        if [[ "$name" = install-nvme && "$verdict" = OK ]]; then
            for n in "$name" "$name-disk1" "$name-disk2"; do
                if ! grep -aqE '^Disk: AHCI [0-9a-f:.]+ has no ATA disk' "$OUT/$n.log" ||
                    ! grep -aqE '^Disk: NVMe [0-9a-f:.]+ driver serves 1 disk\(s\)' "$OUT/$n.log" ||
                    ! grep -aqE '^nvme: disk model="QEMU NVMe Ctrl" serial="TOREN0003" ' "$OUT/$n.log" ||
                    grep -aqF 'still being reset' "$OUT/$n.log" ||
                    grep -aqF 'assignment denied: Busy' "$OUT/$n.log"; then
                    verdict="FAIL (the NVMe disk was not used in $n, or its start waited on the PCI window)"
                fi
            done
        fi
        # The host reads the same pool with tfs-recovery: found in the GPT
        # (next to Windows' partitions in install-ahci), unlocked with the
        # password the case chose and with the recovery key the installer
        # showed, /a.txt copied out, and the disk left byte for byte as it was.
        if [[ "$verdict" = OK && "$name" != install-plain ]] && ! tfs_recovery_check "$name" "$disk"; then
            verdict="FAIL (tfs-recovery could not read the installed disk from the host)"
        fi
        if [[ "$verdict" = OK ]]; then
            local update
            update=$(update_check "$disk" "$conf")
            [ "$update" = pass ] || verdict="FAIL (update: $update)"
        fi
    fi
    if [[ "$name" = install-cancel && "$verdict" = OK ]]; then
        if ! grep -aqF 'is not the code that `install` shows: nothing was written' "$OUT/$name.log" ||
            ! sha256sum --status -c "$OUT/$name-disk.sha256"; then
            verdict="FAIL (a wrong confirmation changed the disk)"
        fi
    fi
    if [[ "$name" = update-refused && "$verdict" = OK ]]; then
        if ! grep -aqF 'there is no complete Toren OS installation on this disk' "$OUT/$name.log" ||
            ! grep -aqF 'partition table: writable (update boot' "$OUT/$name.log" ||
            ! sha256sum --status -c "$OUT/$name-disk.sha256"; then
            verdict="FAIL (an update of a disk without Toren was not refused, or changed it)"
        fi
    fi
    if [[ "$name" = install-refused && "$verdict" = OK ]]; then
        if ! grep -aqF 'installer: no disk access.' "$OUT/$name.log" ||
            grep -aqF 'install mode' "$OUT/$name.log" ||
            ! sha256sum --status -c "$OUT/$name-disk.sha256"; then
            verdict="FAIL (the installer reached the disk outside the install boot)"
        fi
    fi
    if [[ "$name" = usb-log-save && "$verdict" = OK ]]; then
        # One whole file on the right stick, nothing outside its partition, and every other disk as
        # it was. The slow stick was pulled out in the middle: its other partition is as it was too.
        local logs="$OUT/$name-saved.raw" saved="$OUT/$name-saved.txt"
        rm -f "$saved"
        if ! (cd "$OUT" && sha256sum --status -c "$name.sha256"); then
            verdict="FAIL (a disk that is not the log stick changed)"
        elif ! python3 -I tests/gpt_disk.py outside "$OUT/$name-logs.raw" 2 ||
            ! python3 -I tests/gpt_disk.py outside "$OUT/$name-slow.raw" 2; then
            verdict="FAIL (the stick changed outside TOREN-LOGS)"
        elif ! python3 -I tests/gpt_disk.py extract "$OUT/$name-logs.raw" 2 "$logs" ||
            ! fsck.fat -n "$logs" > "$OUT/$name-fsck.log" 2>&1 ||
            [ "$(mdir -b -i "$logs" :: | wc -l)" != 1 ] ||
            ! mdir -i "$logs" :: | grep -qE " $(date -u +%Y)-[0-9]{2}-[0-9]{2} " ||
            ! mcopy -n -i "$logs" '::/*.txt' "$saved" ||
            ! grep -aqF '== log ==' "$saved" ||
            ! grep -aqE '^\[ *[0-9]+\.[0-9]{3}\] xhci-driver\[[0-9]+\] ' "$saved" ||
            ! grep -aqF '== log hw ==' "$saved" ||
            grep -aqP '\x1b|\x00|log save' "$saved"; then
            verdict="FAIL (the saved log is not whole on the stick)"
        elif grep -aqE '^Process [0-9]+ .* faulted' "$OUT/$name.log"; then
            verdict="FAIL (a program crashed)"
        fi
    fi
    if [[ "$name" = usb-hardware-log && "$verdict" = OK ]]; then
        # `hwlog` on the boot line shows each step on the screen, and nothing that was typed.
        local step
        for step in 'kernel: PCI [0-9a-f:.]+: made ready for a driver in [0-9]+ us' \
            'xhci-driver: map BAR0 offset 0x0 length 0x1000: ok' \
            'xhci-driver: interrupt: ok' \
            'xhci-driver: root port [0-9]+: PORTSC=0x[0-9a-f]+ recovery -> ready' \
            'xhci-driver: command Enable Slot: slot=0 endpoint=0' \
            'xhci-driver: slot [1-9][0-9]* control: type=0x80 request=0x06 .*'; do
            grep -aqE "^hw [0-9.]+ $step[[:space:]]*\$" "$OUT/$name.log" ||
                { verdict="FAIL (not in the hardware log: $step)"; break; }
        done
    fi
    if [[ "$name" = @(usb-keyboard-shell|usb-hardware-log) && "$verdict" = OK ]]; then
        if [[ "$input_rc" != 0 ]] ||
            ! grep -aqE '^TEST: usb_keyboard_shell pass typed=torenAk+ok held=[0-9]+[[:space:]]*$' "$OUT/$name.log" ||
            ! grep -aqE '^TEST: usb_pointer pass x=[1-9][0-9]* y=[1-9][0-9]* pressed=true released=true[[:space:]]*$' "$OUT/$name.log" ||
            ! grep -aqF 'xhci-driver: keyboard input active' "$OUT/$name.log" ||
            ! grep -aqE '^xhci-driver: root port [0-9]+ connected usb_major=2 speed_id=[0-9]+ \(hotplug\)' "$OUT/$name.log"; then
            verdict="FAIL (USB keyboard or mouse input did not arrive)"
        fi
    fi
    if [[ "$name" = usb-stall-shell && "$verdict" = OK ]]; then
        if [[ "$input_rc" != 0 ]] ||
            ! grep -aqE '^TEST: usb_keyboard_shell pass typed=torenAk+ok held=[0-9]+[[:space:]]*$' "$OUT/$name.log" ||
            ! grep -aqE '^xhci-driver: .* keyboard boot protocol unverified \(GET_PROTOCOL stalled\)' "$OUT/$name.log"; then
            verdict="FAIL (a keyboard that refuses requests for data does not work)"
        fi
    fi
    if [[ "$name" = usb-hub-shell && "$verdict" = OK ]]; then
        if [[ "$input_rc" != 0 ]] ||
            ! grep -aqE '^TEST: usb_keyboard_shell pass typed=torenAk+ok held=[0-9]+[[:space:]]*$' "$OUT/$name.log" ||
            ! grep -aqE '^TEST: usb_pointer pass x=[1-9][0-9]* y=[1-9][0-9]* pressed=true released=true[[:space:]]*$' "$OUT/$name.log" ||
            ! grep -aqE '^xhci-driver: root port 5 hub ports=8 ' "$OUT/$name.log" ||
            ! grep -aqE '^xhci-driver: hub port 5\.3 hub ports=8 ' "$OUT/$name.log" ||
            ! grep -aqE '^xhci-driver: hub port 5\.3\.2 mouse boot protocol ' "$OUT/$name.log" ||
            [[ $(grep -acE '^xhci-driver: hub port 5\.3\.[2-7] mouse boot protocol ' "$OUT/$name.log") != 6 ]] ||
            grep -aqF 'xhci-driver: no available slot' "$OUT/$name.log" ||
            ! grep -aqF 'xhci-driver: hub port 5.1 device detached' "$OUT/$name.log" ||
            [[ $(grep -acE '^xhci-driver: hub port 5\.1 keyboard boot protocol ' "$OUT/$name.log") -lt 2 ]]; then
            verdict="FAIL (USB input behind hubs did not arrive)"
        fi
    fi
    if [[ "$name" = usb-keyboard-boot && "$verdict" = OK ]]; then
        if [[ "$input_rc" != 0 ]] ||
            ! grep -aqF 'USB probe: keyboard input confirmed' "$OUT/$name.log"; then
            verdict="FAIL (automatic USB keyboard probe did not receive a key)"
        fi
    fi
    # The right kernel, and (self-test kernel) every self-test in it: a
    # self-test lost to a wrong `cfg` or a mixed-up ISO fails the case.
    # `linux-programs`, `linux-libraries`, `linux-typing`, `linux-shell`, `linux-confine`, `linux-filter`, `linux-wine`, `linux-windows`, `linux-many-windows`, `linux-gtk`, `memory-full`, `usb-net`, `network-time`, `usb-log-save`, `driver-vm-usb` and `driver-vm-wifi` are ordinary boots, where the kernel prints no test lines. `no-serial-*` has nowhere to print them.
    if [[ "$verdict" = OK && "$name" != @(no-serial-*|linux-programs|linux-libraries|linux-typing|linux-shell|linux-confine|linux-filter|linux-wine|linux-windows|linux-many-windows|linux-gtk|memory-full|usb-net|network-time|usb-log-save|driver-vm-usb|driver-vm-pci-*|driver-vm-attack-*|driver-vm-sound-*|driver-vm-wifi*) ]]; then
        local build want_built=0 want_tests=0 want_cases=0
        [ "$kernel" = cases ] && want_cases=1
        [ "$kernel" = selftest ] && { want_built=1; want_tests=$SELFTESTS; }
        build=$(grep -a -m1 '^TEST: build ' "$OUT/$name.log" | tr -d '\r')
        if [ "$build" != "TEST: build selftest=$want_built tests=$want_tests cases=$want_cases" ]; then
            verdict="FAIL (kernel: '${build#TEST: }', expected selftest=$want_built tests=$want_tests cases=$want_cases)"
        fi
    fi
    if [ "$verdict" = OK ]; then
        if [ "$name" = selftest-bios-epyc-rsb ] &&
            ! grep -aqE '^TEST: amd_rsb_fill pass mode=(ibpb|fill-only)[[:space:]]*$' "$OUT/$name.log"; then
            verdict="FAIL (AMD RSB fill not observed)"
        fi
        if [[ "$name" = selftest-*-intel ]] &&
            ! grep -aqE '^TEST: cpu .* meltdown=true isolation=true[[:space:]]*$' "$OUT/$name.log"; then
            verdict="FAIL (page table isolation is not on)"
        fi
        # `max` has AVX. QEMU's Skylake says nothing of the microcode that keeps its registers from leaking.
        local vectors=""
        [[ "$name" = selftest-uefi ]] && vectors='programs may use AVX'
        [[ "$name" = selftest-*-intel ]] && vectors='AVX is off: this processor leaks its registers'
        if [[ -n "$vectors" ]] && ! grep -aqF "Boot: $vectors" "$OUT/$name.log"; then
            verdict="FAIL (not in the log: $vectors)"
        fi
        if [ "$name" = ram-sparse ] &&
            ! grep -aqF 'Boot direct map mismatch: skipping physical range 0x4000000..0x4001000' "$OUT/$name.log"; then
            verdict="FAIL (bootstrap HHDM rejection was not logged)"
        fi
        case "$name" in
            boot-diag-no-i8042)
                if ! grep -aqF 'Boot: PS/2 disabled: controller absent (status 0xff)' "$OUT/$name.log" ||
                    ! grep -aqF 'Boot: interrupts enabled' "$OUT/$name.log"; then
                    verdict="FAIL (missing i8042 was not handled)"
                fi
                ;;
            boot-diag-nops2)
                if ! grep -aqF 'Boot: PS/2 skipped (nops2)' "$OUT/$name.log" ||
                    grep -aqF 'Boot: PS/2 setup begin' "$OUT/$name.log" ||
                    ! grep -aqF 'Boot: interrupts enabled' "$OUT/$name.log"; then
                    verdict="FAIL (PS/2 was not bypassed)"
                fi
                ;;
            boot-diag-pci)
                if ! grep -aqF 'Boot: PCI begin' "$OUT/$name.log" ||
                    ! grep -aqF 'PCI trace: MCFG segment=' "$OUT/$name.log" ||
                    ! grep -aqF 'PCI trace: ECAM read ' "$OUT/$name.log" ||
                    ! grep -aqF 'PCI trace: BAR probe ' "$OUT/$name.log" ||
                    ! grep -aqF 'Boot: PCI done' "$OUT/$name.log"; then
                    verdict="FAIL (missing PCI boot trace)"
                fi
                ;;
            boot-diag-pci-off)
                if ! grep -aqF 'Boot: PCI skipped (pci=off)' "$OUT/$name.log" ||
                    grep -aqE '^PCI: ECAM functions=|^PCI trace:' "$OUT/$name.log"; then
                    verdict="FAIL (PCI was not bypassed)"
                fi
                ;;
            core-threads-speed)
                # What it says of the speed is worth nothing here: QEMU's CPUs share no cores.
                if [ "$(grep -acE '^TEST: core_threads_speed programs? [a-z]+: one [0-9]+%, apart [0-9]+%' "$OUT/$name.log")" != 6 ]; then
                    verdict="FAIL (not everything was measured)"
                fi
                ;;
            core-threads-*)
                # DOS-267. How many work and rest, whether two share a core, and whether the CPU leaks between them.
                local want
                case "$name" in
                    core-threads-barrier) want='working=4 resting=0 several=true how=Guard known=true leak=false many_cores=false' ;;
                    core-threads-leak) want='working=4 resting=0 several=true how=Guard known=true leak=true many_cores=false' ;;
                    core-threads-apart) want='working=4 resting=0 several=true how=Apart known=true leak=false many_cores=false' ;;
                    core-threads-one*) want='working=2 resting=2 several=true how=One known=true leak=false many_cores=false' ;;
                    core-threads-shared) want='working=4 resting=0 several=true how=Shared known=true leak=true many_cores=false' ;;
                    core-threads-more) want='working=16 resting=0 several=true how=Guard known=true leak=false many_cores=true' ;;
                esac
                if [[ "$name" = core-threads-@(leak|barrier) ]] && ! grep -aqE '^TEST: user_protection guarded=.* entries=\([1-9][0-9]*, 0, 0\)' "$OUT/$name.log"; then
                    verdict="FAIL (no entries with the kernel protected)"
                fi
                if ! grep -aqF "TEST: core_threads $want" "$OUT/$name.log"; then
                    verdict="FAIL (threads of a core: expected $want)"
                fi
                # QEMU hides the barrier (IBPB) without KVM, so this shows only that the choice arrives.
                want=false
                [ "$name" = core-threads-one ] && want=true
                if ! grep -aqE "^TEST: user_barrier cpu=(true|false) on=(true|false) unwanted=$want" "$OUT/$name.log"; then
                    verdict="FAIL (barrier between programs: expected unwanted=$want)"
                fi
                ;;
            boot-diag-nosmp)
                if ! grep -aqF 'Boot: AP startup done cpus=1 nosmp=true' "$OUT/$name.log" ||
                    ! grep -aqF 'Boot: bootloader memory reclaim done retained=true' "$OUT/$name.log" ||
                    ! grep -aqF 'Boot: PCI done' "$OUT/$name.log"; then
                    verdict="FAIL (BSP-only boot was not observed)"
                fi
                ;;
        esac
        if [ "$name" = pci-ecam ] &&
            ! grep -aqE '^PCI: ECAM functions=[1-9][0-9]* xhci=[1-9][0-9]* complete=true[[:space:]]*$' "$OUT/$name.log"; then
            verdict="FAIL (PCI ECAM did not enumerate the xHCI device)"
        fi
        if [ "$name" = pci-no-mcfg ] &&
            ! grep -aqF 'Skipped: PCI (every device): 0 of 1 used (no MCFG table)' "$OUT/$name.log"; then
            verdict="FAIL (missing PCI not reported)"
        fi
        if [ "$name" = pci-mcfg-in-ram ] &&
            { ! grep -aqF 'PCI: segment 0000 buses 00-ff skipped after 0 functions' "$OUT/$name.log" ||
                ! grep -aqF 'Skipped: PCI segments: 0 of 1 used' "$OUT/$name.log"; }; then
            verdict="FAIL (refused PCI segment not reported)"
        fi
        if [ "$name" = pci-device-legacy ] &&
            ! grep -aqF 'PCIe capability absent; no No Snoop control' "$OUT/$name.log"; then
            verdict="FAIL (conventional PCI xHCI activation not observed)"
        fi
        if [ "$name" = pci-device-dmar ] &&
            ! grep -aqF '"iommu_present":true' "$OUT/$name.log"; then
            verdict="FAIL (DMAR table not observed)"
        fi
        if [[ "$name" = xhci-driver* ]] &&
            ! grep -aqF 'xhci-driver: command completion via MSI OK' "$OUT/$name.log"; then
            verdict="FAIL (xHCI command completion not observed)"
        fi
        if [[ "$name" = xhci-driver* ]] &&
            ! grep -aqF 'xhci-driver: both rings wrapped; controller halted' "$OUT/$name.log"; then
            verdict="FAIL (xHCI ring wrap and halt not observed)"
        fi
        if [[ "$name" = xhci-driver* ]]; then
            local expected_ports="" observed_ports
            [[ "$name" = xhci-driver || "$name" = xhci-driver-wrap ]] && expected_ports="2:3 3:2 5:2"
            observed_ports=$(sed -nE                 's/^xhci-driver: root port ([0-9]+) connected usb_major=([0-9]+) speed_id=[0-9]+[[:space:]]*$/\1:\2/p'                 "$OUT/$name.log" | paste -sd ' ' -)
            if [[ "$observed_ports" != "$expected_ports" ]] ||
                ! grep -aqF 'xhci-driver: root port scan complete' "$OUT/$name.log"; then
                verdict="FAIL (root ports: '$observed_ports', expected '$expected_ports')"
            fi
        fi
        if [[ "$name" = xhci-driver* ]]; then
            local expected_descriptors="" observed_descriptors
            [[ "$name" = xhci-driver || "$name" = xhci-driver-wrap ]] && expected_descriptors="2:46f4:0001 3:0627:0001 5:0627:0001"
            observed_descriptors=$(sed -nE                 's/^xhci-driver: root port ([0-9]+) device descriptor vid=([0-9a-f]{4}) pid=([0-9a-f]{4})[[:space:]]*$/\1:\2:\3/p'                 "$OUT/$name.log" | paste -sd ' ' -)
            if [[ "$observed_descriptors" != "$expected_descriptors" ]]; then
                verdict="FAIL (device descriptors: '$observed_descriptors', expected '$expected_descriptors')"
            fi
        fi
        if [[ "$name" = xhci-driver || "$name" = xhci-driver-wrap ]]; then
            if [[ "$name" = xhci-driver-wrap ]]; then
                if ! grep -aqF 'xhci-driver: EP0 control transfer crossed unchained Link TRB' "$OUT/$name.log"; then
                    verdict="FAIL (EP0 wrap not observed)"
                fi
            elif [[ $(grep -acF 'xhci-driver: EP0 initial dequeue index=0' "$OUT/$name.log") != 3 ]]; then
                verdict="FAIL (EP0 normal start did not use dequeue index zero)"
            fi
            if ! grep -aqE '^xhci-driver: root port 3 boot keyboard interface=[0-9]+ endpoint=0x81 max_packet=8 interval=6[[:space:]]*$' "$OUT/$name.log" ||
                ! grep -aqE '^xhci-driver: root port 5 boot mouse interface=[0-9]+ endpoint=0x81 max_packet=4 interval=6[[:space:]]*$' "$OUT/$name.log"; then
                verdict="FAIL (boot HID interrupt IN endpoints missing)"
            fi
            if [[ "$name" = xhci-driver ]] && ! grep -aqF "root port 3 keyboard SET_IDLE(0) accepted" "$OUT/$name.log"; then
                verdict="FAIL (keyboard idle policy missing)"
            fi
            if [[ "$name" = xhci-driver-wrap ]] && [[ $(grep -acF "EP0 recovered from test STALL" "$OUT/$name.log") != 2 ]]; then
                verdict="FAIL (EP0 STALL recovery missing)"
            fi
            keyboard_status="boot protocol verified"
            if [[ "$name" = xhci-driver ]]; then
                if ! grep -aqF 'xhci-driver: keyboard progressed during mouse recovery' "$OUT/$name.log" ||
                    ! grep -aqF 'xhci-driver: injected mouse recovery expired' "$OUT/$name.log"; then
                    verdict="FAIL (HID recovery did not isolate the keyboard)"
                fi
            fi
            mouse_status="verified"
            activated=2
            if [[ "$name" = xhci-driver-wrap ]]; then
                if ! grep -aqF 'xhci-driver: pending command timeout, abort and restart verified' "$OUT/$name.log"; then
                    verdict="FAIL (xHCI command abort/restart missing)"
                fi
                # DOS-164: a timed-out SET_ADDRESS on port 2 is aborted,
                # the port reset and the device enumerated on a new slot.
                if ! grep -aqE '^xhci-driver: command type=11 slot=[0-9]+ timed out[[:space:]]*$' "$OUT/$name.log" ||
                    ! grep -aqE '^xhci-driver: event waiting=(true|false) USBSTS=0x[0-9a-f]{8}[[:space:]]*$' "$OUT/$name.log" ||
                    ! grep -aqE '^xhci-driver: timeout state IMAN=0x[0-9a-f]+ CRCR=0x[0-9a-f]+ TRB=0x[0-9a-f]{8} cycle=[01] irq_bits=0x[0-9a-f]+ late_ms=[0-9]+[[:space:]]*$' "$OUT/$name.log" ||
                    ! grep -aqF 'xhci-driver: root port 2 Address Device BSR=0 failed: MSI command completion timed out' "$OUT/$name.log" ||
                    ! grep -aqF 'xhci-driver: root port 2 address attempt 2: resetting port' "$OUT/$name.log"; then
                    verdict="FAIL (xHCI Address Device retry missing)"
                fi
                if ! grep -aqF 'xhci-driver: abort watchdog restart verified' "$OUT/$name.log" ||
                    ! grep -aqF 'xhci-driver: abort watchdog halt verified' "$OUT/$name.log"; then
                    verdict="FAIL (xHCI abort watchdog action missing)"
                fi
                keyboard_status="endpoint disabled"
                if grep -aqF "root port 3 report ring armed" "$OUT/$name.log"; then
                    verdict="FAIL (skipped keyboard endpoint was armed)"
                fi
                if ! grep -aqF "root port 3 keyboard endpoint disabled DCI=3 context_entries=1" "$OUT/$name.log"; then
                    verdict="FAIL (EP0 context entry missing after endpoint drop)"
                fi
                activated=1
                mouse_status="unverified (GET_PROTOCOL stalled)"
                if ! grep -aqF 'EP0 recovered from IN request STALL' "$OUT/$name.log"; then
                    verdict="FAIL (EP0 IN request STALL recovery missing)"
                fi
            fi
            if ! grep -aqF "root port 3 keyboard $keyboard_status DCI=3" "$OUT/$name.log" ||
                ! grep -aqF "root port 5 mouse boot protocol $mouse_status DCI=3" "$OUT/$name.log" ||
                [[ $(grep -acE 'boot protocol (verified|unverified)' "$OUT/$name.log") != "$activated" ]]; then
                verdict="FAIL (HID activation missing or unexpected)"
            fi
            for port in 2 3 5; do
                if ! grep -aqE "^xhci-driver: root port $port configuration value=1 bytes=[0-9]+" "$OUT/$name.log"; then
                    verdict="FAIL (USB port $port configuration descriptor missing)"
                fi
            done
            if ! grep -aqF 'xhci-driver: root port 3 boot HID keyboards=1 mice=0' "$OUT/$name.log" ||
                ! grep -aqF 'xhci-driver: root port 5 boot HID keyboards=0 mice=1' "$OUT/$name.log"; then
                verdict="FAIL (USB boot HID interfaces missing)"
            fi
            for port in 3 5; do
                if ! grep -aqF "xhci-driver: root port $port USB 2 reset complete via Port Status Change" "$OUT/$name.log"; then
                    verdict="FAIL (USB 2 port $port reset event missing)"
                fi
            done
            if ! grep -aqF 'xhci-driver: root port 2 USB 3 link ready' "$OUT/$name.log"; then
                verdict="FAIL (SuperSpeed link not ready)"
            fi
        fi
        local source=
        case "$value" in
            timer_cpuid|timer_cpuid_delayed) source=cpuid ;;
            timer_pm|timer_cpuid_mismatch) source=acpi-pm ;;
            timer_hpet) source=hpet ;;
            timer_pit|timer_pit_retry) source=pit ;;
        esac
        if [ -n "$source" ] && ! grep -aq "Timer: $source TSC=" "$OUT/$name.log"; then
            verdict="FAIL (expected timer reference $source)"
        fi
        if [ "$value" = timer_cpuid_mismatch ] && ! grep -aq '^TEST: timer_cpuid_rejected' "$OUT/$name.log"; then
            verdict="FAIL (CPUID cross-check did not reject the candidate)"
        fi
        if [ "$fw" = uefi ] && [ "$value" = selftest ] &&
            ! grep -aqE '^TEST: acpi_reclaim pages=[1-9][0-9]*' "$OUT/$name.log"; then
            verdict="FAIL (UEFI self-test did not reclaim ACPI frames)"
        fi
        if [ "$value" = timer_pit_retry ] &&
            ! grep -aqF 'Timer: PIT window 1/3 rejected (too few valid samples, 0/7 valid); retrying' "$OUT/$name.log"; then
            verdict="FAIL (expected a logged PIT retry)"
        fi
        if [ "$value" = timer_failure ] && ! grep -aq '^TEST: crash bug=timer_calibration_failed' "$OUT/$name.log"; then
            verdict="FAIL (boot continued without a reliable timer reference)"
        fi
    fi
    echo "$name|$verdict|$secs" > "$OUT/$name.result"
}

selected=$(echo "$CASES" | awk -v f="$FILTER" -v g="$GROUP" '
    NF==6 && index($1, f) && (g=="all" || (g=="timer" && $1 ~ /^timer-/) || (g=="general" && $1 !~ /^timer-/))
')
# How long the longest cases take in CI, in seconds (measured 2026-12-31); any other counts as 25. A new long case is added here.
# Only the split into shards and the order depend on it: a wrong number makes a shard slower and loses no case.
SECONDS_IN_CI="
update-file=412 install-beside=256 install-disks=208 install-by-hand-usb=169 install-by-hand-stick=152
install-partitions=151 linux-programs=139 usb-net=126 linux-shell=120 install-by-hand=105 linux-windows=102
linux-confine=98 selftest-uefi-intel=96 linux-wine=92 selftest-uefi=86 high-memory=84 selftest-no-i8042=81
hwtest-skipped-acpi=77 linux-filter=76 selftest-bios-intel=76 linux-gtk=72 selftest-bios-qemu64=72
selftest-bios-smp1=70 selftest-bios=69 linux-libraries=67 core-threads-more=64 usb-log-save=64 update-watch=150
parked-bios-smp20=63 memory-full=62 hwtest-usb-log=59 linux-many-windows=59 json-bios=56 ap-alloc-fail=52
driver-vm-usb=52 swap=150 swap-nvme=155
"
# The longest first, so that none of them runs alone at the end. A shard (tests/check_shards.sh) then is dealt cases so that all take
# about as long: each goes to the one with the least so far. The cases that the resource budget is measured on (tests/measure.sh) stay
# together in shard 1. Those that run alone (below) count for the three that run at once, and shard 2 also has what
# .github/workflows/test.yml runs after the cases (the hypervisor's guest and Secure Boot, 190 s).
selected=$(awk -v shard="${SHARD%/*}" -v shards="${SHARD#*/}" -v known="$SECONDS_IN_CI" '
    BEGIN {
        split(known, pairs); for (i in pairs) { split(pairs[i], pair, "="); takes[pair[1]] = pair[2] }
        load[2] = 3 * 190
    }
    {
        line[NR] = $0; name[NR] = $1; time[NR] = $1 in takes ? takes[$1] : 25
        cost[NR] = $1 ~ /^(timer-|parked-bios-smp20$|core-threads-)/ ? 3 * time[NR] : time[NR]
        if ($1 == "release-boot-bios-smp1" || $1 == "release-boot-bios" || $1 == "selftest-bios") { in_shard[NR] = 1; load[1] += cost[NR] }
    }
    END {
        for (n = 1; n <= NR; n++) {
            next_one = 0
            for (i = 1; i <= NR; i++) if (!(i in done) && (!next_one || time[i] > time[next_one])) next_one = i
            i = next_one; done[i] = 1
            if (!(i in in_shard)) {
                least = 1
                for (k = 2; k <= shards; k++) if (load[k] + 0 < load[least] + 0) least = k
                in_shard[i] = least; load[least] += cost[i]
            }
            if (in_shard[i] == shard) print line[i]
        }
    }
' <<< "$selected")
[ -n "$selected" ] || { echo "No cases match '$FILTER' in shard $SHARD." >&2; exit 2; }
if [ "$LIST" = 1 ]; then
    awk '{ print $1 }' <<< "$selected"
    exit 0
fi

# Linux programs for `linux-programs`, `linux-libraries` and `linux-typing`: static, at a fixed and at any address, with musl from the
# Rust target `x86_64-unknown-linux-musl`. The same sources as the host tests in linux/.
LINUX_PROGRAMS=$OUT/linux-programs
LINUX_DISK=$OUT/linux-disk
# The one for `usb-net` and `network-time`.
LINUX_NETWORK=$OUT/linux-network
# `fetch` for `usb-net`, which trusts an authority of toren-tls's tests. Built apart, so that no image can get it.
TEST_FETCH=$OUT/fetch
# `packages` for the same case, which installs from the repository of toren-flatpak's tests, and a `shell` that lets it.
TEST_PACKAGES=$OUT/packages
TEST_SHELL=$OUT/shell
# Reads lines with: the file to make, the source, and the relocation model.
linux_programs() {
    mkdir -p "$1"
    local out source model
    while read -r out source model; do
        rustc --edition=2024 -O --target x86_64-unknown-linux-musl -C "relocation-model=$model" -C strip=symbols \
            -o "$1/$out" "linux/tests/programs/$source.rs" ||
            { echo "A Linux test program failed to build (rustup target add x86_64-unknown-linux-musl)." >&2; exit 2; }
    done
}
if grep -qE '^(update-file|update-watch|usb-net) ' <<< "$selected"; then
    make --no-print-directory TEST_FETCH="$TEST_FETCH" test-fetch || { echo "The test's \`fetch\` failed to build." >&2; exit 2; }
    make --no-print-directory TEST_PACKAGES="$TEST_PACKAGES" TEST_SHELL="$TEST_SHELL" test-packages || { echo "The test's \`packages\` failed to build." >&2; exit 2; }
fi
# For `update-file` and `usb-net`: the signing tool, two keys that are made now and thrown away, and an `updater` for each that trusts it.
SIGN_UPDATE=$PWD/tools/sign-update/target/release/sign-update
UPDATE_KEYS=$OUT/update-keys
TEST_UPDATER=$OUT/updater
NEXT_UPDATER=$OUT/next-updater
TEST_UPDATE_CHECK=$OUT/update-check
NEXT_CHECK=$OUT/next-update-check
TEST_FILES=$OUT/tfs-server
# Notice keys, and the answers for `update check` in `usb-net`, of which tests/usb_net.py puts one at a time in the file TOREN_TEST_NOTICE.
NOTICES=$OUT/notices
export TOREN_TEST_NOTICE=$NOTICES/answer TOREN_TEST_UPDATE=$NOTICES/update
make_notices() {
    local name version key
    rm -rf "$NOTICES" && mkdir -p "$NOTICES" || return
    "$SIGN_UPDATE" new-notice-key "$NOTICES/secret" "$NOTICES/pub" > /dev/null &&
        "$SIGN_UPDATE" new-notice-key "$NOTICES/other-secret" "$NOTICES/other-pub" > /dev/null || return
    while read -r name version key; do
        "$SIGN_UPDATE" pack build/system.sparse "$NOTICES/packed" "$version" abc 2000000000 > /dev/null &&
            "$SIGN_UPDATE" --secret-stdin sign "$UPDATE_KEYS/test.key" "$NOTICES/packed" "$NOTICES/signed" <<< "only for this test run" > /dev/null &&
            TOREN_NOTICE_KEY=$(< "$NOTICES/$key") "$SIGN_UPDATE" sign-notice "$UPDATE_KEYS/test.pub" "$NOTICES/$name" "$NOTICES/signed" > /dev/null || return
        rm "$NOTICES/signed" "$NOTICES/packed"
    done <<< "same 0.0.1 secret
before 0.98.0 secret
newer 0.99.0 secret
forged 0.99.0 other-secret"
    # The notice of one and the head of the other.
    { head -c 36864 "$NOTICES/newer"; tail -c 36864 "$NOTICES/same"; } > "$NOTICES/changed"
}
if grep -qE '^(update-file|update-watch|usb-net) ' <<< "$selected"; then
    mkdir -p "$UPDATE_KEYS"
    cargo build --quiet --locked --release --manifest-path tools/sign-update/Cargo.toml &&
        for key in test other; do
            "$SIGN_UPDATE" --secret-stdin new-key "$UPDATE_KEYS/$key.key" "$UPDATE_KEYS/$key.pub" \
                <<< "only for this test run" >/dev/null || exit 2
        done &&
        make --no-print-directory TEST_UPDATE_KEY="$UPDATE_KEYS/test.pub" TEST_UPDATER="$TEST_UPDATER" test-updater &&
        make_notices &&
        make --no-print-directory TEST_UPDATE_KEY="$UPDATE_KEYS/other.pub" TEST_NOTICE_KEY="$NOTICES/pub" TEST_UPDATER="$NEXT_UPDATER" TEST_UPDATE_CHECK="$NEXT_CHECK" TEST_FILES="$TEST_FILES" test-updater &&
        make --no-print-directory TEST_UPDATE_KEY="$UPDATE_KEYS/test.pub" TEST_NOTICE_KEY="$NOTICES/pub" TEST_UPDATE_CHECK="$TEST_UPDATE_CHECK" test-updater ||
        { echo "The test's \`updater\` or the signing tool failed to build." >&2; exit 2; }
fi
if grep -qE '^(usb-net|network-time) ' <<< "$selected"; then
    linux_programs "$LINUX_NETWORK" <<< "linux-network network static"
fi
if grep -q '^linux-\(programs\|libraries\|typing\) ' <<< "$selected"; then
    linux_programs "$LINUX_PROGRAMS" <<< "linux-hello hello static
linux-hello-pie hello pie
linux-edges edges static
linux-lines lines pie
linux-disk disk static
linux-full full static
linux-many-files many_files static
linux-threads threads static
linux-signals signals static
linux-vectors vectors static
linux-code32 code32 static
linux-memory memory static
linux-shared shared static
linux-other-memory other_memory static
linux-memfd memfd static
linux-shm shm static
linux-clock clock static
linux-terminal terminal static"
    # One with this system's glibc, and the loader and the libraries that it needs.
    rm -rf "$LINUX_DISK"
    mkdir -p "$LINUX_DISK"
    rustc --edition=2024 -O --target x86_64-unknown-linux-gnu -C strip=symbols \
        -o "$LINUX_DISK/loading" linux/tests/programs/loading.rs ||
        { echo "The dynamically linked Linux test program failed to build." >&2; exit 2; }
    ldd "$LINUX_DISK/loading" | grep -o '/[^ :]*' | while read -r library; do cp -L "$library" "$LINUX_DISK/"; done
fi
# And for `linux-shell`: programs that start others, and BusyBox as the shell. It is GPL software, only run here.
LINUX_SHELL=$OUT/linux-shell-disk
LINUX_APPS=$OUT/linux-shell-apps
if grep -qE '^(linux-shell|linux-confine|linux-filter) ' <<< "$selected"; then
    rm -rf "$LINUX_SHELL"
    linux_programs "$LINUX_SHELL/bin" <<< "linux-processes processes static
linux-pipes pipes pie
linux-locks locks static
linux-turns turns static
linux-sockets sockets static
linux-timers timers static
linux-names names static
linux-passing passing static
linux-long long static
linux-watching watching static
linux-packets packets static
linux-asking asking static
linux-stopping stopping static
linux-later later static
linux-greedy greedy static
linux-namespaces namespaces static
linux-helper helper static
linux-locked-in locked_in static
linux-filtered filtered static"
    cp tests/linux_shell.sh "$LINUX_SHELL/script"
    mkdir -p "$LINUX_SHELL/usr/bin"
    cp /usr/bin/busybox "$LINUX_SHELL/usr/bin/" ||
        { echo "BusyBox is missing (apt install busybox-static)." >&2; exit 2; }
    printf '#!/usr/bin/busybox sh\necho "$0 got $#: $*"\n' > "$LINUX_SHELL/bin/hello-script"
    chmod +x "$LINUX_SHELL/bin/hello-script"
    # An app as `apps install` leaves it, with a runtime.
    rm -rf "$LINUX_APPS"
    app=$LINUX_APPS/linux/org.example.locked/1 runtime=$LINUX_APPS/runtimes/org.example.Platform/1/1
    mkdir -p "$app/files/bin" "$app/files/share" "$runtime/files/etc"
    printf '[Application]\nname=org.example.locked\nruntime=org.example.Platform/x86_64/1\ncommand=locked-in\n' > "$app/metadata"
    cp "$LINUX_SHELL/bin/linux-locked-in" "$app/files/bin/locked-in"
    echo "of the app" > "$app/files/share/text"
    echo "the runtime" > "$runtime/files/etc/platform"
    app=$LINUX_APPS/linux/org.example.fetcher/1
    mkdir -p "$app/files/bin"
    printf '[Application]\nname=org.example.fetcher\nruntime=org.example.Platform/x86_64/1\ncommand=busybox\n\n[Context]\nfilesystems=xdg-download;\n' > "$app/metadata"
    cp /usr/bin/busybox "$app/files/bin/"
fi
# And for `linux-wine`: a Windows program, built with Rust's own linker, and the Wine of this computer. It is LGPL
# software, only run here.
LINUX_WINE=$OUT/linux-wine-disk
if grep -q '^linux-wine ' <<< "$selected"; then
    rm -rf "$LINUX_WINE"
    rustc --edition=2024 -O --target x86_64-pc-windows-msvc -C panic=abort -C linker=rust-lld \
        -C link-arg=/entry:start -C link-arg=/nodefaultlib -o "$OUT/windows.exe" linux/tests/programs/windows.rs ||
        { echo "The Windows test program failed to build (rustup target add x86_64-pc-windows-msvc)." >&2; exit 2; }
    python3 -I tests/wine_files.py "$LINUX_WINE" "$OUT/windows.exe" ||
        { echo "Wine is missing (apt install wine64)." >&2; exit 2; }
fi
# And for `linux-windows` and `linux-many-windows`: a program that opens windows, and one of Weston's.
LINUX_WINDOWS=$OUT/linux-windows-disk
if grep -qE '^linux-(many-)?windows ' <<< "$selected"; then
    rm -rf "$LINUX_WINDOWS"
    linux_programs "$OUT" <<< "linux-window window static"
    python3 -I tests/window_files.py "$LINUX_WINDOWS" "$OUT/linux-window" weston-simple-shm ||
        { echo "weston-simple-shm is missing (apt install weston)." >&2; exit 2; }
fi
# For `linux-windows` also an app in place of Wine, as `apps install` leaves it. The desktop has it make a `C:`, for the first
# Windows program.
LINUX_WINDOWS_APPS=$OUT/linux-windows-apps
if grep -q '^linux-windows ' <<< "$selected"; then
    rm -rf "$LINUX_WINDOWS_APPS"
    runtime=$LINUX_WINDOWS_APPS/runtimes/org.example.Platform/1/1/files/bin
    folder=$LINUX_WINDOWS_APPS/linux/org.winehq.Wine/7
    mkdir -p "$runtime" "$folder/files/bin"
    linux_programs "$OUT" <<< "linux-first-drive first_drive static"
    cp "$OUT/linux-first-drive" "$runtime/sh"
    cp "$OUT/linux-first-drive" "$folder/files/bin/wine"
    printf '[Application]\nname=org.winehq.Wine\nruntime=org.example.Platform/x86_64/1\ncommand=wine\n[Context]\nshared=network;\nsockets=wayland;pulseaudio;\n' > "$folder/metadata"
fi
# And for `driver-vm-sound-linux-*`: a program of PulseAudio, which is LGPL software and only run here, and the tone at another
# rate than Toren's.
LINUX_SOUND=$OUT/linux-sound-disk
LINUX_SOUND_APPS=$OUT/linux-sound-apps
if grep -q '^driver-vm-sound-linux-' <<< "$selected"; then
    rm -rf "$LINUX_SOUND"
    python3 -I tests/window_files.py "$LINUX_SOUND" paplay &&
        python3 -I tools/driver-vm/sound-tone.py write "$LINUX_SOUND/tone.wav" 6 44100 ||
        { echo "paplay is missing (apt install pulseaudio-utils)." >&2; exit 2; }
    # Three apps with it, as `apps install` leaves them. The first does not ask for sound, and the user refuses it to another.
    rm -rf "$LINUX_SOUND_APPS"
    runtime=$LINUX_SOUND_APPS/runtimes/org.example.Platform/1/1/files
    mkdir -p "$runtime/lib"
    cp -r "$LINUX_SOUND/lib/." "$LINUX_SOUND/usr/lib/." "$runtime/lib"
    cp -r "$LINUX_SOUND/lib64" "$runtime/lib64"
    for app in loud silent refused; do
        folder=$LINUX_SOUND_APPS/linux/org.example.$app/1
        mkdir -p "$folder/files/bin"
        cp "$LINUX_SOUND/bin/paplay" "$folder/files/bin"
        cp "$LINUX_SOUND/tone.wav" "$folder/files"
        [ "$app" != refused ] || python3 -I tools/driver-vm/sound-tone.py write "$folder/files/tone.wav" 2 44100
        printf '[Application]\nname=org.example.%s\nruntime=org.example.Platform/x86_64/1\ncommand=paplay\n[Context]\nsockets=wayland;%s\n' \
            "$app" "$([ "$app" = silent ] || echo 'pulseaudio;')" > "$folder/metadata"
    done
fi
# And for `linux-gtk`: a program with this system's GTK 4, which is LGPL software and only run here, and its terminal `foot`
# with a program to run in it.
LINUX_GTK=$OUT/linux-gtk-disk
if grep -q '^linux-gtk ' <<< "$selected"; then
    rm -rf "$LINUX_GTK"
    # Without the packages with the libraries' header files there are only the names with versions.
    rustc --edition=2024 -O --target x86_64-unknown-linux-gnu -C strip=symbols -o "$OUT/linux-gtk" \
        -C link-args="-l:libgtk-4.so.1 -l:libgobject-2.0.so.0 -l:libglib-2.0.so.0" linux/tests/programs/gtk.rs &&
        rustc --edition=2024 -O --target x86_64-unknown-linux-musl -C strip=symbols -o "$OUT/linux-colours" \
            linux/tests/programs/colours.rs &&
        python3 -I tests/window_files.py "$LINUX_GTK" "$OUT/linux-gtk" foot "$OUT/linux-colours" ||
        { echo "GTK 4, its font or foot is missing (apt install libgtk-4-1 fonts-dejavu-core foot)." >&2; exit 2; }
fi

LARGE_INSTALLER=$OUT/large-installer
if grep -qE '^install-(nvme|virtio) ' <<< "$selected"; then
    make --no-print-directory TEST_INSTALLER="$LARGE_INSTALLER" test-large-installer > "$OUT/large-installer.log" 2>&1 ||
        { tail -20 "$OUT/large-installer.log" >&2; echo "The test's installer failed to build." >&2; exit 2; }
fi

# The install cases go on with an update (`update_check`), which boots ISOs of its own.
{
    awk '$1 !~ /^update-(file|watch)$/ && $1 !~ /^install-(by-hand|beside)/ {print $5, $6}' <<< "$selected"
    grep -qE '^install-(nvme|plain|virtio) ' <<< "$selected" && echo "update cases"
    grep -qE '^install-(nvme|virtio) ' <<< "$selected" && printf '%s cases\n' update_large update_damaged
    grep -q '^install-ahci ' <<< "$selected" && printf '%s cases\n' update_cancel update_refused
} | sort -u | while read -r v k; do make_iso "$v" "$k"; done

# The installed-disk cases also read the encrypted pool back from the host with
# tfs-recovery (the 0.6 recovery tool): built once here, not per case.
TFS_RECOVERY=
if grep -qE '^install-(virtio|ahci|nvme) ' <<< "$selected"; then
    cargo build --quiet --locked --release --manifest-path tfs-recovery/Cargo.toml ||
        { echo "tfs-recovery failed to build." >&2; exit 2; }
    TFS_RECOVERY=$PWD/tfs-recovery/target/release/tfs-recovery
fi

# One case. If QEMU itself crashed on the host (SIGABRT: code 134, SIGSEGV:
# code 139), in the case's own boot or its first one, the guest was never
# judged: run the case once more, and say so in its verdict. The first
# attempt's files stay in build/test/<case>.crash1/. Seen in CI with
# Ubuntu's QEMU 8.2.2 under multi-threaded TCG, before the guest did any
# DMA (DOS-192 #389, DOS-194 #403; upstream QEMU issue 2220, closed without
# a fix). Every check the retry runs is the same; a second crash fails.
run_case() {
    local name=$1 rc first_boot
    run_case_once "$@"
    read -r rc first_boot < "$OUT/$name.rc" 2>/dev/null || return 0
    case " $rc $first_boot " in
        *" 134 "*|*" 139 "*) ;;
        *) return 0 ;;
    esac
    local keep="$OUT/$name.crash1"
    rm -rf "$keep" && mkdir -p "$keep"
    local f
    # Only this case's logs: `$name-*` would also match other cases
    # (tfs-disk, tfs-disk-ahci). Disk images are made afresh by the case.
    # Sockets (monitor, QMP) are not logs: removed, not kept.
    for f in "$OUT/$name".* "$OUT/$name"-boot1.*; do
        if [[ -S "$f" ]]; then
            rm -f "$f"
        elif [[ -e "$f" && "$f" != "$keep" ]]; then
            mv "$f" "$keep/"
        fi
    done
    run_case_once "$@"
    # The verdict stays the retry's own; the note says it was a retry.
    local n verdict secs
    IFS='|' read -r n verdict secs < "$OUT/$name.result"
    echo "$n|$verdict|$secs|retried: QEMU crashed, code $rc/$first_boot" > "$OUT/$name.result"
}

export -f untouched_sum run_case_once run_case update_file_case update_watch_case install_by_hand_case log_issues_case install_beside_case install_disks_case install_partitions_case tfs_recovery_check extra_boot installed_sum same_files update_check update_refuses menu_of new_system new_selector
export TEST_FILES TEST_UPDATE_CHECK NEXT_CHECK TEST_SHELL NOTICES ISO_ROOT TFS_RECOVERY SIGN_UPDATE UPDATE_KEYS TEST_UPDATER NEXT_UPDATER LINUX_PROGRAMS LINUX_DISK LINUX_SHELL LINUX_APPS LINUX_WINE LINUX_WINDOWS LINUX_WINDOWS_APPS LINUX_GTK LINUX_SOUND LINUX_SOUND_APPS OUT TIMEOUT OVMF ISO KERNEL KERNEL_SELFTEST KERNEL_CASES KERNEL_INSTALLED SELFTESTS VIRTUAL_GUEST VIRTUAL_GUEST_ACCEL
# Keep the timer and 20-vCPU parking cases away from the parallel batch.
# DOS-192: the parking case has aborted in QEMU's host RAM code under load.
# Keep the vCPU count and accelerator, and propagate any repeat abort.
awk '$1 !~ /^(timer-|parked-bios-smp20$|core-threads-)/' <<< "$selected" | xargs -r -P "$JOBS" -L 1 bash -c 'run_case "$@"' _
awk '$1 ~ /^(timer-|parked-bios-smp20$|core-threads-)/' <<< "$selected" | xargs -r -P 1 -L 1 bash -c 'run_case "$@"' _

fail=0
echo
echo "Test cases ($(git describe --always --dirty 2>/dev/null || echo "no commit")):"
while read -r name _; do
    # A case whose files could not be made never starts, and leaves no result.
    if ! IFS='|' read -r n verdict secs note 2>/dev/null < "$OUT/$name.result"; then
        n=$name verdict="FAIL (did not start)" secs=0 note=
        tail -n 5 "$OUT/$name"-*.log 2>/dev/null | sed 's/^/      /'
    fi
    printf '  %-24s %-28s %3s s%s\n' "$n" "$verdict" "$secs" "${note:+  [$note]}"
    if [[ -n "$note" && -n "${GITHUB_ACTIONS:-}" ]]; then
        echo "::warning::$n: $note (first attempt in build/test/$n.crash1/)"
    fi
    if [ "$verdict" != OK ]; then
        fail=1
        # Every failed check (`fail` or `FAIL`, as `user_shell` writes it),
        # then the last lines (DOS-193).
        { grep -aE '^TEST: .* (fail|FAIL)' "$OUT/$name.log"; grep -a '^TEST: ' "$OUT/$name.log" | tail -5; } | awk '!seen[$0]++' | sed 's/^/      /'
        case "$name" in
            ahci-driver)
                echo "      -- AHCI driver serial output --"
                grep -a '^ahci:' "$OUT/$name.log" | tail -45 | sed 's/^/      /'
                ;;
            nvme-driver)
                echo "      -- NVMe driver serial output --"
                grep -a '^nvme:' "$OUT/$name.log" | tail -45 | sed 's/^/      /'
                ;;
            tfs-disk|tfs-disk-ahci|tfs-disk-gpt)
                echo "      -- the disk in the first boot --"
                grep -aE '^(virtio-blk:|part-server:|Disk:|tfs-server:)' "$OUT/$name-boot1.log" | tail -45 | sed 's/^/      /'
                ;;
            sdhci-driver)
                echo "      -- SD driver serial output --"
                grep -a '^sdhci:' "$OUT/$name.log" | tail -45 | sed 's/^/      /'
                ;;
            virtio-blk-driver)
                echo "      -- virtio-blk driver output --"
                grep -a '^virtio-blk:' "$OUT/$name.log" | tail -45 | sed 's/^/      /'
                ;;
            *-nvme)
                echo "      -- disk start and NVMe driver output --"
                grep -aE '^(nvme:|ahci:|Disk:|PCI|tfs-server:|fsread)' "$OUT/$name.log" | tail -45 | sed 's/^/      /'
                ;;
            usb-net|network-time)
                echo "      -- network output --"
                grep -aE '^(xhci-driver:|net-service:|Clock:|10\.)' "$OUT/$name.log" | tail -45 | sed 's/^/      /'
                sed 's/^/      /' "$OUT/$name.input"
                ;;
            linux-programs|linux-libraries|linux-typing|linux-shell|linux-confine|linux-filter|linux-wine|linux-windows|linux-many-windows|linux-gtk|memory-full)
                echo "      -- What each program printed --"
                sed 's/^/      /' "$OUT/$name.input"
                ;;
            xhci-driver*|usb-keyboard-boot|usb-keyboard-shell|usb-hub-shell|usb-stall-shell|usb-hardware-log|usb-log-save|hwtest-*)
                echo "      -- xHCI driver serial output --"
                grep -aE '^(hw |xhci-driver:|USB probe:|Log |Process |part-server:|fsread:)' "$OUT/$name.log" | tail -45 | sed 's/^/      /'
                if [ -s "$OUT/$name.input" ]; then
                    echo "      -- xHCI input fixture --"
                    sed 's/^/      /' "$OUT/$name.input"
                fi
                ;;
        esac
        # No test line at all (e.g. triple fault: QEMU code 0 with -no-reboot):
        # show the end of the serial console and QEMU's own log (resets with
        # register dump, guest errors), so the failure can be understood
        # straight from the CI log. Artifacts can't always be downloaded.
        # What a self-test that failed said of it: `TEST: <its id> ...`.
        sed -n 's/^TEST: selftest \([a-z0-9_]*\) fail.*/\1/p' "$OUT/$name.log" | sort -u | while read -r id; do
            grep -a "^TEST: $id " "$OUT/$name.log" | tail -5 | sed 's/^/      /'
        done
        # An unexpected exception in the kernel: show the registers (`exception_regs`).
        grep -a '^TEST: exception_regs' "$OUT/$name.log" | sed 's/^/      /'
        case $verdict in
            OK|FAIL) ;;
            *)
                echo "      -- serial console (last 40 lines) --"
                tail -n 40 "$OUT/$name.log" 2>/dev/null | sed 's/^/      /'
                if [ -s "$OUT/$name.hang" ]; then
                    echo "      -- cores at the timeout (RIP, function) --"
                    sed 's/^/      /' "$OUT/$name.hang"
                fi
                if [ -s "$OUT/$name.stderr" ]; then
                    sed 's/^/      /' "$OUT/$name.stderr"
                fi
                echo "      -- QEMU -d cpu_reset,guest_errors (last 80 lines) --"
                tail -n 80 "$OUT/$name.qemu.log" 2>/dev/null | sed 's/^/      /'
                # With `int`: the exception chain (e.g. "check_exception old: 0xe new 0xd").
                grep -a -n 'check_exception\|Triple fault' "$OUT/$name.qemu.log" 2>/dev/null | tail -n 20 | sed 's/^/      /'
                ;;
        esac
    fi
done <<< "$selected"

# The prototype runs separately from the release kernel resource budget.
if [ "$VIRTUAL_GUEST" = 1 ]; then
    exit "$fail"
fi

# ---- JSON ----
for log in json-bios release-json-bios; do
    if [ -f "$OUT/$log.log" ]; then
        echo
        echo "JSON output (--json), $log:"
        python3 -I tests/check_json.py "$OUT/$log.log" || fail=1
    fi
done

# ---- Resource budget ----
# The measurement (tests/measure.sh) is saved in $OUT/metrics.txt, which
# tests/metrics.py adds to the history.
tests/measure.sh "$KERNEL" "$KERNEL_SELFTEST" "$OUT" > "$OUT/metrics.txt"
m() { awk -v k="$1" '$1==k && $2!="-" { print $2 }' "$OUT/metrics.txt"; }
kernel_kib=$(m kernel_kib)
text_kib=$(m text_kib)
rodata_kib=$(m rodata_kib)
data_kib=$(m data_kib)
bss_kib=$(m bss_kib)
ram_kib=$(m ram_used_kib)
ram_kernel_kib=$(m ram_kernel_kib)
page_tables_kib=$(m page_tables_kib)
ram_iommu_kib=$(m ram_iommu_kib)
heap_kib=$(m heap_kib)
ram_per_cpu_kib=$(m ram_per_cpu_kib)
per_thread_bytes=$(m ram_per_thread_b)
kernel_selftest_kib=$(m kernel_selftest_kib)
ipc_same=$(m ipc_same_best_us)
ipc_same_mean=$(m ipc_same_mean_us)
ipc_cross=$(m ipc_cross_best_us)
ipc_cross_mean=$(m ipc_cross_mean_us)
lat_avg=$(m irq_latency_avg)
lat_max=$(m irq_latency_max)

echo
echo "Resources (compared with the previous version, see $BUDGET):"
# tests/budget.txt: name previous soft hard. "-" = no limit (measurement only).
# Over the soft limit: warning, needs a justification. Over the hard limit: fail.
check_budget() {
    local key=$1 value=$2 unit=$3 prev soft hard
    read -r prev soft hard < <(awk -v k="$key" '$1==k { print $2, $3, $4 }' "$BUDGET")
    if [ -z "$value" ]; then
        printf '  %-18s %10s\n' "$key" "not measured"
        return
    fi
    local status=OK limits=""
    [ -n "$soft" ] && [ "$soft" != - ] && limits="soft $soft"
    [ -n "$hard" ] && [ "$hard" != - ] && limits="$limits${limits:+, }hard $hard"
    if [ -n "$hard" ] && [ "$hard" != - ] && [ "$value" -gt "$hard" ]; then
        status="OVER HARD LIMIT"; fail=1
    elif [ -n "$soft" ] && [ "$soft" != - ] && [ "$value" -gt "$soft" ]; then
        status="WARNING: over soft limit, justify in the changelog"
        [ -n "${GITHUB_ACTIONS:-}" ] && echo "::warning title=Resource budget::$key=$value $unit over soft limit $soft"
    fi
    local cmp=""
    if [ -n "$prev" ] && [ "$prev" != - ]; then cmp=$(printf '(previous: %s, %+d)' "$prev" $((value - prev))); fi
    printf '  %-18s %7s %-5s %-22s %-22s %s\n' "$key" "$value" "$unit" "$cmp" "${limits:+[$limits]}" "$status"
}
check_budget kernel_kib "$kernel_kib" KiB
check_budget text_kib "$text_kib" KiB
check_budget rodata_kib "$rodata_kib" KiB
check_budget data_kib "$data_kib" KiB
check_budget bss_kib "$bss_kib" KiB
check_budget ram_used_kib "$ram_kib" KiB
check_budget ram_kernel_kib "$ram_kernel_kib" KiB
check_budget page_tables_kib "$page_tables_kib" KiB
check_budget ram_iommu_kib "$ram_iommu_kib" KiB
check_budget heap_kib "$heap_kib" KiB
check_budget ram_per_cpu_kib "$ram_per_cpu_kib" KiB
check_budget ram_per_thread_b "$per_thread_bytes" B
# Information only: the self-test kernel (never shipped, see "Three kernels").
[ -n "$kernel_selftest_kib" ] && printf '  %-18s %7s KiB   self-test kernel, information only\n' "kernel_selftest" "$kernel_selftest_kib"
# Information only, no limit: TCG (QEMU without KVM) gives noisy timings.
if [ -n "$ipc_same" ]; then
    printf '  %-18s %7s µs (same core, mean %s), %s µs (across cores, mean %s); fastest batch of 200, information only\n' \
        "ipc_roundtrip" "$ipc_same" "$ipc_same_mean" "${ipc_cross:--}" "${ipc_cross_mean:--}"
fi
if [ -n "$lat_avg" ]; then
    printf '  %-18s %7s µs (mean), %s µs (max), information only\n' "irq_latency" "$lat_avg" "$lat_max"
fi

echo
if [ $fail -eq 0 ]; then echo "All tests passed."; else echo "Tests failed. Logs: $OUT/"; fi
exit $fail
