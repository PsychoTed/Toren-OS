With at most two cores, way 3 of `protection_set` (`guard`) keeps only virtual machines off others' cores, not programs that have given
up system calls. `sys_info` kind 7 tells it in bit 0 of the word at 4, which was always 0 (ADR-0075, amendment).
