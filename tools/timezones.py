#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Generate the time zone tables in user/toren-time/src/tables.rs (ADR-0057).

The source is the IANA time zone database (public domain), as the compiled files of the PyPI
package `tzdata`. A new version:

    pip download --no-deps tzdata==2026.6 -d /tmp/tz
    python3 tools/timezones.py /tmp/tz/tzdata-*.whl

Then update VERSION and SHA256 here, and run `cargo test -p toren-time` in user/.

The tables hold the rule that each zone follows from now on, and the changes since 2000 that the
rule does not give. Times before 2000 get the offset of 2000-01-01.
"""
import datetime
import hashlib
import io
import pathlib
import re
import struct
import subprocess
import sys
import zipfile
import zoneinfo

VERSION = "2026.6"
SHA256 = "0a10eec6e13ef16b627fabed9a5f2ba61a62b1c67f327305f4e7e412a70b4aec"
OUT = pathlib.Path(__file__).resolve().parent.parent / "user/toren-time/src/tables.rs"
START = 946_684_800  # 2000-01-01
END = 4_102_444_800  # 2100-01-01
# No places, but what a machine without a zone would say.
SKIP = {"Factory"}


def read_tzif(data):
    """The changes [(unix, offset)], the first offset, and the rule for what comes after."""
    def counts(at):
        assert data[at:at + 4] == b"TZif"
        return struct.unpack(">6l", data[at + 20:at + 44])
    isut, isstd, leap, times, types, chars = counts(0)
    at = 44 + times * 5 + types * 6 + chars + leap * 8 + isstd + isut
    isut, isstd, leap, times, types, chars = counts(at)
    at += 44
    when = struct.unpack(f">{times}q", data[at:at + 8 * times])
    at += 8 * times
    which = data[at:at + times]
    at += times
    offsets = [struct.unpack(">lbB", data[at + 6 * i:at + 6 * i + 6])[0] for i in range(types)]
    at += 6 * types + chars + leap * 12 + isstd + isut
    return [(t, offsets[i]) for t, i in zip(when, which)], offsets[0], data[at:].decode("ascii").strip()


def parse_rule(text):
    """A POSIX TZ string as (standard, summer, start, end) in minutes; start and end are
    (month, week, weekday, minute of the day), or None without summer time."""
    name = r"(?:<[^>]+>|[A-Za-z]+)"
    clock = r"[+-]?\d+(?::\d+)?"
    found = re.fullmatch(rf"{name}({clock})(?:{name}({clock})?,M([\d.]+)(?:/({clock}))?,M([\d.]+)(?:/({clock}))?)?", text)
    if not found:
        raise ValueError(f"a rule of another form: {text}")

    def minutes(clock):
        hours, _, rest = clock.lstrip("+-").partition(":")
        value = int(hours) * 60 + int(rest or 0)
        return -value if clock.startswith("-") else value

    standard = -minutes(found[1])
    if not found[3]:
        return standard, standard, None, None
    summer = -minutes(found[2]) if found[2] else standard + 60
    day = lambda date, time: (*map(int, date.split(".")), minutes(time or "2"))
    return standard, summer, day(found[3], found[4]), day(found[5], found[6])


def rule_changes(rule):
    """The changes that a rule gives from 1999 to 2100."""
    standard, summer, start, end = rule
    if not start:
        return []
    changes = []
    for year in range(1999, 2101):
        for (month, week, weekday, minute), before, after in ((start, standard, summer), (end, summer, standard)):
            first = datetime.date(year, month, 1)
            day = first + datetime.timedelta((weekday - first.isoweekday()) % 7 + 7 * (week - 1))
            while day.month != month:
                day -= datetime.timedelta(7)
            days = (day - datetime.date(1970, 1, 1)).days
            changes.append((days * 86_400 + (minute - before) * 60, after * 60))
    return sorted(changes)


def offset_at(changes, first, when):
    return next((offset for time, offset in reversed(changes) if time <= when), first)


def history(changes, first, rule):
    """The changes since 2000 up to where the rule takes over, or [] if it always did."""
    later = rule_changes(rule)
    at_start = offset_at(later, rule[0] * 60, START)
    by_rule = lambda t: offset_at(later, at_start, t)
    # What the file says, with the rule from its last change.
    last = changes[-1][0] if changes else START
    real = [c for c in changes if c[0] > START]
    real_at = lambda t: offset_at(changes, first, t) if t <= last else by_rule(t)
    points = sorted({START} | {t for t, _ in real} | {t for t, _ in later if t > START})
    points = [p for t in points for p in (t - 1, t) if p >= START]
    wrong = [t for t in points if real_at(t) != by_rule(t)]
    if not wrong:
        return []
    out = [(START, real_at(START))]
    for t in points:
        if real_at(t) != out[-1][1]:
            out.append((t, real_at(t)))
        if t > wrong[-1]:
            break
    else:
        raise ValueError("the rule never takes over")
    # The rule takes over at the last point: it must agree there.
    assert t > wrong[-1] and real_at(t) == by_rule(t)
    if out[-1][0] != t:
        out.append((t, real_at(t)))
    return out


def checksum(zones, wheel):
    """FNV-1a over the offsets that Python's own zoneinfo gives; the Rust test computes the same."""
    value = 0xCBF29CE484222325
    for name in zones:
        zone = zoneinfo.ZoneInfo.from_file(io.BytesIO(wheel.read(f"tzdata/zoneinfo/{name}")))
        for step in range((END - START) // SAMPLE):
            when = datetime.datetime.fromtimestamp(START + step * SAMPLE, datetime.timezone.utc)
            quarters = int(when.astimezone(zone).utcoffset().total_seconds()) // 900
            value = (value ^ (quarters & 0xFF)) * 0x100000001B3 % 2**64
    return value


# Prime, about 13 days: it meets all hours of the day and every month.
SAMPLE = 1_123_457


def main(path):
    raw = pathlib.Path(path).read_bytes()
    if hashlib.sha256(raw).hexdigest() != SHA256:
        sys.exit(f"{path} is not tzdata {VERSION}")
    wheel = zipfile.ZipFile(io.BytesIO(raw))
    zones = sorted(set(wheel.read("tzdata/zones").decode().split()) - SKIP)
    # The default is number 0, so that a value of 0 is always a zone.
    zones.remove("UTC")
    zones.insert(0, "UTC")
    rules, histories, picks = [], [[]], []
    for name in zones:
        changes, first, footer = read_tzif(wheel.read(f"tzdata/zoneinfo/{name}"))
        rule = parse_rule(footer)
        past = history(changes, first, rule)
        for table, item in ((rules, rule), (histories, past)):
            if item not in table:
                table.append(item)
        picks.append((rules.index(rule), histories.index(past)))
    assert len(rules) < 256 and len(histories) < 256 and len(zones) < 65536
    starts, times, offsets = [0], [], []
    for past in histories:
        for when, offset in past:
            assert when % 60 == 0 and offset % 900 == 0
            times.append(when // 60)
            offsets.append(offset // 900)
        starts.append(len(times))

    def rust_rule(rule):
        day = lambda d: "None" if d is None else "Some(Day(%d, %d, %d, %d))" % d
        return f"    Rule({rule[0]}, {rule[1]}, {day(rule[2])}, {day(rule[3])}),"

    def numbers(values):
        lines, line = [], "   "
        for value in values:
            if len(line) + len(str(value)) + 2 > 100:
                lines.append(line)
                line = "   "
            line += f" {value},"
        return "\n".join([*lines, line])

    out = f"""// SPDX-License-Identifier: MIT OR Apache-2.0
// @generated by tools/timezones.py from the IANA time zone database (public domain), PyPI
// package tzdata {VERSION}. Do not edit.

use crate::rule::{{Day, Rule}};

/// The zones' names, one per line: UTC, then in alphabetical order.
pub static NAMES: &str = "\\
"""
    out += "\\n\\\n".join(zones) + '";\n'
    out += f"""
/// For each zone its place in [`RULES`].
pub static ZONE_RULES: [u8; {len(zones)}] = [
{numbers(a for a, _ in picks)}
];

/// For each zone its place in [`HISTORY`].
pub static ZONE_HISTORY: [u8; {len(zones)}] = [
{numbers(b for _, b in picks)}
];

pub static RULES: [Rule; {len(rules)}] = [
""" + "\n".join(map(rust_rule, rules)) + f"""
];

/// History `n` is `HISTORY[n]..HISTORY[n + 1]` in the two tables below.
pub static HISTORY: [u16; {len(starts)}] = [
{numbers(starts)}
];

/// When the time changed, in minutes since 1970.
pub static CHANGES: [u32; {len(times)}] = [
{numbers(times)}
];

/// What it changed to, in quarters of an hour from UTC.
pub static OFFSETS: [i8; {len(offsets)}] = [
{numbers(offsets)}
];

/// What the test compares with: see `checksum` in the generator.
#[cfg(test)]
pub const CHECK: (i64, i64, i64, u64) = ({START}, {END}, {SAMPLE}, {checksum(zones, wheel):#x});
"""
    OUT.write_text(out, encoding="ascii")
    subprocess.run(["rustfmt", "--edition", "2024", OUT], check=True)
    print(f"{len(zones)} zones, {len(rules)} rules, {len(histories)} histories, {len(times)} changes")


if __name__ == "__main__":
    main(sys.argv[1])
