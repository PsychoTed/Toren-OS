#!/usr/bin/env bash
# SPDX-License-Identifier: MIT OR Apache-2.0
# Adds an empty FAT32 partition named TOREN-LOGS behind a finished ISO, so that a stick with the ISO has a place for the logs
# (the boot entry "Log issues", `log save`; docs/HWTEST.md has the same on its image). What xorriso wrote is not moved: only
# the partition table and its copy at the end change. The stick must be written as an image: a tool that copies the files
# makes partitions of its own.
#
#   tools/iso-logs.sh ISO
set -euo pipefail
iso=$1
logs=$(mktemp)
trap 'rm -f "$logs"' EXIT
# FAT32 has at least 65,525 clusters, here of one sector.
sectors=$((36 * 2048))
mformat -C -i "$logs" -T "$sectors" -h 64 -s 32 -c 1 -F -v TOREN-LOGS ::
truncate -s "+$((37 * 1024 * 1024))" "$iso"
# 128 places, as everywhere: Toren's drivers only write beside a table of the usual size (gpt::metadata_zones).
# The kernel's warning about the old table is for disks, not for files.
sgdisk -e -S 128 -n "0:0:+$((sectors / 2048))M" -t 0:0700 -c 0:TOREN-LOGS "$iso" >/dev/null 2>&1
first=$(sgdisk -p "$iso" | awk '$NF == "TOREN-LOGS" { print $2 }')
[ -n "$first" ]
dd if="$logs" of="$iso" bs=512 seek="$first" conv=notrunc status=none
sgdisk -v "$iso" | grep -q '^No problems found'
