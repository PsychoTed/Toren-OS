### Tests: the kernel on an installed disk has no symbols (DOS-355)

- The cases that install Toren and start the disk put a kernel with test cases on it, 6.6 MB of it symbols and debug data. The system partition (109 MiB) no longer has room for that, so `install-plain` failed in CI with "Disk full" in the log, now and then at first and then every time. The kernel that people get never had them, and now the one in the test has none either.
