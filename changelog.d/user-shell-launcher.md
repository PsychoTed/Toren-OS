### Shell in user mode, step 3: starting programs (`launch`, ABI 0.29)

- New syscall `launch` (43) and capability kind `launcher` (12) for the
  starts that stay in the kernel (ADR-0030 section 6). The request is a
  `u64` argument plus zero-separated UTF-8 strings (at most 4 KiB, copied in
  once); the kernel parses no command line (docs/ABI.md, "Launcher"). Ops:
  list boot programs, hand out a private copy of one as a memory object (for
  `process_spawn`), give a PCI function to a driver or take it back, start a
  program with the screen, start a session, read or set the console
  keyboard layout. Only the kernel creates `launcher` capabilities; the user
  shell gets one (not transferable).
- `process_ctl` op 4 returns a spawned child's process id.
- The user shell gains `run`/`start` and `pair` (plain user space:
  `launch` image + `process_spawn`, `pair` makes the endpoint itself),
  `driver`, `display`, `session [--desktop]`, `keymap` and `locale`, with
  English and Swedish texts in user space. `run --json`, `install`,
  `selftest`, `stress` and `crash` are not in it yet (step 4 / boot-line
  test cases); the kernel's built-in demo programs `hello` and `ticker` are
  not ELF files and stay kernel-shell only.
- libtoren: `launch::{programs, image, driver, revoke, display, session,
  keymap}` and `process_id`.
- The `user-shell` QEMU case runs the new commands (a spawned `elftest` and
  an `ipc-demo` pair must print their OK lines) and checks the capability
  gate, request parsing and PCI address rules. Its matcher now tolerates
  program output between a prompt and the next echoed line.
- Release kernel 576 -> 584 KiB (over the soft 512 KiB limit, as before):
  the launcher. The kernel shell's copies of these commands go in step 5.
