# Toren theme handoff for Claude

Snapshot of main at `8e033f3`. Read [Themes](THEMES.md) for the format and
commands and [Security model](SECURITY_MODEL.md) before touching the reader.

## Start here

1. Check [PR #671](https://github.com/PsychoTed/Toren-OS/pull/671) with
   `gh pr checks 671`. It was open at handoff. Reuse its save operation.
   An [apps job](https://github.com/PsychoTed/Toren-OS/actions/runs/51023952529/job/157530693685)
   timed out waiting for Moves 1 in Halo Deal after 60 seconds. Compare #620
   and check the other run before attributing the failure to themes.
2. Coordinate [GUI-169 #670](https://github.com/PsychoTed/Toren-OS/issues/670)
   with the kernel owner. Leave `kernel/` to the ASLR thread (#637).
   While waiting, the GUI file picker wrapper and cancellation tests can proceed.
3. Use one PR per step, leave merging to the maintainer and file an issue for
   each new finding. Include a changelog fragment, test evidence, release sizes
   for changed binaries and screenshots for visual changes. Localize UI in
   English and Swedish. Coordinate any ABI bump so only one is pending.

## Already on main

- #588 and #595 introduced the colour audit, Night, Day, High Contrast and
  ten role overrides. See `gui/check-colours.py`, `user/toren-settings/src/appearance.rs`,
  `user/settings-server/src/{document,server}.rs` and `user/shell/src/target/settings.rs`.
  Validate the complete palette and write up to 27 settings atomically in one
  scope. Preserve 4.5:1 text contrast, 7:1 in High Contrast, glass off in High
  Contrast and OKLab ΔE ≥ 0.10 from security colours for explicit custom colours.
  Trusted surfaces and frames use fixed colours in
  `user/gui-control-server/src/trusted_colors.rs`.
- #607 and #613 added rounded corners, shadows and cached wallpaper blur.
  See `window_style.rs`, `glass.rs` and [4K measurements](GUI-GLASS-4K.md).
  Keep trusted frames visible. Measure fullscreen 4K memory and corner costs
  again if changing rendering.
- #619, #622–#624, #630 and #634 cover Start, hover categories, dock, status
  and focused title bars. Start defaults to top left, status to top right and
  dock to bottom centre. Keep panel placement and auto-hide independent of
  colours. Preserve six ordered dock pins by app ID, including missing apps.
- #654 and #658 added private snapshots. Try `theme export day review`,
  `theme list`, `theme check review`, `theme set review`, then `theme reset`.
  Reset keeps files. `theme replace review` explicitly replaces an existing
  snapshot with the current style. `theme delete review` removes it.
  Export here saves privately. Sharing files through a GUI is still pending.
  The limit is eight snapshots. IDs use 1–32 lowercase ASCII letters, digits
  or hyphens, exclude bundled names and must match the internal ID.
  Panel height is validated at 24–64 but unused. Wallpaper gradients are reserved.
- #659 improved settings error reporting. #660 added fuzzing, #661 isolated
  parsing and #664 separated rejection reasons and guarded the compositor.
  Use `toren-settings` exclusively for persistence so ADR-0038 can move storage.
  Installed systems persist across reboot. RAM sessions lose changes.

## Separate work in #671

See the [design on the PR branch](https://github.com/PsychoTed/Toren-OS/blob/3f287ab527b2ee9012b6b7f2b592a079f241a1ce/docs/THEME_IMPORT.md).
`Client::import_theme(id, &candidate, deadline)` in
`user/toren-settings/src/theme_file.rs` uses operation 13 with General authority.
The settings server serializes duplicate and quota checks in `server.rs`.
Its `theme.rs` revalidates the 116-byte numeric record, version, 27 typed values,
panel height, contrast and reserved colours. It saves canonical data only.
No overwrite, activation, revision bump or watcher notification occurs.

Prior local checks on #671 covered 51 tests, formatting, Clippy, one million
fuzz inputs and QEMU duplicate rejection with unchanged theme and revision.
After reboot, `theme check ok` succeeded and Night remained active.
Release bytes for GUI and reader were 689344 and 64232 respectively,
up from 689112 and 64144 on #664. Kernel stayed at 3600544 bytes.

## Remaining implementation, in order

1. Expose open and save picks in `apps/toren-app/src/window.rs` beyond AppData.
   Follow `gui/proto/src/pick.rs`, `apps/powerbox/src/service.rs` and
   `user/gui-control-server/src/picker.rs`. The GUI window with the files grant
   opens Powerbox on a recent user gesture. For import use
   `PickRequest::open_file(false, false)`. Accept one matching FileChosen,
   wait for PickEnded Done and close handles on cancellation or protocol errors.
2. Integrate the worker once #670 is available. Existing IPC can transfer a
   transferable read-only TFS file capability over SEND | GRANT. Only shells
   including PTY shells hold spawner and launcher today (see `kernel/src/user_shell.rs`).
   The GUI terminal, compositor session launcher, settings server and Powerbox
   lack that pair. Do not add a terminal-to-shell channel.
   Boot must provide a private worker RECEIVE endpoint, designated GUI SEND |
   GRANT, a one-child spawner and pinned read-only reader image with length.
   Adapt `user/theme-reader/src/lib.rs` to avoid broad launcher access. Prefer
   import-only settings authority. No new syscall is expected. Check address
   windows against ASLR before integration.
3. Bound worker reads by time and 65536 bytes. Verify a regular read-only
   handle, close it promptly and validate the destination ID independently of
   paths. The isolated child in `user/theme-reader/src/main.rs` gets only input
   and bounded output memory. Never wait for its two-second deadline on the
   compositor loop. Accept `user/toren-settings/src/reader.rs` output only on
   clean exit. On timeout, crash or malformed output discard everything.
   Show distinct errors for syntax, contrast, reserved colours, file size,
   strings over 128 bytes and integer overflow. Save via #671. Apply separately.
4. Implement sharing via Powerbox SaveFile. Write a consistent style snapshot
   without layout, replacing only the authorized file atomically. Never give
   settings-server broad folder access. Test cancellation, duplicate IDs, full
   quota, invalid files, worker failure, reboot and export/import round trips.
5. Discuss a graphical editor, preview/revert and the industrial and minimalist
   palette concepts with the maintainer before extending scope.

## Verification

Run from the repo root. See [Testing](TESTING.md) for prerequisites.

```sh
cargo test --locked --manifest-path user/Cargo.toml -p toren-settings -p settings-server -p shell -p theme-reader
python3 gui/check-colours.py
python3 -I tools/check-i18n.py .
tools/changelog.sh check
(cd user/settings-server/fuzz && cargo +nightly fuzz run theme seeds -- -max_total_time=60 -max_len=65537)
USER_CARGO_FLAGS=--no-default-features make iso USER_FEATURES=shell/test-theme-reader,theme-reader/test-reader
disk=$(mktemp)
truncate -s 64M "$disk"
python3 user/check-gui-control.py build/toren-x86_64.iso --test-settings reader --settings-disk "$disk"
```

Rebuild the ordinary image before running save then persisted on a second
fresh disk shared across those two boots. Keep the production limit at eight.
#657 failed on export 19 in a modified 32-slot build. Two reruns passed.
The four-second settings timeout remains a hypothesis. Capture the actual
error code if it recurs. Track #633 for Day glass, #608 for frame clicks,
#610/#611 for 4K, #636 for 175% scaling and review #655/#663 against merged work.
