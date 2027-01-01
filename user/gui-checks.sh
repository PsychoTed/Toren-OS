#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# The GUI checks of the user workflow (.github/workflows/user.yml): builds each ISO variant and
# runs user/check-gui-control.py against it in QEMU.
#
#   user/gui-checks.sh            every group, one after the other
#   user/gui-checks.sh GROUP...   only these groups
#   user/gui-checks.sh --groups   prints the groups, as the workflow's job matrix writes them
#
# A group builds everything it needs and depends on no other group, so CI runs each in a job of
# its own. Inside a group the order matters (checks reuse the ISO and the settings disk of the
# lines above) and the checks run one at a time: several measure time. The workflow's `user` job
# checks that the matrix names exactly these groups, so a new one cannot be left out of CI.
#
# Needs: qemu-system-x86 xorriso mtools dosfstools ovmf.
set -euo pipefail
cd "$(dirname "$0")/.."

GROUPS_ALL=(wallpaper desktop windows boot trace)
ISO=build/toren-x86_64.iso
# The checks type in the shell, so that is what an ISO starts, except in the group `boot`.
export TEXT_FIRST=1

# The checks' frame dumps go to memory: QEMU writes a dump in its main loop and answers nothing
# meanwhile, so a disk still busy with the ISO build can stall it past a check's 3 s limit.
if [ -w /dev/shm ]; then frames=/dev/shm; else frames=${TMPDIR:-/tmp}; fi

# One check, with its time in the log.
check() {
    local start=$SECONDS
    TMPDIR=$frames python3 user/check-gui-control.py "$@"
    echo "gui-checks: passed in $((SECONDS - start)) s: $*"
}

# Every group but `wallpaper`: the existing pixel fixtures use solid Toren Night.
no_wallpaper() { export USER_CARGO_FLAGS=--no-default-features; }

new_disk() { rm -f "$1" && truncate -s 64M "$1"; }

# limine.conf with a screen resolution in every boot entry.
at_resolution() { sed "s|^    path: boot():/boot/kernel\$|&\n    resolution: $1x32|" limine.conf; }

# limine.conf that boots the desktop entry.
gui_config() { { echo 'default_entry: 1'; cat limine.conf; } > build/limine-gui.conf; }

# The default desktop with its wallpaper.
group_wallpaper() {
    make iso
    stat -c 'Default ISO: %s bytes' $ISO
    check $ISO --test-wallpaper
    at_resolution 1280x800 > build/limine-glass.conf
    make iso LIMINE_CONFIG=build/limine-glass.conf ISO=build/toren-glass.iso
    check build/toren-glass.iso --test-glass --screen 1280x800
    # GUI-097: the wallpaper on a 4K (BIOS) and an 8K (UEFI) screen.
    at_resolution 3840x2160 > build/limine-4k.conf
    at_resolution 7680x4320 > build/limine-8k.conf
    make iso LIMINE_CONFIG=build/limine-4k.conf ISO=build/toren-4k.iso
    check build/toren-4k.iso --test-wallpaper --screen 3840x2160
    make iso LIMINE_CONFIG=build/limine-8k.conf ISO=build/toren-8k.iso
    check build/toren-8k.iso --test-wallpaper --screen 7680x4320 --uefi /usr/share/ovmf/OVMF.fd
    make iso USER_FEATURES=image-decoder/test-timeout
    check $ISO --test-wallpaper-timeout
}

# Panel, settings, window management, launcher, scale and power actions.
group_desktop() {
    no_wallpaper
    make iso USER_FEATURES=shell/test-theme-reader,theme-reader/test-reader
    new_disk build/reader-test.raw
    check $ISO --test-settings reader --settings-disk build/reader-test.raw
    make iso
    stat -c 'ISO without wallpaper: %s bytes' $ISO
    check $ISO --test-desktop-panel
    new_disk build/settings-test.raw
    check $ISO --test-settings save --settings-disk build/settings-test.raw
    check $ISO --test-settings persisted --settings-disk build/settings-test.raw
    check $ISO --test-window-management
    check $ISO --test-launcher
    check $ISO --test-scale 150
    check $ISO --test-power-action apps-restart
    check $ISO --test-power-action sak-off
}

# The terminal's and the two demo clients' windows: contents, close and resize.
group_windows() {
    no_wallpaper
    make iso
    check $ISO --test-terminal-resize
    check $ISO
    check $ISO --test-close
    make iso USER_FEATURES=gui-control-client/test-resize
    check $ISO --test-resize
    check $ISO --test-close-resize
}

# Booting straight into the desktop, with services missing and from USB; failure limits.
group_boot() {
    no_wallpaper
    mkdir -p build
    gui_config
    make iso LIMINE_CONFIG=build/limine-gui.conf ISO=build/toren-gui.iso
    check build/toren-gui.iso --gui-boot
    TFS_UNLOCK_TEST_POOL="$PWD/build/boot-picture-pool.raw" cargo test --locked --quiet --manifest-path user/Cargo.toml \
        -p tfs-server write_unlock_test_pool -- --ignored
    TMPDIR=$frames python3 tests/boot_picture.py build/toren-gui.iso build/boot-picture-pool.raw
    sed 's/keymap=us gui-desktop/keymap=se gui-desktop/' build/limine-gui.conf > build/limine-gui-se.conf
    make iso LIMINE_CONFIG=build/limine-gui-se.conf ISO=build/toren-gui.iso
    check build/toren-gui.iso --gui-boot --swedish-keymap
    sed '/\/tfs-server$/d' build/limine-gui.conf > build/limine-gui-no-tfs.conf
    make iso LIMINE_CONFIG=build/limine-gui-no-tfs.conf ISO=build/toren-gui.iso
    check build/toren-gui.iso --gui-boot-no-tfs
    sed '/\/gui-control-server$/d' build/limine-gui.conf > build/limine-gui-missing.conf
    make iso LIMINE_CONFIG=build/limine-gui-missing.conf ISO=build/toren-gui.iso
    check build/toren-gui.iso --test-boot-fallback
    TMPDIR=$frames python3 tests/boot_picture.py --no-desktop build/toren-gui.iso
    sed -i 's/gui-desktop$/gui-demo/' build/limine-gui.conf
    make iso LIMINE_CONFIG=build/limine-gui.conf ISO=build/toren-gui.iso
    check build/toren-gui.iso --test-boot-entry
    { echo 'default_entry: 1'; sed 's/gui-desktop$/gui-demo nops2/' limine.conf; } > build/limine-gui-usb.conf
    make iso USER_FEATURES=gui-control-server/test-trace LIMINE_CONFIG=build/limine-gui-usb.conf ISO=build/toren-gui-usb.iso
    check build/toren-gui-usb.iso --test-boot-usb
    # Keyboard, mouse and desktop with the device behind an IOMMU (ADR-0062).
    check build/toren-gui-usb.iso --test-boot-usb --iommu
    make iso USER_FEATURES=gui-control-server/test-launcher-start-failure
    check $ISO --test-launcher-start-failure
    make iso USER_FEATURES=gui-control-server/test-budget,gui-control-client/test-budget
    check $ISO --test-budget
}

# Secure attention with the compositor's trace, and the stored desktop layout.
group_trace() {
    no_wallpaper
    make iso USER_FEATURES=gui-control-server/test-trace
    check $ISO --test-trace
    check $ISO --test-launcher-sak
    check $ISO --test-launcher-focus
    # The desktop dies while it asks about a change of a disk (ADR-0078).
    make iso USER_FEATURES=gui-control-server/test-trace,disk-manager/test-guard APP_FEATURES="$(python3 -I tools/app-ci.py features .)" \
        ISO=build/toren-disks.iso
    python3 apps/check-disks.py build/toren-disks.iso desktop
    make iso USER_FEATURES=gui-control-server/test-clock-layout
    new_disk build/settings-test.raw
    check $ISO --test-settings clock-save --settings-disk build/settings-test.raw
    check $ISO --test-settings clock-persisted --settings-disk build/settings-test.raw
    check $ISO --test-settings apps-save --settings-disk build/settings-test.raw
    check $ISO --test-settings apps-persisted --settings-disk build/settings-test.raw
    # A layout stored for a larger output: restored clamped on screen.
    new_disk build/layout-test.raw
    make iso USER_FEATURES=gui-control-server/test-layout-seed ISO=build/toren-layout-seed.iso
    check build/toren-layout-seed.iso --test-settings layout-seed --settings-disk build/layout-test.raw
    check $ISO --test-settings layout-clamped --settings-disk build/layout-test.raw
    make iso USER_FEATURES=settings-server/test-corrupt,gui-control-server/test-settings-desktop
    check $ISO --test-settings corrupt --settings-disk build/settings-test.raw
}

# A group function missing from GROUPS_ALL would never run.
defined=$(compgen -A function group_ | sed 's/^group_//' | sort)
listed=$(printf '%s\n' "${GROUPS_ALL[@]}" | sort)
[ "$defined" = "$listed" ] || { echo "gui-checks: GROUPS_ALL does not name exactly the group_* functions." >&2; exit 2; }

if [ "${1:-}" = --groups ]; then
    joined=$(printf ', %s' "${GROUPS_ALL[@]}")
    echo "[${joined#, }]"
    exit 0
fi
[ $# -gt 0 ] || set -- "${GROUPS_ALL[@]}"
for group in "$@"; do
    [[ " ${GROUPS_ALL[*]} " == *" $group "* ]] || { echo "gui-checks: no group '$group' (${GROUPS_ALL[*]})." >&2; exit 2; }
done
mkdir -p build
for group in "$@"; do
    # A subshell: exported build flags stay in their group. Not in a condition, where `set -e` is off.
    ( "group_$group" )
done
echo "gui-checks: all checks passed: $*"
