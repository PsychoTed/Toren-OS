#!/usr/bin/env bash
# Fat LTO measurement (docs/reports/kernel-size-2026-12.md, candidate A2).
#
# Builds the kernel twice, without LTO ("base", cargo's `lto = false`) and
# with `lto = "fat"` ("fat", the profile in kernel/Cargo.toml since PR 430), boots each self-test kernel RUNS times under KVM
# (`test=selftest`, 2 vCPUs), alternating the two, and compares the medians of
# the IPC round trip and IRQ latency the kernel measures. Also reports the
# size of both release kernels. Changes nothing in the repository; output in
# build/lto-bench/.
#
# Usage: tools/lto-bench.sh [RUNS]      (default 10; needs /dev/kvm)
#
# Decision (also printed at the end): fat LTO goes in only if fat fails no
# self-test that base never fails (machine-dependent failures in both variants
# are listed, not counted against LTO) and, compared with base,
#   - ipc_roundtrip_tsc same and cross (cycles, the most exact number) and
#     ipc_roundtrip_us same/cross are at most 2 % slower (median; µs values
#     may also be 1 µs slower, their rounding step),
#   - irq_latency_us avg is at most 5 % slower (median),
#   - irq_latency_us max is at most 25 % slower (median of the per-run max;
#     a single max is noise),
#   - the release kernel is at least 32 KiB smaller.
# Faster is fine. Anything else: no, and the numbers go in the report.

set -euo pipefail
cd "$(dirname "$0")/.."

RUNS=${1:-10}
OUT=build/lto-bench
TIMEOUT=${LTO_BENCH_TIMEOUT:-180}
# Only to try the script without KVM (TCG timings mean nothing): LTO_BENCH_ACCEL=tcg.
ACCEL=${LTO_BENCH_ACCEL:-kvm}
CPU=host
[ "$ACCEL" = kvm ] || CPU=max

[ "$ACCEL" != kvm ] || { [ -r /dev/kvm ] && [ -w /dev/kvm ]; } || { echo "Needs read/write access to /dev/kvm (KVM)." >&2; exit 2; }
command -v qemu-system-x86_64 >/dev/null || { echo "Needs qemu-system-x86_64." >&2; exit 2; }
command -v xorriso >/dev/null || { echo "Needs xorriso." >&2; exit 2; }

rm -rf "$OUT" && mkdir -p "$OUT"

# The ISO for one variant: the self-test ISO root with `test=selftest` on the
# boot line, like tests/run.sh's make_iso (no settings-server for self-tests).
make_variant() {
    local v=$1 lto=$2
    echo "== build $v (KERNEL_LTO='${lto}')"
    make iso-selftest KERNEL_LTO="$lto" >"$OUT/build-$v.log" 2>&1 || { tail -20 "$OUT/build-$v.log"; exit 1; }
    make kernel KERNEL_LTO="$lto" KERNEL_TARGET_DIR="target/lto-bench-$v" >>"$OUT/build-$v.log" 2>&1 || { tail -20 "$OUT/build-$v.log"; exit 1; }
    python3 -I -c '
import subprocess, sys
out = subprocess.run(["readelf", "-lW", sys.argv[1]], capture_output=True, text=True, check=True).stdout
print(sum((int(l.split()[5], 16) + 4095) // 4096 * 4 for l in out.splitlines() if l.split()[:1] == ["LOAD"]))' \
        "kernel/target/lto-bench-$v/x86_64-unknown-none/release/kernel" >"$OUT/size-$v.txt"
    local dir="$OUT/root-$v"
    rm -rf "$dir" && cp -r build/iso_root_selftest "$dir"
    printf 'timeout: 0\n\n/Toren OS (lto-bench)\n    protocol: limine\n    path: boot():/boot/kernel\n    kaslr: yes\n    randomise_hhdm_base: no\n    cmdline: test=selftest\n' \
        >"$dir/boot/limine/limine.conf"
    local m
    for m in "$dir"/boot/user/*; do
        [ "${m##*/}" = settings-server ] && continue
        printf '    module_path: boot():/boot/user/%s\n' "${m##*/}" >>"$dir/boot/limine/limine.conf"
    done
    xorriso -as mkisofs -R -r -J \
        -b boot/limine/limine-bios-cd.bin -no-emul-boot -boot-load-size 4 -boot-info-table \
        -hfsplus -apm-block-size 2048 \
        --efi-boot boot/limine/limine-uefi-cd.bin -efi-boot-part --efi-boot-image \
        --protective-msdos-label "$dir" -o "$OUT/$v.iso" >/dev/null 2>&1
}

make_variant base false
make_variant fat fat

for i in $(seq 1 "$RUNS"); do
    for v in base fat; do
        log="$OUT/$v-$i.log"
        timeout "$TIMEOUT" qemu-system-x86_64 -M q35 -accel "$ACCEL" -cpu "$CPU" -smp 2 -m 512M \
            -cdrom "$OUT/$v.iso" -no-reboot -display none -serial "file:$log" \
            -device isa-debug-exit,iobase=0xf4,iosize=0x04 >/dev/null 2>&1 || true
        printf '%s run %d/%d: %s\n' "$v" "$i" "$RUNS" "$(grep -m1 -o 'TEST: result [a-z]*.*' "$log" || echo 'no result')"
    done
done

python3 -I - "$OUT" "$RUNS" <<'PY'
import re, statistics, sys
out, runs = sys.argv[1], int(sys.argv[2])
METRICS = [
    # (name, line, key, allowed slowdown)
    ("ipc_same_tsc", "ipc_roundtrip_tsc", "same_mean", 0.02),
    ("ipc_cross_tsc", "ipc_roundtrip_tsc", "cross_mean", 0.02),
    ("ipc_same_us", "ipc_roundtrip_us", "same_mean", 0.02),
    ("ipc_cross_us", "ipc_roundtrip_us", "cross_mean", 0.02),
    ("irq_latency_avg_us", "irq_latency_us", "avg", 0.05),
    ("irq_latency_max_us", "irq_latency_us", "max", 0.25),
]
values = {v: {m[0]: [] for m in METRICS} for v in ("base", "fat")}
failed = {"base": 0, "fat": 0}
reasons = {"base": {}, "fat": {}}
for v in values:
    for i in range(1, runs + 1):
        try:
            text = open(f"{out}/{v}-{i}.log", errors="replace").read()
        except OSError:
            text = ""
        if not re.search(r"TEST: result pass", text):
            failed[v] += 1
            # Which self-tests failed: the same ones in both variants point
            # at the machine, not at LTO. The timing lines below still count.
            names = re.findall(r"TEST: ((?:selftest )?[a-z_0-9]+) fail", text)
            names = [n for n in names if n != "result"] or ["no-result" if "TEST: result" not in text else "other"]
            for n in names:
                reasons[v][n] = reasons[v].get(n, 0) + 1
        for name, line, key, _ in METRICS:
            m = re.search(rf"TEST: {line} .*?\b{key}=(\d+)", text)
            if m:
                values[v][name].append(int(m.group(1)))
size = {v: int(open(f"{out}/size-{v}.txt").read().split()[0]) for v in values}
ok = True
print()
print(f"{'metric':<20} {'base':>10} {'fat':>10} {'change':>9} {'limit':>7}  verdict")
for name, _, _, limit in METRICS:
    b, f = values["base"][name], values["fat"][name]
    if not b or not f:
        print(f"{name:<20} {'-':>10} {'-':>10} {'':>9} {'':>7}  MISSING")
        ok = False
        continue
    mb, mf = statistics.median(b), statistics.median(f)
    change = (mf - mb) / mb if mb else 0.0
    # Whole microseconds: a 1 µs step on a 45 µs mean is already 2.2 %,
    # so µs values may also differ by one unit (the cycle counts decide).
    good = change <= limit or (name.endswith("_us") and mf - mb <= 1)
    ok &= good
    print(f"{name:<20} {mb:>10.0f} {mf:>10.0f} {change:>+8.1%} {limit:>+6.0%}  {'OK' if good else 'TOO SLOW'}")
saved = size["base"] - size["fat"]
print(f"{'release_kernel_kib':<20} {size['base']:>10} {size['fat']:>10} {-saved:>+8} KiB  need -32  {'OK' if saved >= 32 else 'TOO SMALL'}")
ok &= saved >= 32
print(f"failed runs: base {failed['base']}, fat {failed['fat']} (of {runs} each)")
for v in ("base", "fat"):
    if reasons[v]:
        print(f"  {v} failures: " + ", ".join(f"{n} x{c}" for n, c in sorted(reasons[v].items())))
if set(reasons["fat"]) - set(reasons["base"]):
    print("  fat fails self-tests that base never fails: LTO may have broken something")
    ok = False
print()
print("RESULT: fat LTO " + ("YES (all limits met)" if ok else "NO (see the lines above)"))
PY
