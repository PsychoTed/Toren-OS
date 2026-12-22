#!/usr/bin/env bash
# Checks that CI's split of the QEMU cases loses nothing: the N general shards
# plus the timer group hold every case of tests/run.sh exactly once.
#
#   tests/check_shards.sh <N>
set -eu
cd "$(dirname "$0")/.."
shards=$1
all=$(TEST_LIST=1 tests/run.sh)
split=$(
    for i in $(seq "$shards"); do TEST_LIST=1 TEST_GROUP=general TEST_SHARD=$i/$shards tests/run.sh; done
    TEST_LIST=1 TEST_GROUP=timer tests/run.sh
)
if ! diff <(sort <<< "$all") <(sort <<< "$split"); then
    echo "The shards do not hold every case exactly once." >&2
    exit 1
fi
echo "$(wc -l <<< "$all") cases, each in exactly one of $shards general shards and the timer group."
