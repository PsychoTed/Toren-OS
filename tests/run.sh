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
VIRTUAL_GUEST=${TEST_VIRTUAL_GUEST:-0}
KERNEL=kernel/target/x86_64-unknown-none/release/kernel
ISO_ROOT=build/iso_root
OUT=build/test
BUDGET=tests/budget.txt
if [ "$VIRTUAL_GUEST" = 1 ]; then
    OUT=build/test-virtual-guest
fi

[ -d "$ISO_ROOT" ] || { echo "Saknar $ISO_ROOT: kör 'make iso' först." >&2; exit 2; }
[ "$VIRTUAL_GUEST" = 1 ] || [ -f "$OVMF" ] || { echo "Saknar UEFI-firmware $OVMF (sätt OVMF=...)." >&2; exit 2; }

rm -rf "$OUT" && mkdir -p "$OUT"

# Fall: namn  firmware  cpu  kärnor  bootradens test-värde
# -cpu max: alla skydd (SMEP, SMAP, UMIP, RDRAND). -cpu qemu64: utan dem.
# Kärnor (-smp): 4 för det mesta, 1 för att en kärna fortfarande fungerar,
# 20 för fler kärnor än MAX_CPUS (16): parkering och att bootladdarens
# minne då inte återtas (DOS-015).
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

if [ "$VIRTUAL_GUEST" = 1 ]; then
    CASES="virtual-guest bios host 1 ${TEST_GUEST_CASE:-virtual_guest}"
    FILTER=
fi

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
    local fwflag=() accelerator=()
    [ "$VIRTUAL_GUEST" = 1 ] && accelerator=(-accel kvm)
    [ "$fw" = uefi ] && fwflag=(-bios "$OVMF")
    local start=$SECONDS
    rm -f "$OUT/$name.mon" "$OUT/$name.hang"
    # `ap-alloc-fail` har gett sporadiska trippelfel i CI innan kärnan skrivit
    # något (DOS-035): logga också varje avbrott och undantag (`int`), så att
    # slutet av QEMU-loggen visar undantagskedjan före trippelfelet. Bara här:
    # loggen är stor och gör körningen långsammare.
    local dflags=cpu_reset,guest_errors
    [ "$name" = ap-alloc-fail ] && dflags=$dflags,int
    timeout "$TIMEOUT" qemu-system-x86_64 -M q35 "${accelerator[@]}" -cpu "$cpu" -m 512M -smp "$smp" \
        -cdrom "$iso" -no-reboot -display none -monitor "unix:$OUT/$name.mon,server,nowait" \
        -serial "file:$OUT/$name.log" \
        -device isa-debug-exit,iobase=0xf4,iosize=0x04 "${fwflag[@]}" \
        -d "$dflags" -D "$OUT/$name.qemu.log" >/dev/null 2>"$OUT/$name.stderr" &
    local qpid=$!
    # Strax före tidsgränsen: var står varje kärna? (DOS-035)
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
export OUT TIMEOUT OVMF KERNEL VIRTUAL_GUEST
echo "$selected" | xargs -P "$JOBS" -L 1 bash -c 'run_case "$@"' _

fail=0
echo
echo "Testfall:"
while read -r name _; do
    IFS='|' read -r n verdict secs < "$OUT/$name.result"
    printf '  %-24s %-28s %3s s\n' "$n" "$verdict" "$secs"
    if [ "$verdict" != OK ]; then
        fail=1
        { grep -a '^TEST: .* fail' "$OUT/$name.log"; grep -a '^TEST: ' "$OUT/$name.log" | tail -5; } | awk '!seen[$0]++' | sed 's/^/      /'
        # Ingen testrad alls (t.ex. trippelfel: QEMU-kod 0 med -no-reboot):
        # visa slutet av seriekonsolen och QEMU:s egen logg (återställningar
        # med registerdump, gästfel), så att felet går att förstå direkt i
        # CI-loggen. Artefakterna går inte alltid att hämta.
        # Ett oväntat undantag i kärnan: visa registren (`exception_regs`).
        grep -a '^TEST: exception_regs' "$OUT/$name.log" | sed 's/^/      /'
        case $verdict in
            OK|UNDERKÄNT) ;;
            *)
                echo "      -- seriekonsol (sista 40 rader) --"
                tail -n 40 "$OUT/$name.log" 2>/dev/null | sed 's/^/      /'
                if [ -s "$OUT/$name.hang" ]; then
                    echo "      -- kärnorna vid tidsgränsen (RIP, funktion) --"
                    sed 's/^/      /' "$OUT/$name.hang"
                fi
                if [ -s "$OUT/$name.stderr" ]; then
                    sed 's/^/      /' "$OUT/$name.stderr"
                fi
                echo "      -- QEMU -d cpu_reset,guest_errors (sista 80 rader) --"
                tail -n 80 "$OUT/$name.qemu.log" 2>/dev/null | sed 's/^/      /'
                # Med `int`: undantagskedjan (t.ex. "check_exception old: 0xe new 0xd").
                grep -a -n 'check_exception\|Triple fault' "$OUT/$name.qemu.log" 2>/dev/null | tail -n 20 | sed 's/^/      /'
                ;;
        esac
    fi
done <<< "$selected"

# Prototypen mäts separat från standardkärnans resursbudget.
if [ "$VIRTUAL_GUEST" = 1 ]; then
    exit "$fail"
fi

# ---- JSON ----
if [ -f "$OUT/json-bios.log" ]; then
    echo
    echo "JSON-utdata (--json):"
    python3 -I tests/check_json.py "$OUT/json-bios.log" || fail=1
fi

# ---- Resursbudget ----
# Mätningen (tests/measure.sh) sparas i $OUT/metrics.txt, som
# tests/metrics.sh lägger till i historiken.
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
        [ -n "${GITHUB_ACTIONS:-}" ] && echo "::warning title=Resursbudget::$key=$value $unit över mjuk gräns $soft"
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
