### Linux programs: small reads of files

- A program that reads a file a little at a time gets 64 KiB at once from the file service, and uses them for as long as nobody changes the
  file (ADR-0079). Browsers take films apart that way, and Firefox stood still for up to a second at a time.
- The last process that has an open file keeps the position in it itself, also if the file came from another process.
