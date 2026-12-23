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
LIMINE_DIR=${LIMINE_DIR:-vendor/limine}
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
user-shell          el1 4 user_shell         release
user-shell-el2      el2 4 user_shell         release
tfs-ram             el1 4 tfs                release
json                el1 4 json               release
reboot              el1 4 reboot             release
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

run_case() {
    local name=$1 level=$2 cores=$3 value=$4 kernel=$5 dir=kernel/target img="$OUT/$1.img" log="$OUT/$1.log" machine code why= module modules=()
    local cmdline="test=$value boottrace"
    [ "$kernel" = selftest ] && dir=kernel/target/selftest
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
    timeout "$TIMEOUT" qemu-system-aarch64 -M "$machine" -cpu cortex-a76 -smp "$cores" -m 1G -bios "$AAVMF" \
        -drive "file=$img,format=raw,if=virtio" -nic none -device ramfb -display none -no-reboot \
        -semihosting -serial "file:$log.raw" -monitor none > "$OUT/$name.qemu.log" 2>&1
    code=$?
    rm -f "$img"
    tr -d '\r' < "$log.raw" > "$log"; rm -f "$log.raw"
    grep -qx "Boot: EL${level#el}, .*" "$log" || why="did not run at ${level^^}"
    grep -q '^TEST: boot_stacks pass' "$log" || why="boot_stacks"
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
    if [ -n "$why" ]; then
        echo "FAIL     $name ($why)"
        # QEMU's own messages first: one that did not start has written nothing else.
        tail -n 40 "$OUT/$name.qemu.log" "$log" | sed 's/^/    | /'
        return 1
    fi
    echo "OK       $name"
}

export -f run_case check_selftests
export AAVMF LIMINE_DIR TIMEOUT USER_DIR TARGET OUT KNOWN
awk -v f="$FILTER" 'NF && index($1, f)' <<< "$CASES" > "$OUT/cases"
[ -s "$OUT/cases" ] || { echo "No case matches '$FILTER'." >&2; exit 2; }
if xargs -P "$JOBS" -L 1 bash -c 'run_case "$@"' _ < "$OUT/cases"; then
    echo "All $(wc -l < "$OUT/cases") aarch64 cases passed."
else
    echo "At least one aarch64 case failed (logs in $OUT)." >&2
    exit 1
fi
