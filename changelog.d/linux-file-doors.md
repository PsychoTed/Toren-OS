### Linux programs: a capability for single files (ADR-0063, step 2 of 6)

- The file service can give out a door that leads only to certain files, each to read, to write or both. Whoever has it cannot look up, list, create, rename or remove anything.
- The service of a `linux` command can get such a door for a confined process, and keeps it in step with the files that the process holds. A file that is sent to it is added with the sender's rights, and one that it lets go of is
  taken away. No Linux call uses it yet, so Chromium still runs with `--no-sandbox`.
