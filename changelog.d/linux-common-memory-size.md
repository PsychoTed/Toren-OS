### Groundwork for a common memory size that Linux programs see (ADR-0068)

`/proc/meminfo` and the `sysinfo` call now take the memory they report through one helper, `layout::seen_memory`.
A new `Config::common_memory` setting, kept across `fork` and `execve`, lets the host tell a program a fixed total
memory size in place of the real amount, the same on every Toren machine, so that a web page cannot tell two machines
apart by their memory (ADR-0068, fingerprint protection). Only the total is replaced; free and available memory stay
real but are held to no more than the total, so a program can still notice a lack of memory. A test checks that the two
paths report the same total.

The setting is off everywhere for now, so no program sees a changed value yet. Turning it on for the browser and apps,
and the size to use (8 GiB against the real amount, measured at 4 GiB and 2 GiB of memory), follow in a later change
once the size has been measured on real hardware.
