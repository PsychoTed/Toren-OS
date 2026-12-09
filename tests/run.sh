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

# Fall: namn  firmware  cpu  kärnor  bootradens test-värde
# -cpu max: alla skydd (SMEP, SMAP, UMIP, RDRAND). -cpu qemu64: utan dem.
# Kärnor (-smp): 4 för det mesta, 1 för att en kärna fortfarande fungerar.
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
crash-wx-uefi        uefi max    4 crash:wx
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
    local name=$1 fw=$2 cpu=$3 smp=$4 value=$5 iso="$OUT/iso-${5//:/-}.iso"
    local fwflag=()
    [ "$fw" = uefi ] && fwflag=(-bios "$OVMF")
    local start=$SECONDS
    timeout "$TIMEOUT" qemu-system-x86_64 -M q35 -cpu "$cpu" -m 512M -smp "$smp" \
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

selected=$(echo "$CASES" | awk -v f="$FILTER" 'NF==5 && index($1, f)')
[ -n "$selected" ] || { echo "Inga fall matchar '$FILTER'." >&2; exit 2; }

echo "$selected" | awk '{print $5}' | sort -u | while read -r v; do make_iso "$v"; done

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
# Storlek per sektion (KiB, avrundat uppåt): visar om tillväxten är kod,
# konstanter eller statiska tabeller.
section_kib() {
    size -A "$KERNEL" | awk -v s="$1" '$1==s { printf "%d", ($2 + 1023) / 1024 }'
}
text_kib=$(section_kib .text)
rodata_kib=$(section_kib .rodata)
data_kib=$(section_kib .data)
bss_kib=$(section_kib .bss)

field() { # field <logg> <rad-prefix> <nyckel>
    [ -f "$1" ] && grep -a "^TEST: $2" "$1" | sed -n "s/.* $3=\([0-9]*\).*/\1/p" | head -1
}
# RAM i vila mäts med en kärna (samma grund som tidigare versioner). Per
# kärna = skillnaden mot fyra kärnor, delat med tre.
ram_kib=$(field "$OUT/selftest-bios-smp1.log" "resources when=idle" ram_used_kib)
ram4_kib=$(field "$OUT/selftest-bios.log" "resources when=idle" ram_used_kib)
ram_per_cpu_kib=""
[ -n "$ram_kib" ] && [ -n "$ram4_kib" ] && ram_per_cpu_kib=$(( (ram4_kib - ram_kib) / 3 ))
heap_kib=$(field "$OUT/selftest-bios-smp1.log" "resources when=idle" heap_kib)
per_thread_bytes=$(field "$OUT/selftest-bios.log" "per_thread" ram_bytes)
lat_avg=$(field "$OUT/selftest-bios.log" "irq_latency_us" avg)
lat_max=$(field "$OUT/selftest-bios.log" "irq_latency_us" max)

echo
echo "Resurser (jämfört med förra versionen, se $BUDGET):"
# tests/budget.txt: namn förra mjuk hård. "-" = ingen gräns (bara mätning).
# Över mjuk gräns: varning, kräver motivering. Över hård: underkänt.
check_budget() {
    local key=$1 value=$2 unit=$3 prev soft hard
    read -r prev soft hard < <(awk -v k="$key" '$1==k { print $2, $3, $4 }' "$BUDGET")
    if [ -z "$value" ]; then
        printf '  %-18s %10s\n' "$key" "ej mätt"
        return
    fi
    local status=OK limits=""
    [ -n "$soft" ] && [ "$soft" != - ] && limits="mjuk $soft"
    [ -n "$hard" ] && [ "$hard" != - ] && limits="$limits${limits:+, }hård $hard"
    if [ -n "$hard" ] && [ "$hard" != - ] && [ "$value" -gt "$hard" ]; then
        status="ÖVER HÅRD GRÄNS"; fail=1
    elif [ -n "$soft" ] && [ "$soft" != - ] && [ "$value" -gt "$soft" ]; then
        status="VARNING: över mjuk gräns, motivera i CHANGELOG"
        [ -n "$GITHUB_ACTIONS" ] && echo "::warning title=Resursbudget::$key=$value $unit över mjuk gräns $soft"
    fi
    local cmp=""
    if [ -n "$prev" ] && [ "$prev" != - ]; then cmp=$(printf '(förra: %s, %+d)' "$prev" $((value - prev))); fi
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
# Bara information, ingen gräns: TCG (QEMU utan KVM) ger brusiga tider.
if [ -n "$lat_avg" ]; then
    printf '  %-18s %7s µs (medel), %s µs (största), bara information\n' "irq_latency" "$lat_avg" "$lat_max"
fi

echo
if [ $fail -eq 0 ]; then echo "Alla tester godkända."; else echo "Tester underkända. Loggar: $OUT/"; fi
exit $fail
