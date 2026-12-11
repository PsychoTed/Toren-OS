#!/usr/bin/env python3
"""History of the kernel's resource metrics, one row per PR or version.

The history lives in tests/metrics.tsv plus one file per PR in
tests/metrics.d/ and is committed, so slow growth is visible over time (CI
artifacts disappear after 30 days). Each PR adds its own file, so two open PRs
never conflict over the same last line (like changelog.d/). The metrics come
from tests/measure.sh via `make test` (build/test/metrics.txt).

  tests/metrics.py add <label>     add the latest measurement (tests/metrics.d/<label>.tsv)
  tests/metrics.py collect         move tests/metrics.d/ into tests/metrics.tsv (at a release)
  tests/metrics.py trend [key..]   show table and trend per metric
  tests/metrics.py check           say if the measurement is missing from the history

Run with `python3 -I` (like tests/check_json.py).
"""
import datetime
import glob
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
HISTORY = os.path.join(ROOT, "tests", "metrics.tsv")
FRAGMENTS = os.path.join(ROOT, "tests", "metrics.d")
MEASURED = os.path.join(ROOT, "build", "test", "metrics.txt")
COLUMNS = ["date", "label", "commit", "kernel_kib", "text_kib", "rodata_kib", "data_kib",
           "bss_kib", "ram_used_kib", "heap_kib", "ram_per_cpu_kib", "ram_per_thread_b",
           "kernel_selftest_kib"]
# Rows written before a column was added have one cell less: the new column
# is "-" (not measured) for them. kernel_selftest_kib: since the self-tests
# became the cargo feature `selftest`; kernel_kib is the release kernel from then on.
ADDED_LAST = 1
METRICS = COLUMNS[3:]
# Metrics that must be exactly equal for the same code (RAM varies a few KiB between runs).
EXACT = ["kernel_kib", "text_kib", "rodata_kib", "data_kib", "bss_kib", "kernel_selftest_kib"]
DEFAULT_TREND = ["kernel_kib", "ram_used_kib", "ram_per_cpu_kib", "ram_per_thread_b"]


def read_rows(path):
    rows = []
    with open(path, encoding="utf-8") as f:
        for line in f:
            if line.startswith("#") or not line.strip():
                continue
            cells = line.rstrip("\n").split("\t")
            if cells[0] == "date":
                if cells != COLUMNS[:len(cells)] or len(cells) < len(COLUMNS) - ADDED_LAST:
                    sys.exit(f"{path}: wrong columns: {cells}")
                continue
            if len(cells) == len(COLUMNS) - ADDED_LAST:
                cells += ["-"] * ADDED_LAST
            if len(cells) != len(COLUMNS):
                sys.exit(f"{path}: row with {len(cells)} columns, expected {len(COLUMNS)}: {line!r}")
            rows.append(dict(zip(COLUMNS, cells)))
    return rows


def fragment_files():
    return sorted(glob.glob(os.path.join(FRAGMENTS, "*.tsv")))


def fragment_order(row):
    # By date, then by PR number in the label ("PR #60"), then by label. A
    # label without a PR number (a release, "v0.4") comes after the PRs of
    # its date: it measures what they merged.
    m = re.search(r"#(\d+)", row["label"])
    return (row["date"], int(m.group(1)) if m else float("inf"), row["label"])


def read_history():
    """metrics.tsv in file order, then the fragments sorted (see fragment_order)."""
    fragments = [r for path in fragment_files() for r in read_rows(path)]
    return read_rows(HISTORY) + sorted(fragments, key=fragment_order)


def fragment_name(label):
    slug = re.sub(r"[^a-z0-9]+", "-", label.lower()).strip("-")
    if not slug:
        sys.exit(f"The label {label!r} gives an empty file name.")
    return os.path.join(FRAGMENTS, slug + ".tsv")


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
    # One file per label: running `add` again for the same PR replaces its row.
    path = fragment_name(label)
    os.makedirs(FRAGMENTS, exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        f.write("\t".join(row) + "\n")
    print(f"Added to {os.path.relpath(path, ROOT)}:", " ".join(row))


def cmd_collect(args):
    """Append the fragments to metrics.tsv in history order and remove them."""
    files = fragment_files()
    rows = sorted((r for path in files for r in read_rows(path)), key=fragment_order)
    with open(HISTORY, "a", encoding="utf-8") as f:
        for r in rows:
            f.write("\t".join(r[c] for c in COLUMNS) + "\n")
    for path in files:
        os.remove(path)
    print(f"Moved {len(rows)} rows from tests/metrics.d/ into tests/metrics.tsv.")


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
        msg = (f"The measurement differs from the last row of the metrics history ({last['label']}): "
               + ", ".join(changed) + ". Add a row with `make metrics-add LABEL=...`.")
        if os.environ.get("GITHUB_ACTIONS"):
            print(f"::notice title=Metrics history::{msg}")
        else:
            print(msg)
    else:
        print(f"The measurement matches the last row of the metrics history ({last['label']}).")


def main():
    commands = {"add": cmd_add, "collect": cmd_collect, "trend": cmd_trend, "check": cmd_check}
    if len(sys.argv) < 2 or sys.argv[1] not in commands:
        sys.exit(__doc__)
    commands[sys.argv[1]](sys.argv[2:])


if __name__ == "__main__":
    main()
