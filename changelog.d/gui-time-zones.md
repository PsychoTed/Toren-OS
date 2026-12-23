### Time zones
- `settings set locale.timezone Europe/Stockholm` makes Toren show local time, and summer time follows by itself: in the
  desktop's clock, in Files, and in `time`, `date` and `locale` in the shell. The kernel, files and logs keep UTC. Choosing a
  city in Settings is the next step. ADR-0057.
- With a zone chosen, the desktop's clock shows only the time, without "RTC".
- `system.hardware_clock = "local"` is for a computer that is not online and whose own clock has local time, as is usual
  with Windows.
- `time --json` also has `local` and `timezone`.
- New crate `toren-time` with the rules of the IANA time zone database 2026f (597 zones, exact from the year 2000), made by
  `tools/timezones.py`.
