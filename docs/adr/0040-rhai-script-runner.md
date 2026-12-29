# ADR-0040: The Rhai script runner: one process per script, no capabilities, fixed limits

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Architecture
- **Date:** 2026-12-21
- **Supplements:** [ADR-0011](0011-rhai-user-mode.md), [ADR-0030](0030-process-spawn.md), [ADR-0033](0033-app-toolkit-api.md)

## Context

ADR-0011 chose Rhai for automation: in user mode, separate from the shell's command language, with
its own capabilities and limits for time, memory and recursion, and file or network access only
through explicit capabilities. ROADMAP 0.7 asks for "Rhai in user mode with resource limits".
ADR-0033 keeps the GUI binding until the toolkit API has carried real apps (the binding stays
behind `unstable-rhai` until then).

Facts checked on 2026-12-21: `rhai` 1.27.0 (released 2026-10-21) is MIT OR Apache-2.0 and builds
with its `no_std` feature for `x86_64-unknown-none`. `no_std` implies `no_time` (no clock inside
the engine).

## Decision

1. **First use: scripts started from the shell.** `rhai <file> [arguments]` in the user shell
   starts `rhai-runner` (`user/rhai-runner`, a boot module the kernel hands the shell as
   `image-rhai`) as a child with `KILL_ON_CLOSE`. Ctrl+C in the shell ends it. The GUI binding
   comes later, on top of the frozen toolkit API, never in parallel with it.
2. **One process per script, and the script holds no capability.** The runner receives only the
   shell's `tfs` endpoint, reads the script file through it (at most 256 KiB, UTF-8) and closes
   it before the script's first operation. What a script can reach is exactly what the runner
   registers: the Rhai language with its standard package (strings, arrays, maps, maths, blobs),
   `print`, `debug`, the constant `ARGS` (its arguments, strings) and `exit(code)`. No files,
   network, clock, processes, `import` (feature `no_module`), custom syntax or `eval`. Integers are 64-bit only (`only_i64`).
   Capabilities for scripts (a file, a folder, the network) come later, each as an explicit
   grant the shell or a powerbox-style prompt passes to the runner (ADR-0011, ADR-0027); never a
   path the script names.
3. **Fixed limits** (`user/rhai-runner/src/script.rs`, `LIMITS`), enforced by the engine:
   10 million operations, 60 seconds wall time (checked every 4096 operations against
   `clock_get`), 48 nested calls, expression depth 64 (32 inside functions), 1 MiB per string,
   100 000 elements per array or map, 1024 variables, 256 functions, and 12 MiB of memory
   in all (looked at before every operation, since 2026-12-24). The process has a 16 MiB heap
   and a 4 MiB stack for the engine; running out of heap ends the process and nothing else. A
   later `rhai --limit` may only lower these.
4. **Output and errors.** Script output goes to the console with control characters other than
   tab replaced (a script cannot move the cursor or clear the screen). The runner's own messages
   (usage, file errors, the place of an error, which limit stopped a script) come from
   `user/rhai-runner/i18n/*.ftl` in the shell's language. Rhai's own error detail (such as
   "Variable not found: x") is English text from the crate and is shown as data inside the
   translated message; translating it means mapping Rhai's error kinds to message IDs, left for
   later. Exit code: 0, the code passed to `exit` (0 to 255), or 1 on any error.
5. **Size.** The runner is a separate program; the kernel gains only the boot-module grant.
   Measured on 2026-12-21: `rhai-runner` is 1.6 MiB of code (release, one codegen unit, symbols
   stripped), under the shell's 4 MiB image limit.
6. **Licences.** Rhai and every crate it links are MIT, Apache-2.0, Zlib (`foldhash`) or CC0-1.0
   (`tiny-keccak`, build time only, through `const-random`). Rhai always lists `smartstring`
   (MPL-2.0) as a dependency; the runner turns on Rhai's `compact_str` feature (MIT) instead, so
   no `smartstring` code is linked (checked: no `smartstring` symbol in the binary). `deny.toml`
   names these three exceptions.

## Alternatives considered

- **Rhai inside the shell process.** Smaller (no second copy of the console code), but then a
  script runs with every capability the shell holds (spawner, power, system information, the
  file service). A separate process makes "no capability" a fact the kernel enforces, not a
  promise of the bindings.
- **The GUI binding first.** ADR-0033 rules it out until the API is frozen: every change would
  be made twice.
- **Lua.** ADR-0011's fallback. Rhai needs no C toolchain, has the limits built in and is
  `no_std`.
- **Passing the script as a memory object instead of the `tfs` endpoint.** Holds no file
  capability even while loading, but the shell would have to read the file itself; the runner
  closing the endpoint before running the script gives the same result with less code. Revisit
  when the shell reads files itself.

## Consequences and accepted drawbacks

- Rhai does not measure a map that grows through `m[key] = value` with a new key until the map
  is used again, so the size limit does not stop that loop; the memory limit does (DOS-226, #617).
- Rhai's error details stay English until mapped to message IDs.
- The operation limit is a count, not a cost: a string operation on 1 MiB counts as one. The
  wall-time limit and the heap bound what that leaves.
- The script API reference (what a script can call) is generated from the runner's own
  registrations and checked in CI, so it cannot go stale.
