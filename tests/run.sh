#!/usr/bin/env bash
# Automatiska QEMU-tester för Disruption OS. Körs med `make test`.
#
# Varje testfall bootar samma kärna som `make` bygger, med `test=<fall>` på
# bootraden (se kernel/src/test.rs). Kärnan avslutar QEMU via isa-debug-exit:
# kod 33 = godkänt, 35 = underkänt. Allt annat (tidsgräns, trippelfel,
# omstart) är också underkänt. Loggarna hamnar i build/test/<fall>.log.
#
# Efteråt kontrolleras resursbudgeten i tests/budget.txt.
#
# Miljövariabler: OVMF (UEFI-firmware), TEST_TIMEOUT (sekunder per fall),
# TEST_JOBS (antal QEMU parallellt), TEST_FILTER (kör bara fall vars namn
# innehåller texten).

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

[ -d "$ISO_ROOT" ] || { echo "Saknar $ISO_ROOT: kör 'make iso' först." >&2; exit 2; }
[ -f "$OVMF" ] || { echo "Saknar UEFI-firmware $OVMF (sätt OVMF=...)." >&2; exit 2; }

rm -rf "$OUT" && mkdir -p "$OUT"

# Fall: namn  firmware  cpu  bootradens test-värde
# -cpu max: alla skydd (SMEP, SMAP, UMIP, RDRAND). -cpu qemu64: utan dem.
CASES="
selftest-bios        bios max    selftest
selftest-uefi        uefi max    selftest
selftest-bios-qemu64 bios qemu64 selftest
selftest-uefi-qemu64 uefi qemu64 selftest
json-bios            bios max    json
crash-ud             bios max    crash:ud
crash-wx             bios max    crash:wx
crash-hhdm           bios max    crash:hhdm
crash-nx             bios max    crash:nx
crash-null           bios max    crash:null
crash-stack          bios max    crash:stack
crash-yield-locked   bios max    crash:yield_locked
crash-double-free    bios max    crash:double_free
crash-bad-order      bios max    crash:bad_order
crash-wx-uefi        uefi max    crash:wx
"

# Bygg en ISO per test-värde (bara limine.conf skiljer).
make_iso() {
    local value=$1 dir="$OUT/iso-${1//:/-}"
    [ -f "$dir.iso" ] && return
    cp -r "$ISO_ROOT" "$dir"
    printf 'timeout: 0\n\n/Disruption OS (test)\n    protocol: limine\n    path: boot():/boot/kernel\n    kaslr: yes\n    cmdline: test=%s\n' \
        "$value" > "$dir/boot/limine/limine.conf"
    xorriso -as mkisofs -R -r -J \
        -b boot/limine/limine-bios-cd.bin -no-emul-boot -boot-load-size 4 -boot-info-table \
        -hfsplus -apm-block-size 2048 \
        --efi-boot boot/limine/limine-uefi-cd.bin -efi-boot-part --efi-boot-image \
        --protective-msdos-label "$dir" -o "$dir.iso" >/dev/null 2>&1
}

run_case() {
    local name=$1 fw=$2 cpu=$3 value=$4 iso="$OUT/iso-${4//:/-}.iso"
    local fwflag=()
    [ "$fw" = uefi ] && fwflag=(-bios "$OVMF")
    local start=$SECONDS
    timeout "$TIMEOUT" qemu-system-x86_64 -M q35 -cpu "$cpu" -m 512M -smp 1 \
        -cdrom "$iso" -no-reboot -display none -monitor none \
        -serial "file:$OUT/$name.log" \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 "${fwflag[@]}" >/dev/null 2>&1
    local rc=$?
    local secs=$((SECONDS - start)) verdict
    case $rc in
        33) verdict=OK ;;
        35) verdict="UNDERKÄNT" ;;
        124) verdict="TIDSGRÄNS (${TIMEOUT} s)" ;;
        *) verdict="UNDERKÄNT (QEMU-kod $rc)" ;;
    esac
    echo "$name|$verdict|$secs" > "$OUT/$name.result"
}

selected=$(echo "$CASES" | awk -v f="$FILTER" 'NF==4 && index($1, f)')
[ -n "$selected" ] || { echo "Inga fall matchar '$FILTER'." >&2; exit 2; }

echo "$selected" | awk '{print $4}' | sort -u | while read -r v; do make_iso "$v"; done

export -f run_case
export OUT TIMEOUT OVMF
echo "$selected" | xargs -P "$JOBS" -L 1 bash -c 'run_case "$@"' _

fail=0
echo
echo "Testfall:"
while read -r name _; do
    IFS='|' read -r n verdict secs < "$OUT/$name.result"
    printf '  %-24s %-28s %3s s\n' "$n" "$verdict" "$secs"
    if [ "$verdict" != OK ]; then
        fail=1
        grep -a '^TEST: ' "$OUT/$name.log" | sed 's/^/      /' | tail -5
    fi
done <<< "$selected"

# ---- JSON ----
if [ -f "$OUT/json-bios.log" ]; then
    echo
    echo "JSON-utdata (--json):"
    python3 -I tests/check_json.py "$OUT/json-bios.log" || fail=1
fi

# ---- Resursbudget ----
# Kärnans storlek: summan av ELF-filens laddade segment (sidavrundade), dvs.
# det minne kärnans avbild tar, inte filstorleken (som innehåller felsökningsinfo).
kernel_kib=0
while read -r memsz; do
    kernel_kib=$((kernel_kib + (memsz + 4095) / 4096 * 4))
done < <(readelf -lW "$KERNEL" | awk '$1=="LOAD" { print $6 }')
ram_kib=""
if [ -f "$OUT/selftest-bios.log" ]; then
    ram_kib=$(grep -a '^TEST: resources when=idle' "$OUT/selftest-bios.log" | sed -n 's/.*ram_used_kib=\([0-9]*\).*/\1/p' | head -1)
fi

echo
echo "Resurser (jämfört med förra versionen, se $BUDGET):"
check_budget() {
    local key=$1 value=$2 prev limit
    read -r prev limit < <(awk -v k="$key" '$1==k { print $2, $3 }' "$BUDGET")
    if [ -z "$value" ]; then
        printf '  %-14s %8s\n' "$key" "ej mätt"
        return
    fi
    local diff=$((value - prev)) status=OK
    [ "$value" -gt "$limit" ] && { status="ÖVER BUDGET"; fail=1; }
    printf '  %-14s %6s KiB  (förra: %s KiB, %+d KiB, gräns %s KiB)  %s\n' "$key" "$value" "$prev" "$diff" "$limit" "$status"
}
check_budget kernel_kib "$kernel_kib"
check_budget ram_used_kib "$ram_kib"

echo
if [ $fail -eq 0 ]; then echo "Alla tester godkända."; else echo "Tester underkända. Loggar: $OUT/"; fi
exit $fail
