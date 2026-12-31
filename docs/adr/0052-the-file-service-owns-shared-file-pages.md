# ADR-0052: The file service owns the pages of files that programs share

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Architecture, kernel interface
- **Supplements:** [ADR-0017](0017-personalities-and-abi-preparations.md) (requirement 5), [ADR-0042](0042-linux-personality-library-and-process.md), [ADR-0051](0051-a-service-for-what-linux-programs-share.md)
- **Date:** 2026-12-23

## Context

A Linux program can map a file with `MAP_SHARED`. What it stores there is seen by every program that maps or reads the file,
and what is written to the file is seen in the memory. Wine needs it: `wineserver` tells the Windows programs things in such a page.
In a run of the small Windows program from our tests, Wine 9.0 shared one page that one process writes, and six files that are
only read, about 4 MB.

On Toren the files are in `tfs-server`, an ordinary process. The kernel knows nothing about files.

## Decision

1. **`tfs-server` makes the memory and pays for it**, in parts of 64 KiB, each a memory object. A program asks for a part of a
   file that it holds (`TREE_MAP`) and gets a capability to map it, only for reading unless it asks to write. Every program gets
   the same memory.
2. **While a part exists, it is what the file holds there.** The server reads the file from it, also for Toren's own programs,
   and copies every write and every new size into it.
3. **Nobody tells the server what programs store.** Before it saves, the server compares the parts that some program may write with the file
   (*2026-12-31:* with a copy of what the file holds there, in its own memory, so that nothing is read from the disk for it),
   page by page, and writes those that differ. That happens for `fsync`, `msync` and `sync`, when other changes are saved, and
   when the last program lets go of the file. A part without changes costs a comparison and no write to the disk.
4. **A part goes with the last program that holds the file.** The server then revokes the capabilities. If changes are lost because the
   disk fails, all parts go, like everything else that the programs have open.
5. **There are at most 96 parts** (6 MiB). When they are used up, the runtime gives a program that only opened the file for reading a copy,
   and any other program an error. *2026-12-24:* programs that would get a copy can take at most 64 of the parts, and get one at once of
   more than 1 MiB. Otherwise the fonts and tables that a large program only reads leave nothing for files that it writes to.
   *2026-12-31:* 896 parts (56 MiB). The browser in Steam's client maps 100 parts to write, 64 of them for one file. An app gets at most
   three times what is left for the others, so one that takes all it can gets 672.
   *DOS-351:* the parts, and what the file held in those that can be written, are in the memory for ordinary programs, not in the
   system's reserve. There are fewer while less than a sixteenth of the memory is left.
6. **The kernel maps a part of an object** (`mem_map_object`, argument 6, ABI 0.61), because programs map, unmap and protect single pages.
   A process can map 128 objects instead of 16 (1024 since ABI 0.71).
7. **Other access means mapping again.** For `mprotect` the runtime maps the pages anew, with a capability that has the right for it. A thread
   that uses the page in between gets a fault, waits for the lock, and tries again. A copy after `fork` maps everything
   again too, since memory objects are not copied.

## Alternatives considered

- **The service of the `linux` command owns the memory** (ADR-0051). Then programs of two commands would not see each other's changes, nor would `cat`
  in Toren's shell, and that service would have to read and write files.
- **A kernel that knows files** and asks a service for missing pages, as Linux does. It could load page by page and would know what was
  written. It is a much larger change in the kernel, and a fault would wait for a process that may be slow or gone.
  If private mappings are to share memory as well, this has to be looked at again.
- **Write-protected pages, to find out what changed.** The first write to each page would cost a fault and a message. Comparing 64 KiB is cheap
  as long as few parts can be written.
- **Smaller or larger parts.** One page per object would need thousands of capabilities. A megabyte would be much memory for the one page of Wine.

## Consequences

- What a program stores can be lost in a power cut until one of the moments in point 3. Linux promises no more, but writes such pages after
  about 30 seconds.
- After the end of a file there are zeros, where Linux gives `SIGBUS` for whole pages.
- One program can use up all parts. The others then get copies or errors, but lose nothing.
- Private mappings, among them glibc in every program, are still copies.
