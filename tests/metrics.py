#!/usr/bin/env python3
"""History of the kernel's resource metrics, one row per PR or version.

The history lives in tests/metrics.tsv and is committed, so slow growth is
visible over time (CI artifacts disappear after 30 days). The metrics come
from tests/measure.sh via `make test` (build/test/metrics.txt).

  tests/metrics.py add <label>     add the latest measurement
  tests/metrics.py trend [key..]   show table and trend per metric
  tests/metrics.py check           say if the measurement is missing from the history

Run with `python3 -I` (like tests/check_json.py).
"""
import datetime
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
HISTORY = os.path.join(ROOT, "tests", "metrics.tsv")
MEASURED = os.path.join(ROOT, "build", "test", "metrics.txt")
COLUMNS = ["date", "label", "commit", "kernel_kib", "text_kib", "rodata_kib", "data_kib",
           "bss_kib", "ram_used_kib", "heap_kib", "ram_per_cpu_kib", "ram_per_thread_b"]
METRICS = COLUMNS[3:]
# Metrics that must be exactly equal for the same code (RAM varies a few KiB between runs).
EXACT = ["kernel_kib", "text_kib", "rodata_kib", "data_kib", "bss_kib"]
DEFAULT_TREND = ["kernel_kib", "ram_used_kib", "ram_per_cpu_kib", "ram_per_thread_b"]


def read_history():
    rows = []
    with open(HISTORY, encoding="utf-8") as f:
        for line in f:
            if line.startswith("#") or not line.strip():
                continue
            cells = line.rstrip("\n").split("\t")
            if cells[0] == "date":
                if cells != COLUMNS:
                    sys.exit(f"{HISTORY}: wrong columns: {cells}")
                continue
            if len(cells) != len(COLUMNS):
                sys.exit(f"{HISTORY}: row with {len(cells)} columns, expected {len(COLUMNS)}: {line!r}")
            rows.append(dict(zip(COLUMNS, cells)))
    return rows


def read_measured(path):
    if not os.path.exists(path):
        sys.exit(f"Missing {path}: run `make test` first.")
    values = {}
    with open(path, encoding="utf-8") as f:
        for line in f:
            parts = line.split()
            if len(parts) == 2:
                values[parts[0]] = parts[1]
    return values


def num(v):
    return int(v) if v not in (None, "", "-") else None


def git_commit():
    try:
        sha = subprocess.run(["git", "-C", ROOT, "rev-parse", "--short=7", "HEAD"],
                             capture_output=True, text=True, check=True).stdout.strip()
        dirty = subprocess.run(["git", "-C", ROOT, "status", "--porcelain", "--", "kernel"],
                               capture_output=True, text=True, check=True).stdout.strip()
        # "+" = measured on HEAD with kernel changes not yet committed
        # (the normal case when the row is added in the same PR as the change).
        return sha + ("+" if dirty else "")
    except (OSError, subprocess.CalledProcessError):
        return "-"


def cmd_add(args):
    if not args:
        sys.exit("Usage: tests/metrics.py add <label> [metrics.txt]")
    label = args[0]
    if "\t" in label:
        sys.exit("The label may not contain a tab.")
    measured = read_measured(args[1] if len(args) > 1 else MEASURED)
    row = [datetime.date.today().isoformat(), label, git_commit()]
    row += [measured.get(k, "-") for k in METRICS]
    with open(HISTORY, "a", encoding="utf-8") as f:
        f.write("\t".join(row) + "\n")
    print("Added:", " ".join(row))


def bar(value, top, width=40):
    if value is None or not top:
        return ""
    return "█" * max(1, round(value * width / top))


def cmd_trend(args):
    rows = read_history()
    keys = args or DEFAULT_TREND
    for k in keys:
        if k not in METRICS:
            sys.exit(f"Unknown metric {k}. Available: {' '.join(METRICS)}")
    for k in keys:
        values = [num(r[k]) for r in rows]
        top = max((v for v in values if v is not None), default=0)
        print(f"\n{k}")
        prev = None
        for r, v in zip(rows, values):
            delta = "" if v is None or prev is None else f"{v - prev:+d}"
            shown = "-" if v is None else str(v)
            print(f"  {r['date']}  {r['label']:<14} {shown:>7} {delta:>6}  {bar(v, top)}")
            if v is not None:
                prev = v
        known = [(r, v) for r, v in zip(rows, values) if v is not None]
        if len(known) >= 2:
            (r0, v0), (r1, v1) = known[0], known[-1]
            print(f"  Total {r0['label']} -> {r1['label']}: {v1 - v0:+d} ({(v1 - v0) * 100 / v0:+.0f} %)")


def cmd_check(args):
    rows = read_history()
    measured = read_measured(args[0] if args else MEASURED)
    if not rows:
        return
    last = rows[-1]
    changed = [f"{k} {last[k]} -> {measured.get(k, '-')}" for k in EXACT if last[k] != measured.get(k, "-")]
    if changed:
        msg = (f"The measurement differs from the last row of tests/metrics.tsv ({last['label']}): "
               + ", ".join(changed) + ". Add a row with `make metrics-add LABEL=...`.")
        if os.environ.get("GITHUB_ACTIONS"):
            print(f"::notice title=Metrics history::{msg}")
        else:
            print(msg)
    else:
        print(f"The measurement matches the last row of tests/metrics.tsv ({last['label']}).")


def main():
    if len(sys.argv) < 2 or sys.argv[1] not in ("add", "trend", "check"):
        sys.exit(__doc__)
    {"add": cmd_add, "trend": cmd_trend, "check": cmd_check}[sys.argv[1]](sys.argv[2:])


if __name__ == "__main__":
    main()
