#!/usr/bin/env bash
# Measures the kernel's resources after a test run. Used by tests/run.sh
# (the budget) and tests/metrics.py (the history), so both measure the same.
#
#   tests/measure.sh <release-kernel-ELF> <selftest-kernel-ELF> <log-directory>
#
# Everything in the budget is measured on the release kernel, the one that
# ships: its image, and its idle RAM from the `release-boot-*` cases. The
# self-test kernel's size is information only (kernel_selftest_kib), and the
# IRQ latency comes from the self-test run (it needs the load).
#
# Prints one line per metric: "name value", with "-" for what was not measured.
# Units: *_kib in KiB, ram_per_thread_b in bytes, irq_latency_* in µs.
set -u
KERNEL=$1
KERNEL_SELFTEST=$2
LOGS=$3

# Kernel size: the sum of the ELF file's loaded segments (page-rounded), i.e.
# the memory the kernel image takes, not the file size (which has debug info).
image_kib() {
    local kib=0 memsz
    while read -r memsz; do
        kib=$((kib + (memsz + 4095) / 4096 * 4))
    done < <(readelf -lW "$1" | awk '$1=="LOAD" { print $6 }')
    echo "$kib"
}
kernel_kib=$(image_kib "$KERNEL")
kernel_selftest_kib=""
[ -f "$KERNEL_SELFTEST" ] && kernel_selftest_kib=$(image_kib "$KERNEL_SELFTEST")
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
one="$LOGS/release-boot-bios-smp1.log"
four="$LOGS/release-boot-bios.log"
[ "${MEASURE_LEGACY:-0}" = 1 ] && one="$LOGS/selftest-bios.log"
ram_kib=$(field "$one" "resources when=idle" ram_used_kib)
# Page tables (4 KiB each) are counted apart: how many the boot needs varies
# with the kernel's random heap and stack placement (a range that straddles a
# 2 MiB boundary needs one more table) and with the boot modules' layout in
# the direct map, so the kernel's own RAM is ram_used_kib without them (#592).
page_tables=$(field "$one" "resources when=idle" page_tables)
ram_kernel_kib="" page_tables_kib=""
if [ -n "$ram_kib" ] && [ -n "$page_tables" ]; then
    page_tables_kib=$((page_tables * 4))
    ram_kernel_kib=$((ram_kib - page_tables_kib))
fi
ram_per_cpu_kib=""
if [ "${MEASURE_LEGACY:-0}" != 1 ]; then
    ram4_kib=$(field "$four" "resources when=idle" ram_used_kib)
    [ -n "$ram_kib" ] && [ -n "$ram4_kib" ] && ram_per_cpu_kib=$(( (ram4_kib - ram_kib) / 3 ))
fi

out() { echo "$1 ${2:--}"; }
out kernel_kib "$kernel_kib"
out text_kib "$(section_kib .text)"
out rodata_kib "$(section_kib .rodata)"
out data_kib "$(section_kib .data)"
out bss_kib "$(section_kib .bss)"
out ram_used_kib "$ram_kib"
out ram_kernel_kib "$ram_kernel_kib"
out page_tables_kib "$page_tables_kib"
# What the IOMMU's tables take with one disk driver running (ADR-0062).
out ram_iommu_kib "$([ -f "$LOGS/tfs-disk-iommu-intel.log" ] &&
    grep -aoE '^IOMMU     Intel VT-d, .* [0-9]+ KiB tables' "$LOGS/tfs-disk-iommu-intel.log" | grep -oE '[0-9]+ KiB' | cut -d' ' -f1 | head -1)"
out heap_kib "$(field "$one" "resources when=idle" heap_kib)"
out ram_per_cpu_kib "$ram_per_cpu_kib"
out ram_per_thread_b "$(field "$four" "per_thread" ram_bytes)"
out irq_latency_avg "$(field "$LOGS/selftest-bios.log" "irq_latency_us" avg)"
out irq_latency_max "$(field "$LOGS/selftest-bios.log" "irq_latency_us" max)"
out kernel_selftest_kib "$kernel_selftest_kib"
# IPC round trip between two user processes, µs per call (0.5 step 5):
# mean of all 1000 calls, and the fastest batch of 200 (less host noise).
for k in same_mean same_best cross_mean cross_best; do
    out "ipc_${k}_us" "$(field "$LOGS/selftest-bios.log" "ipc_roundtrip_us" "$k")"
done

for placement in same cross; do
    out "ipc_${placement}_mean_tsc" "$(field "$LOGS/selftest-bios.log" "ipc_roundtrip_tsc" "${placement}_mean")"
done
