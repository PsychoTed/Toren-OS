#!/usr/bin/env bash
# Measures the kernel's resources after a test run. Used by tests/run.sh
# (the budget) and tests/metrics.py (the history), so both measure the same.
#
#   tests/measure.sh <kernel-ELF> <log-directory>
#
# Prints one line per metric: "name value", with "-" for what was not measured.
# Units: *_kib in KiB, ram_per_thread_b in bytes, irq_latency_* in µs.
set -u
KERNEL=$1
LOGS=$2

# Kernel size: the sum of the ELF file's loaded segments (page-rounded), i.e.
# the memory the kernel image takes, not the file size (which has debug info).
kernel_kib=0
while read -r memsz; do
    kernel_kib=$((kernel_kib + (memsz + 4095) / 4096 * 4))
done < <(readelf -lW "$KERNEL" | awk '$1=="LOAD" { print $6 }')
# Size per section (KiB, rounded up): shows whether growth is code,
# constants or static tables.
section_kib() {
    size -A "$KERNEL" | awk -v s="$1" '$1==s { printf "%d", ($2 + 1023) / 1024 }'
}

field() { # field <log> <line-prefix> <key>
    [ -f "$1" ] && grep -a "^TEST: $2" "$1" | sed -n "s/.* $3=\([0-9]*\).*/\1/p" | head -1
}
# Idle RAM is measured with one core (same basis as earlier versions). Per
# core = the difference to four cores, divided by three. Before 0.3 step 5
# there was no single-core case; selftest-bios then ran on one core (MEASURE_LEGACY=1).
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
