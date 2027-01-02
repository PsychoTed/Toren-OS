# ADR-0057: The kernel has UTC, and each program shows the user's time zone

- **Status:** Decided by John on 2026-12-23
- **Type:** Architecture
- **Supplements:** [ADR-0028](0028-settings-storage-and-themes.md), [ADR-0056](0056-the-clock-from-the-network.md)
- **Date:** 2026-12-23

## Context

The network sets the clock (ADR-0056), and it is right, but in UTC: an hour or two behind the clock on the wall in
Sweden. The user should choose a city once, and summer time should follow by itself.

Which offset a place has is decided by governments, sometimes a few weeks ahead. The IANA time zone database follows that,
is in the public domain, and is what Linux, macOS, Android and most programming languages use.

## Decision

1. **UTC everywhere but on the screen.** The kernel, file times, logs and what programs send each other stay in UTC. A
   program turns a time into local time when it shows it. There is no new system call, and the kernel does not know the zone.
2. **One setting.** `locale.timezone` holds a name from the database, such as `Europe/Stockholm`. It is a setting of the
   system, as the language is, and the default is `UTC`. Every program that may read settings may read it.
   A name that this version of Toren does not know means UTC, and stays in the file for a newer version.
3. **The rules are part of the programs.** The crate `user/toren-time` has the tables, about 30 KiB, without allocation
   or `unsafe`. `tools/timezones.py` makes them from a version of the database with a pinned checksum. They have the rule that
   each zone follows from now on, and the changes since 2000 that the rule does not give. A test compares every zone, about
   every 13 days from 2000 to 2099, with what Python's own `zoneinfo` says about the same database.
4. **Where it shows.** The clock on the desktop, `time`, `date` and `locale` in the shell, and the times in Files. A change
   shows at once. While no zone is chosen, everything is as before.
5. **A PC whose own clock (the RTC) has local time**, as Windows keeps it. Toren does not write the RTC (ADR-0056).
   - When the network has set the clock, the RTC no longer matters: UTC is known, and the zone is added to it.
   - Before that, and on a computer that is never online, Toren cannot know what the RTC shows. It takes it as UTC, so with
     a zone chosen the clock would be one or two hours ahead. `system.hardware_clock = "local"` says that the RTC has
     local time; then it is shown as it is.
   - Toren does not guess from the presence of Windows or of its disks: Windows can be told to use UTC, and a wrong guess is
     harder to understand than a setting.
6. **In Settings** the user chooses a city from a list, or types the start of its name, or of its country's. The
   names are those of Unicode CLDR in the user's language, made into `apps/settings/src/places.txt` by `tools/places.py`.
   The Settings app cannot write settings. It asks its log worker (ADR-0046 section 5), which can already change the
   settings that a shell can, and takes only these two from the app: the zone, and what the RTC shows.

## Alternatives considered

- **Zone rules in the kernel**, or an offset that the kernel adds: more to trust and to keep up to date in the most
  privileged part, and one offset is wrong for every file time from the other half of the year.
- **A service that converts times:** one copy of the tables, but a call for each time in a list of files, and one more
  thing that can fail to answer.
- **The compiled files of the database (`/usr/share/zoneinfo`):** needed for Linux programs some day, but native programs
  should not need a file, a parser and a permission to show a time.
- **A crate (`jiff`, `chrono-tz`):** good, but large for what is needed, and they bring their own copy of the database, which
  would then be updated at their pace.
- **Choose the zone from the network address:** tells a third party where the user is.

## Consequences and accepted drawbacks

- New rules reach the user with a new version of Toren. If a country changes its time and Toren is not updated, its clock is
  wrong. `tools/timezones.py` should be run before each release.
- Times before 2000 are shown with the offset of the start of 2000.
- Each program that shows a time has a copy of the tables.
- If the user says that the RTC has local time and it has not, the desktop's clock shows UTC. It cannot tell the difference,
  even when the network has set the clock. `time` in the shell can, and is right then.
- File times written before the network has set the clock, on a PC whose RTC has local time, are wrong by the zone. That was
  so before.
- Linux programs have it since 2027-01-02 as `/etc/localtime` and `/etc/timezone`, from the same setting, when they start ([COMPATIBILITY.md](../COMPATIBILITY.md)).
- Not covered yet: times on foreign
  file systems, the choice of a zone in the installer, and 12-hour clocks.
