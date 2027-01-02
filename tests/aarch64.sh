#!/usr/bin/env bash
# Boots the aarch64 kernel in QEMU's `virt` machine (docs/AARCH64.md): make test-arm.
#
# The machine is set up like a Raspberry Pi 5 where QEMU can: Cortex-A76, GICv2, a device tree
# and no ACPI. The kernel exits QEMU through semihosting: code 16 = pass, 17 = fail; anything
# else (timeout, reboot) is also a failure. Logs end up in build/test-arm/<case>.log.
#
# Environment: AAVMF (UEFI firmware), LIMINE_DIR, USER_DIR (the programs, `make user-arm`), TEST_TIMEOUT (seconds per case), TEST_JOBS
# (QEMU instances in parallel), TEST_FILTER (only cases whose name contains the text).

set -u
cd "$(dirname "$0")/.."

AAVMF=${AAVMF:-/usr/share/qemu-efi-aarch64/QEMU_EFI.fd}
LIMINE_DIR=${LIMINE_DIR:-vendor/limine-12.13.0}
TIMEOUT=${TEST_TIMEOUT:-90}
JOBS=${TEST_JOBS:-$(nproc 2>/dev/null || echo 2)}
FILTER=${TEST_FILTER:-}
USER_DIR=${USER_DIR:-build/arm-user}
TARGET=aarch64-unknown-none-softfloat
OUT=build/test-arm
KNOWN=tests/aarch64-selftests.txt

# name  exception level the firmware runs at  cores  test value on the boot line  kernel
CASES="
boot                el1 4 boot               release
boot-smp8           el1 8 boot               release
boot-el2            el2 4 boot               release
selftest            el1 4 selftest           selftest
selftest-smp1       el1 1 selftest           selftest
selftest-el2        el2 4 selftest           selftest
stress              el1 4 stress             selftest
ap-alloc-fail       el1 4 ap_alloc_fail      selftest
pci-device          el1 4 pci_device         selftest
pci-device-legacy   el1 4 pci_device_legacy  selftest
xhci-driver         el1 4 xhci_driver        selftest
xhci-driver-wrap    el2 4 xhci_driver_wrap   selftest
virtio-blk-driver   el1 4 virtio_blk_driver  selftest
ahci-driver         el1 4 ahci_driver        selftest
nvme-driver         el1 4 nvme_driver        selftest
sdhci-driver        el1 4 sdhci_driver       selftest
tfs-disk-sd         el2 4 tfs_disk           cases
usb-keyboard-shell  el1 4 usb_keyboard_shell cases
usb-hub-shell       el2 4 usb_keyboard_shell cases
user-shell          el1 4 user_shell         cases
user-shell-el2      el2 4 user_shell         cases
tfs-ram             el1 4 tfs                cases
json                el1 4 json               cases
reboot              el1 4 reboot             cases
crash-ud            el1 1 crash:ud           selftest
crash-wx            el1 4 crash:wx           selftest
crash-wx-el2        el2 4 crash:wx           selftest
crash-hhdm          el1 1 crash:hhdm         selftest
crash-relro         el1 1 crash:relro        selftest
crash-nx            el1 1 crash:nx           selftest
crash-null          el1 1 crash:null         selftest
crash-stack         el1 4 crash:stack        selftest
crash-stack-el2     el2 4 crash:stack        selftest
crash-yield-locked  el1 4 crash:yield_locked selftest
crash-double-free   el1 4 crash:double_free  selftest
crash-bad-order     el1 1 crash:bad_order    selftest
crash-switch-state  el1 4 crash:switch_state selftest
crash-panic-smp     el1 4 crash:panic_smp    selftest
crash-panic-smp-el2 el2 4 crash:panic_smp    selftest
release-crash-wx    el1 4 crash:wx           release
"

for f in "$AAVMF" "$LIMINE_DIR/BOOTAA64.EFI" "$USER_DIR/shell"; do
    [ -f "$f" ] || { echo "Missing $f." >&2; exit 2; }
done
rm -rf "$OUT" && mkdir -p "$OUT"

# The self-tests on the kernel: every failure is a known one, and every known one still fails.
check_selftests() {
    local log=$1 total failed known
    # Every test reported. (That none disappears is checked on x86_64, tests/selftests.txt.)
    total=$(grep -cE '^TEST: selftest [a-z0-9_]+ (pass|fail) ms=' "$log")
    grep -qE "^TEST: result (pass|fail) passed=[0-9]+ total=$total\$" "$log" ||
        { echo "not every self-test reported a result ($total did)"; return 1; }
    failed=$(sed -nE 's/^TEST: selftest ([a-z0-9_]+) fail ms=.*/\1/p' "$log" | sort)
    known=$(awk '!/^#/ && NF { print $1 }' "$KNOWN" | sort)
    diff <(echo "$known") <(echo "$failed") > "$log.diff" && return 0
    sed -nE 's/^< (.+)/passes now, remove it from the list: \1/p; s/^> (.+)/fails: \1/p' "$log.diff"
    return 1
}

# The devices of the PCI cases, as in tests/run.sh.
case_devices() {
    local name=$1 scratch="$OUT/$1-disk.raw" foreign="$OUT/$1-foreign.raw"
    case "$name" in
        pci-device)
            devices=(-device pcie-root-port,id=pci-test-port,chassis=1
                -device nec-usb-xhci,bus=pci-test-port,msi=on
                -device e1000e,romfile= -device bochs-display,romfile= -device pcie-root-port,id=pci-timeout-port,chassis=2
                -device qemu-xhci,bus=pci-timeout-port
                -device pcie-root-port,id=pci-storm-port,chassis=3
                -device nec-usb-xhci,bus=pci-storm-port,msi=on) ;;
        pci-device-legacy)
            devices=(-device pcie-root-port,id=pci-test-port
                -device pcie-pci-bridge,bus=pci-test-port,id=legacy-pci
                -device nec-usb-xhci,bus=legacy-pci,addr=1,msi=on) ;;
        xhci-driver*)
            truncate -s 1M "$scratch"
            devices=(-device pcie-root-port,id=xhci-port
                -device nec-usb-xhci,bus=xhci-port,id=xhci,msi=on,p2=4,p3=2
                -device usb-kbd,bus=xhci.0,port=1 -device usb-mouse,bus=xhci.0,port=3
                -drive "if=none,id=usb-test-disk,format=raw,file=$scratch"
                -device usb-storage,bus=xhci.0,port=2,drive=usb-test-disk) ;;
        virtio-blk-driver)
            truncate -s 1M "$scratch"
            printf 'TOREN-VIRTIO-BLK-TEST' | dd of="$scratch" conv=notrunc status=none
            devices=(-device pcie-root-port,id=virtio-port
                -drive "if=none,id=test-disk,format=raw,file=$scratch"
                -device virtio-blk-pci,bus=virtio-port,drive=test-disk,disable-legacy=on,disable-modern=off) ;;
        ahci-driver)
            # A foreign disk (MBR signature), which the driver must not write, then its own.
            truncate -s 1M "$scratch" "$foreign"
            printf '\x55\xaa' | dd of="$foreign" bs=1 seek=510 conv=notrunc status=none
            printf 'TOREN-AHCI-TEST' | dd of="$scratch" conv=notrunc status=none
            devices=(-device ich9-ahci,id=ahci
                -drive "if=none,id=foreign-disk,format=raw,file=$foreign"
                -device ide-hd,bus=ahci.0,drive=foreign-disk
                -drive "if=none,id=test-disk,format=raw,file=$scratch"
                -device ide-hd,bus=ahci.1,drive=test-disk) ;;
        nvme-driver)
            truncate -s 1M "$scratch" "$foreign"
            printf 'TOREN-NVME-TEST' | dd of="$scratch" conv=notrunc status=none
            devices=(-drive "if=none,id=test-disk,format=raw,file=$scratch"
                -device nvme,id=nvme-ctrl,serial=TOREN0001,drive=test-disk
                -drive "if=none,id=unused-disk,format=raw,file=$foreign"
                -device nvme-ns,bus=nvme-ctrl,nsid=2,drive=unused-disk) ;;
        sdhci-driver)
            # Over 2 GB, so that the card counts in sectors. tests/run.sh has a small one.
            truncate -s 4G "$scratch"
            printf 'TOREN-SDHCI-TEST' | dd of="$scratch" conv=notrunc status=none
            devices=(-device sdhci-pci -drive "if=none,id=test-disk,format=raw,file=$scratch"
                -device sd-card,drive=test-disk) ;;
        tfs-disk-sd)
            # A card as tools/pi5-image.sh makes it, with a file system from the build host, on a
            # card larger than the image.
            truncate -s 256M "$foreign"
            cargo run --quiet --locked --release --manifest-path user/Cargo.toml -p tfs-server -- "$foreign" 0 268435456 &&
                python3 -I tests/gpt_disk.py sealed "$scratch" "$foreign" && truncate -s 4G "$scratch"
            rm -f "$foreign"
            devices=(-device sdhci-pci -drive "if=none,id=test-disk,format=raw,file=$scratch"
                -device sd-card,drive=test-disk) ;;
        usb-keyboard-shell)
            devices=(-device pcie-root-port,id=pci-test-port
                -device nec-usb-xhci,bus=pci-test-port,id=xhci,msi=on
                -device usb-kbd,bus=xhci.0,port=1,id=usbkbd
                -device usb-mouse,bus=xhci.0,port=2) ;;
        usb-hub-shell)
            devices=(-device pcie-root-port,id=pci-test-port
                -device nec-usb-xhci,bus=pci-test-port,id=xhci,msi=on
                -device usb-hub,bus=xhci.0,port=1
                -device usb-kbd,bus=xhci.0,port=1.1,id=usbkbd
                -device usb-hub,bus=xhci.0,port=1.3
                -device usb-mouse,bus=xhci.0,port=1.3.2
                -device usb-mouse,bus=xhci.0,port=1.3.3 -device usb-mouse,bus=xhci.0,port=1.3.4
                -device usb-mouse,bus=xhci.0,port=1.3.5 -device usb-mouse,bus=xhci.0,port=1.3.6
                -device usb-mouse,bus=xhci.0,port=1.3.7) ;;
        *)  devices=() ;;
    esac
}

# Run QEMU for the case $1, and wake it now and then.
emulate() {
    local name=$1 emulator
    shift
    "$@" > "$OUT/$name.qemu.log" 2>&1 &
    emulator=$!
    python3 -I tests/wake_qemu.py "$OUT/$name.wake" "$emulator" &
    wait "$emulator"
}

run_case() {
    local name=$1 level=$2 cores=$3 value=$4 kernel=$5 dir=kernel/target img="$OUT/$1.img" log="$OUT/$1.log" machine code why= module modules=() devices qemu input= input_rc=0
    local cmdline="test=$value boottrace"
    [ "$kernel" = selftest ] && dir=kernel/target/selftest
    [ "$kernel" = cases ] && dir=kernel/target/test-cases
    machine=virt,gic-version=2,acpi=off
    [ "$level" = el2 ] && machine+=,virtualization=on
    # The crash cases need no programs. The self-tests measure resource ownership without the
    # desktop's services, as in tests/run.sh.
    case "$value" in
        crash:*) ;;
        *)  for module in "$USER_DIR"/*; do
                [[ "$kernel" = selftest && "${module##*/}" = @(settings-server|net-service) ]] || modules+=("$module")
            done ;;
    esac
    tools/arm-image.sh "$img" "$dir/$TARGET/release/kernel" "$cmdline" "${modules[@]}" ||
        { echo "FAIL     $name (no boot image)"; return 1; }
    case_devices "$name"
    rm -f "$log.raw" "$OUT/$name.mon" "$OUT/$name.wake"
    case "$name" in
        xhci-driver) input=xhci-driver ;;
        usb-*-shell) input=$name ;;
    esac
    if [ -n "$input" ]; then
        python3 -I tests/xhci_input.py "$OUT/$name.mon" "$log.raw" "$input" > "$OUT/$name.input" 2>&1 &
        input=$!
    fi
    # The boot disk is on virtio-mmio, so that PCI holds only what the case puts there.
    qemu=(timeout "$TIMEOUT" qemu-system-aarch64 -M "$machine" -cpu cortex-a76 -smp "$cores" -m 1G -bios "$AAVMF"
        -drive "file=$img,format=raw,if=none,id=boot" -device virtio-blk-device,drive=boot "${devices[@]}" -nic none -device ramfb -display none -no-reboot
        -semihosting)
    # A second monitor, for tests/wake_qemu.py (DOS-372). Not `-qmp`: another thread answers that one, and the main loop sleeps on.
    qemu+=(-chardev "socket,id=wake,path=$OUT/$name.wake,server=on,wait=off" -mon chardev=wake,mode=readline)
    # The first boot writes a file, which the second has to find.
    [ "$value" != tfs_disk ] || emulate "$name" "${qemu[@]}" -serial "file:$OUT/$name-boot1.log" -monitor none
    emulate "$name" "${qemu[@]}" -serial "file:$log.raw" -monitor "unix:$OUT/$name.mon,server,nowait"
    code=$?
    if [ -n "$input" ]; then
        [ "$code" = 16 ] || kill "$input" 2> /dev/null
        wait "$input" || input_rc=$?
    fi
    rm -f "$img" "$OUT/$name.mon" "$OUT/$name.wake"
    tr -d '\r' < "$log.raw" > "$log"; rm -f "$log.raw"
    grep -qx "Boot: EL${level#el}, .*" "$log" || why="did not run at ${level^^}"
    # The driver cases end before the kernel counts its stacks.
    [ "${#devices[@]}" != 0 ] || grep -q '^TEST: boot_stacks pass' "$log" || why="boot_stacks"
    grep -q "^Boot: AP startup done cpus=$cores " "$log" || [ "$value" = ap_alloc_fail ] || why="not $cores cores"
    if [ "$value" = selftest ] || [ "$value" = ap_alloc_fail ]; then
        # Known failures make the kernel's own verdict a fail (code 17).
        [ "$code" = 16 ] || [ "$code" = 17 ] || why="QEMU code $code"
        grep -q '^TEST: leak_check pass' "$log" || why="leak_check"
        # The self-tests that fail are the only error that may be logged.
        ! grep '^TEST: bad_event ' "$log" | grep -qv ' SELFTEST_FINISHED ' || why="event_check"
        [ "$value" = selftest ] || grep -q '^TEST: ap_alloc_check pass' "$log" || why="ap_alloc_check"
        [ -n "$why" ] || why=$(check_selftests "$log")
    elif [ "$value" = reboot ]; then
        # QEMU ends by itself (-no-reboot) when the kernel asks the firmware for a restart.
        [ "$code" = 0 ] || why="QEMU code $code"
        grep -q '^TEST: reboot requested' "$log" || why="no restart was asked for"
        ! grep -q '^TEST: result fail' "$log" || why="result fail"
    elif [ "$code" != 16 ]; then
        why="QEMU code $code"
    fi
    if [ -z "$why" ] && [ "$value" = tfs_disk ]; then
        grep -q '^TEST: tfs_disk phase=write pass' "$OUT/$name-boot1.log" || why="the first boot wrote no file"
        grep -q '^TEST: tfs_disk phase=read pass' "$log" || why="the file is gone after a restart"
        grep -q '^TEST: tfs_disk lsblk pass' "$log" && grep -q 'made for a smaller disk' "$log" || why="lsblk"
    fi
    if [ -z "$why" ] && [ -n "$input" ]; then
        [ "$input_rc" = 0 ] || why="input script: $(tail -n 1 "$OUT/$name.input")"
    fi
    if [ -n "$why" ]; then
        echo "FAIL     $name ($why)"
        # QEMU's own messages first: one that did not start has written nothing else.
        tail -n 40 "$OUT/$name.qemu.log" "$log" | sed 's/^/    | /'
        return 1
    fi
    echo "OK       $name"
}

export -f run_case emulate case_devices check_selftests
export AAVMF LIMINE_DIR TIMEOUT USER_DIR TARGET OUT KNOWN
awk -v f="$FILTER" 'NF && index($1, f)' <<< "$CASES" > "$OUT/cases"
[ -s "$OUT/cases" ] || { echo "No case matches '$FILTER'." >&2; exit 2; }
if xargs -P "$JOBS" -L 1 bash -c 'run_case "$@"' _ < "$OUT/cases"; then
    echo "All $(wc -l < "$OUT/cases") aarch64 cases passed."
else
    echo "At least one aarch64 case failed (logs in $OUT)." >&2
    exit 1
fi
