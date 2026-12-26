### Apps are told a common memory size of 8 GiB (ADR-0068)

The memory cap from the previous change is now turned on: an app (anything launched with more than one
folder, which includes any app that can show web pages, not only a dedicated browser) is told a `MemTotal`
— and so a `deviceMemory`, `/proc/meminfo` and JS heap limit — capped at **8 GiB**, so every machine with
at least that much memory looks alike to a web page. A machine with less keeps its real, smaller size, and
an ordinary `linux` command keeps its real size either way. The cap only ever lowers the reported total,
never raises it, so it can starve no program; free and available memory stay real.

The 8 GiB value rests on a QEMU measurement at 10 GiB (the cap cost nothing measurable there) and on 8 GiB
being a common `deviceMemory` bucket; it has not yet been measured on real hardware with more than 8 GiB.
Its one cost is that a memory-hungry app (Blender, a large Java program) on a machine with more than 8 GiB
may size itself for 8 GiB and use less than it could; a per-app manifest field to lift the cap can be added
later if a program needs it.
