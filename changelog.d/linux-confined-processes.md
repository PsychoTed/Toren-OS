### Linux programs: the service can refuse a process that is locked in (ADR-0063, step 1 of 6)

- The service that the programs of one `linux` command share can mark a process as confined. It keeps what it holds, and gets no files by name or number, no named sockets, no windows, and no way to
  other programs than those that it starts. The mark goes with every copy and cannot be taken away. No Linux call uses it yet, so Chromium still runs with `--no-sandbox`.
- A file that is sent to a confined process can be read or written only as the sender had it open.
- Fixed: a Linux process could ask the service for the way of a process that another one was just starting, and then speak in its name.
