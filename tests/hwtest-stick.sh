#!/usr/bin/env bash
# Starts the hardware test's stick image (`make img-hwtest`, docs/HWTEST.md) in QEMU, from a USB stick on xHCI, with two AHCI
# disks (ports 0 and 3) and an NVMe disk with known serial numbers. The run must pass and save its log on the stick, and the
# serial numbers must appear neither on the serial port nor in the saved log.
set -eu
cd "$(dirname "$0")/.."
rm -rf build/hwtest-check.log build/hwtest-logs
cp build/toren-x86_64-hwtest.img build/hwtest-check.img
# Real sticks are bigger than the image (backup GPT not at the end): check that case.
truncate -s 1G build/hwtest-check.img
truncate -s 16M build/hwtest-disk.img build/hwtest-disk2.img build/hwtest-nvme.img
timeout 900 qemu-system-x86_64 -M q35 -m 1G -smp 2 -display none -no-reboot \
  -serial file:build/hwtest-check.log \
  -drive if=none,id=stick,file=build/hwtest-check.img,format=raw \
  -device qemu-xhci,id=xhci -device usb-storage,bus=xhci.0,drive=stick,bootindex=0 \
  -drive if=none,id=disk,file=build/hwtest-disk.img,format=raw \
  -device ide-hd,bus=ide.0,drive=disk,serial=HWTESTSECRET \
  -drive if=none,id=disk2,file=build/hwtest-disk2.img,format=raw \
  -device ide-hd,bus=ide.3,drive=disk2,serial=HWTESTSECRET2 \
  -drive if=none,id=nvme,file=build/hwtest-nvme.img,format=raw \
  -device nvme,drive=nvme,serial=HWTESTSECRET3 &
qemu=$!
for _ in $(seq 180); do
  grep -aq 'Log saved: TOREN-LOGS' build/hwtest-check.log 2>/dev/null && break
  sleep 5
done
kill $qemu 2>/dev/null || true
wait $qemu 2>/dev/null || true
grep -aq 'TEST: hwtest result pass' build/hwtest-check.log || { echo "FAIL hardware test did not pass"; tail -50 build/hwtest-check.log; exit 1; }
grep -aq 'Log saved: TOREN-LOGS' build/hwtest-check.log || { echo "FAIL log not saved"; exit 1; }
grep -aq 'serial="(hidden)"' build/hwtest-check.log || { echo "FAIL no disk line with a hidden serial"; exit 1; }
# Every disk is listed, not only the one served (DOS-217).
grep -aq 'ahci: result: listed 2 ATA disk(s)' build/hwtest-check.log || { echo "FAIL AHCI disks not all listed"; exit 1; }
grep -aq 'nvme: result: listed its disk' build/hwtest-check.log || { echo "FAIL NVMe disk not listed"; exit 1; }
mkdir -p build/hwtest-logs
mcopy -i build/hwtest-check.img@@130M -s ::/ build/hwtest-logs/
if grep -raq HWTESTSECRET build/hwtest-check.log build/hwtest-logs; then
  echo "FAIL the disk serial number is in the log"; exit 1
fi
ls build/hwtest-logs/*.txt > /dev/null || { echo "FAIL no log on the stick"; exit 1; }
rm -f build/hwtest-check.img build/hwtest-disk.img build/hwtest-disk2.img build/hwtest-nvme.img
echo "OK the hardware test's stick"
