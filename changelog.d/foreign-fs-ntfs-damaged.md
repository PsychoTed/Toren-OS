### Review finding DOS-282: damaged NTFS disks

- Listing or reading a damaged NTFS disk now ends with an error message. Before, a wrong number in a directory, or a bad sector, could stop the `foreign` command with a crash, and a number could make it ask for 4 GiB of memory. Toren carries a patched copy of the `ntfs` library for it.
- A new test puts wrong numbers near the limits into NTFS records, and the tests for bad sectors now cover NTFS too. The damage tests print the failing case again.
