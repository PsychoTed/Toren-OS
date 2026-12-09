#!/usr/bin/env bash
# Mäter kärnans resurser efter en testkörning. Används av tests/run.sh
# (budgeten) och tests/metrics.sh (historiken), så att båda mäter likadant.
#
#   tests/measure.sh <kärn-ELF> <loggkatalog>
#
# Skriver en rad per mått: "namn värde", med "-" för det som inte mättes.
# Enheter: *_kib i KiB, ram_per_thread_b i byte, irq_latency_* i µs.
set -u
KERNEL=$1
LOGS=$2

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

field() { # field <logg> <rad-prefix> <nyckel>
    [ -f "$1" ] && grep -a "^TEST: $2" "$1" | sed -n "s/.* $3=\([0-9]*\).*/\1/p" | head -1
}
# RAM i vila mäts med en kärna (samma grund som tidigare versioner). Per
# kärna = skillnaden mot fyra kärnor, delat med tre. Före 0.3 steg 5 fanns
# inget enkärnigt fall; selftest-bios körde då med en kärna (MEASURE_LEGACY=1).
one="$LOGS/selftest-bios-smp1.log"
[ "${MEASURE_LEGACY:-0}" = 1 ] && one="$LOGS/selftest-bios.log"
ram_kib=$(field "$one" "resources when=idle" ram_used_kib)
ram_per_cpu_kib=""
if [ "${MEASURE_LEGACY:-0}" != 1 ]; then
    ram4_kib=$(field "$LOGS/selftest-bios.log" "resources when=idle" ram_used_kib)
    [ -n "$ram_kib" ] && [ -n "$ram4_kib" ] && ram_per_cpu_kib=$(( (ram4_kib - ram_kib) / 3 ))
fi

out() { echo "$1 ${2:--}"; }
out kernel_kib "$kernel_kib"
out text_kib "$(section_kib .text)"
out rodata_kib "$(section_kib .rodata)"
out data_kib "$(section_kib .data)"
out bss_kib "$(section_kib .bss)"
out ram_used_kib "$ram_kib"
out heap_kib "$(field "$one" "resources when=idle" heap_kib)"
out ram_per_cpu_kib "$ram_per_cpu_kib"
out ram_per_thread_b "$(field "$LOGS/selftest-bios.log" "per_thread" ram_bytes)"
out irq_latency_avg "$(field "$LOGS/selftest-bios.log" "irq_latency_us" avg)"
out irq_latency_max "$(field "$LOGS/selftest-bios.log" "irq_latency_us" max)"
