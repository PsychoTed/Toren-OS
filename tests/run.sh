#!/usr/bin/env bash
# Automated QEMU tests for Toren OS. Run with `make test`.
#
# Each test case boots the same kernel that `make` builds, with `test=<case>`
# on the boot line (see kernel/src/test.rs). The kernel exits QEMU through
# isa-debug-exit: code 33 = pass, 35 = fail. Anything else (timeout, triple
# fault, reboot) is also a failure. Logs end up in build/test/<case>.log.
#
# Afterwards the resource budget in tests/budget.txt is checked.
#
# Environment: OVMF (UEFI firmware), TEST_TIMEOUT (seconds per case),
# TEST_JOBS (QEMU instances in parallel), TEST_FILTER (only run cases whose
# name contains the text).

set -u
cd "$(dirname "$0")/.."

OVMF=${OVMF:-/usr/share/ovmf/OVMF.fd}
TIMEOUT=${TEST_TIMEOUT:-180}
JOBS=${TEST_JOBS:-$(nproc 2>/dev/null || echo 2)}
FILTER=${TEST_FILTER:-}
KERNEL=kernel/target/x86_64-unknown-none/release/kernel
ISO_ROOT=build/iso_root
OUT=build/test
BUDGET=tests/budget.txt

[ -d "$ISO_ROOT" ] || { echo "Missing $ISO_ROOT: run 'make iso' first." >&2; exit 2; }
[ -f "$OVMF" ] || { echo "Missing UEFI firmware $OVMF (set OVMF=...)." >&2; exit 2; }

rm -rf "$OUT" && mkdir -p "$OUT"

# Cases: name  firmware  cpu  cores  test value on the boot line
# -cpu max: all protections (SMEP, SMAP, UMIP, RDRAND). -cpu qemu64: none.
# Cores (-smp): 4 for most, 1 to check that a single core still works,
# 20 for more cores than MAX_CPUS (16): parking, and that bootloader
# memory is then not reclaimed (DOS-015).
CASES="
selftest-bios        bios max    4 selftest
selftest-bios-smp1   bios max    1 selftest
selftest-uefi        uefi max    4 selftest
selftest-bios-qemu64 bios qemu64 1 selftest
selftest-uefi-qemu64 uefi qemu64 2 selftest
stress-bios          bios max    4 stress
json-bios            bios max    4 json
crash-ud             bios max    2 crash:ud
crash-wx             bios max    2 crash:wx
crash-hhdm           bios max    1 crash:hhdm
crash-nx             bios max    1 crash:nx
crash-null           bios max    1 crash:null
crash-stack          bios max    2 crash:stack
crash-yield-locked   bios max    2 crash:yield_locked
crash-double-free    bios max    2 crash:double_free
crash-bad-order      bios max    1 crash:bad_order
crash-switch-state   bios max    2 crash:switch_state
crash-panic-smp      bios max    4 crash:panic_smp
crash-panic-smp-uefi uefi max    2 crash:panic_smp
crash-tlb-timeout    bios max    2 crash:tlb_timeout
crash-smap           bios max    1 crash:smap
crash-smep           bios max    1 crash:smep
crash-wx-uefi        uefi max    4 crash:wx
parked-bios-smp20    bios max   20 parked
boot-map-fail        bios max    1 boot_map_fail
boot-map-fail-uefi   uefi max    1 boot_map_fail
ap-alloc-fail        bios max    4 ap_alloc_fail
"

# Build one ISO per test value (only limine.conf differs).
make_iso() {
    local value=$1 dir="$OUT/iso-${1//:/-}"
    [ -f "$dir.iso" ] && return
    cp -r "$ISO_ROOT" "$dir"
    printf 'timeout: 0\n\n/Toren OS (test)\n    protocol: limine\n    path: boot():/boot/kernel\n    kaslr: yes\n    cmdline: test=%s\n' \
        "$value" > "$dir/boot/limine/limine.conf"
    xorriso -as mkisofs -R -r -J \
        -b boot/limine/limine-bios-cd.bin -no-emul-boot -boot-load-size 4 -boot-info-table \
        -hfsplus -apm-block-size 2048 \
        --efi-boot boot/limine/limine-uefi-cd.bin -efi-boot-part --efi-boot-image \
        --protective-msdos-label "$dir" -o "$dir.iso" >/dev/null 2>&1
}

run_case() {
    local name=$1 fw=$2 cpu=$3 smp=$4 value=$5 iso="$OUT/iso-${5//:/-}.iso"
    local fwflag=()
    [ "$fw" = uefi ] && fwflag=(-bios "$OVMF")
    local start=$SECONDS
    rm -f "$OUT/$name.mon" "$OUT/$name.hang"
    # `ap-alloc-fail` has given sporadic triple faults in CI before the kernel
    # printed anything (DOS-035): also log every interrupt and exception
    # (`int`), so the end of the QEMU log shows the exception chain before the
    # triple fault. Only here: the log is large and slows the run down.
    local dflags=cpu_reset,guest_errors
    [ "$name" = ap-alloc-fail ] && dflags=$dflags,int
    timeout "$TIMEOUT" qemu-system-x86_64 -M q35 -cpu "$cpu" -m 512M -smp "$smp" \
        -cdrom "$iso" -no-reboot -display none -monitor "unix:$OUT/$name.mon,server,nowait" \
        -serial "file:$OUT/$name.log" \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 "${fwflag[@]}" \
        -d "$dflags" -D "$OUT/$name.qemu.log" >/dev/null 2>&1 &
    local qpid=$!
    # Shortly before the timeout: where is each core? (DOS-035)
    (
        sleep $((TIMEOUT - 30))
        if kill -0 "$qpid" 2>/dev/null; then
            python3 -I tests/qemu_hang.py "$OUT/$name.mon" "$OUT/$name.log" "$KERNEL" > "$OUT/$name.hang" 2>&1
        fi
    ) &
    local wpid=$!
    wait "$qpid"
    local rc=$?
    kill "$wpid" 2>/dev/null
    wait "$wpid" 2>/dev/null
    local secs=$((SECONDS - start)) verdict
    case $rc in
        33) verdict=OK ;;
        35) verdict="FAIL" ;;
        124) verdict="TIMEOUT (${TIMEOUT} s)" ;;
        *) verdict="FAIL (QEMU code $rc)" ;;
    esac
    echo "$name|$verdict|$secs" > "$OUT/$name.result"
}

selected=$(echo "$CASES" | awk -v f="$FILTER" 'NF==5 && index($1, f)')
[ -n "$selected" ] || { echo "No cases match '$FILTER'." >&2; exit 2; }

echo "$selected" | awk '{print $5}' | sort -u | while read -r v; do make_iso "$v"; done

export -f run_case
export OUT TIMEOUT OVMF KERNEL
echo "$selected" | xargs -P "$JOBS" -L 1 bash -c 'run_case "$@"' _

fail=0
echo
echo "Test cases:"
while read -r name _; do
    IFS='|' read -r n verdict secs < "$OUT/$name.result"
    printf '  %-24s %-28s %3s s\n' "$n" "$verdict" "$secs"
    if [ "$verdict" != OK ]; then
        fail=1
        { grep -a '^TEST: .* fail' "$OUT/$name.log"; grep -a '^TEST: ' "$OUT/$name.log" | tail -5; } | awk '!seen[$0]++' | sed 's/^/      /'
        # No test line at all (e.g. triple fault: QEMU code 0 with -no-reboot):
        # show the end of the serial console and QEMU's own log (resets with
        # register dump, guest errors), so the failure can be understood
        # straight from the CI log. Artifacts can't always be downloaded.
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
                echo "      -- QEMU -d cpu_reset,guest_errors (last 80 lines) --"
                tail -n 80 "$OUT/$name.qemu.log" 2>/dev/null | sed 's/^/      /'
                # With `int`: the exception chain (e.g. "check_exception old: 0xe new 0xd").
                grep -a -n 'check_exception\|Triple fault' "$OUT/$name.qemu.log" 2>/dev/null | tail -n 20 | sed 's/^/      /'
                ;;
        esac
    fi
done <<< "$selected"

# ---- JSON ----
if [ -f "$OUT/json-bios.log" ]; then
    echo
    echo "JSON output (--json):"
    python3 -I tests/check_json.py "$OUT/json-bios.log" || fail=1
fi

# ---- Resource budget ----
# The measurement (tests/measure.sh) is saved in $OUT/metrics.txt, which
# tests/metrics.py adds to the history.
tests/measure.sh "$KERNEL" "$OUT" > "$OUT/metrics.txt"
m() { awk -v k="$1" '$1==k && $2!="-" { print $2 }' "$OUT/metrics.txt"; }
kernel_kib=$(m kernel_kib)
text_kib=$(m text_kib)
rodata_kib=$(m rodata_kib)
data_kib=$(m data_kib)
bss_kib=$(m bss_kib)
ram_kib=$(m ram_used_kib)
heap_kib=$(m heap_kib)
ram_per_cpu_kib=$(m ram_per_cpu_kib)
per_thread_bytes=$(m ram_per_thread_b)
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
check_budget heap_kib "$heap_kib" KiB
check_budget ram_per_cpu_kib "$ram_per_cpu_kib" KiB
check_budget ram_per_thread_b "$per_thread_bytes" B
# Information only, no limit: TCG (QEMU without KVM) gives noisy timings.
if [ -n "$lat_avg" ]; then
    printf '  %-18s %7s µs (mean), %s µs (max), information only\n' "irq_latency" "$lat_avg" "$lat_max"
fi

echo
if [ $fail -eq 0 ]; then echo "All tests passed."; else echo "Tests failed. Logs: $OUT/"; fi
exit $fail
