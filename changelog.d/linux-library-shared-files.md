### Linux library: files that several programs share in memory

- Linux programs that map the same file with `MAP_SHARED` see each other's changes, as do those that read and write it. `wineserver` tells the Windows programs things that way. Toren itself cannot do this yet (`docs/COMPATIBILITY.md`, kernel item 8b); its answers are as before.
