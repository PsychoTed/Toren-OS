### ACPI: a computer with much firmware memory gets all of it copied (DOS-316)

- The copy that the firmware's methods read from may be 64 MiB, was 16. A desktop with a Ryzen 7 3700X has 23 MiB, and the answers were guessed there. The memory is given back about half a minute after the start.
