### A smaller ISO and a smaller system on the disk (#920)

- The kernel and the programs no longer carry the names and debug data that a running Toren never reads. The ISO is 123 MB instead of 139, and the installed system 8 MB smaller. The build keeps that data in `build/symbols/<commit>/`, so that crash logs can still be traced (docs/TESTING.md, "Crash logs").
