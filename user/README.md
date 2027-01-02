# Toren native IPC prototype

`libtoren` wraps ABI 0.5 capabilities, endpoint calls and notifications. It
has no heap dependency. Its non-Toren syscall backend returns `NotSupported`
so decoders and descriptor handling can be tested on a Linux host.

```sh
cargo test --locked --manifest-path user/Cargo.toml
cargo test --locked --manifest-path gui/proto/Cargo.toml
# The flags are those of `USER_RUSTFLAGS` in the Makefile.
LIBCRUX_DISABLE_SIMD128=1 LIBCRUX_DISABLE_SIMD256=1 \
RUSTFLAGS='-C relocation-model=pic --cfg curve25519_dalek_backend="serial"' \
  cargo build --locked --manifest-path user/Cargo.toml --release --target x86_64-unknown-none
python3 user/check-elf.py user/target/x86_64-unknown-none/release/ipc-demo-{client,server}
```

The loader must place the TSB1 startup block within one 4096-byte page. The `ipc-demo` handle
needs RECEIVE on the server and SEND + GRANT on the client. A sender must
remain alive during startup so the server can block waiting for the client.
The client derives a transferable SEND-only notification handle for the
server. A successful client prints `ipc-demo: OK` and exits with code zero.
The kernel-side launcher and shared memory are separate work.

## Demo protocol

Protocol 1, version 1. The 16-byte header described in IPC.md counts payload
bytes in its length field. Flags are zero. Request and success reply share
the same operation.

| Op | Request | Reply |
| --- | --- | --- |
| 1 | Little-endian u32 | Request value plus one |
| 2 | Bytes | Identical bytes |
| 3 | Empty, one notification handle | Empty, after signaling bit 1 |
| 0xffffffff | Reserved | Little-endian u32 error code 1 |

If the caller offers less than 20 bytes for a failed request, the server
returns an empty reply. Received capabilities are closed after each request.

The native GUI IPC demo attaches one memory-object capability to `RegisterBuffer` in
IPC slot zero. It transfers only READ and MAP. Submit sends a registered buffer
ID. The server maps the object
read-only and copies the frame into private scratch memory for verification.
The server unmaps the object before replying with `Released`, after which
the client can overwrite and resubmit it.

The first entry in Limine, **Toren OS**, starts on an empty desktop. Open the
terminal from the app launcher.
To try movable windows, start a managed session with
`session --desktop gui-control-server terminal`. Click a window to focus
it, drag its title bar to move it, and use the title bar's minus or close
button. Click a panel entry to restore and focus that window.

For the app launcher, run `session --desktop gui-control-server` in the
Toren shell. Tap Super or click **Apps**, then choose **Terminal** with
Enter or a mouse click. Click the new window or its panel entry to focus it.
Run the QEMU regression with the launcher test mode.

```sh
python3 user/check-gui-control.py build/toren-x86_64.iso --test-launcher
```

The launcher opens the terminal with up to 80 columns and 25 rows, depending
on the available display. The terminal follows the US or Swedish system keymap
and runs `help`, `ls`, `cat`,
`write`, `mkdir` and `rm`. Use the arrow keys, Home, End, Backspace and
Delete to edit a command. Page Up and Page Down browse scrollback. F9
selects the next window. The boot entry **Toren OS (text)** starts the console.

In Toren, run `session gui-control-server gui-control-client gui-control-client-alt`
to see two fixed 192 × 80 client windows. The compositor paints each copied
frame in its endpoint's rectangle and reports `Presented`. The `pair` demo
remains headless and reports `Discarded`.

`python3 user/check-gui-control.py build/toren-x86_64.iso` checks both windows
against a QEMU framebuffer dump. For the shared budget case, build with
`make iso TEXT_FIRST=1 USER_FEATURES=gui-control-server/test-budget,gui-control-client/test-budget`
and run the script with `--test-budget`. This build allows three registrations
total and two per client. Both clients stay connected while the fourth
registration is rejected.

For the combined close and resize test, build with
`make iso TEXT_FIRST=1 USER_FEATURES=gui-control-client/test-resize` and run the script
with `--test-close-resize`. The second client answers a close request with
`KeepOpen`. QEMU checks both windows before the first client acknowledges
its resize, then verifies the resized pixels and the unchanged second window.

After startup, GUI control clients can enumerate the output list with
`GetOutput { index }` (opcode 18), starting at zero. Each reply uses opcode 19
and gives a nonzero output ID, signed desktop position, and pixel dimensions.
A reply with no descriptor ends the list. Headless sessions have an empty
list. The current display capability supplies one output at (0, 0), and the
demo presents on that output.

`gui-control-pixels.rs` contains the demo's audited raw pixel access. In both
static, single-threaded executables, the demo keeps the two 48 MiB arenas
starting at offset `0x5000_0000` of the mapping window (`libtoren::window`) free for pixel objects, outside the ELF image and
stack (one window buffer of a whole 4K screen each, GUI-123).
This is a demo address-layout convention. The range is mapped only on demand
and the kernel rejects a map that overlaps existing pages. Pixel access uses raw volatile byte operations on the OS mapping and
never forms Rust references to the shared bytes.

## TFS file service

`tfs-server` owns one TFS pool with the volume `home`: on the virtio-blk disk when there is one it
may use, otherwise on an 8 MiB RAM device (about 4 MiB for file data). Which disks it formats or
mounts: [docs/STORAGE_DRIVERS.md](../docs/STORAGE_DRIVERS.md), "Which disks are served".
Its startup block holds the endpoint `tfs` with RECEIVE, and `block` (SEND + GRANT to the partition
server `part-server`, protocol 4 version 2 in `block-protocol.rs`, which serves only the disk's
Toren GPT partition, `gpt.rs`, and reaches the disk driver through the raw disk protocol in
`disk-protocol.rs`) when there is a disk, and `tfs-settings` with RECEIVE; the kernel
starts it at boot and keeps the only SEND capabilities, so the server never sees "no sender". It
maps a 16 MiB heap at `0x2000_0000` and serves `tfs` from a second thread on a 256 KiB stack at
`0x3000_1000` (the startup stack is too small for TFS) and `tfs-settings` from a third on a 256 KiB
stack at `0x3004_2000`. Both threads sleep in `recv` and take a lock (a notification used as a
semaphore) around each request, so requests are still handled one at a time. `tfs-client` runs one
command (`ls [--json] [path]`, `cat <path>`, `write <path> <text>`, `mkdir <path>`, `rm <path>`,
`mv <from> <to>`, `lsblk`) with a SEND capability derived from the kernel's and prints the result;
the shell starts it for its file commands. The folder of `cd` lives in the shell alone (`shell/src/cwd.rs`):
it makes every path absolute before the client sees it.

**Settings directories (ADR-0028).** `/system/settings` and `/user/settings` belong to
`settings-server`. Requests on `tfs` never reach them: reading, listing, writing, removing or
renaming anything in them, or writing a file in place of `/system` or `/user`, or renaming those,
fails with error 12. Requests on `tfs-settings` (the kernel gives a sender only to
`settings-server`) reach only the settings directories, and may create `/system` and `/user`.
Paths are checked after removing `.`, `..` and repeated `/`; TFS has no symbolic links and the
protocol no hard links, so the checked path is the path used (`tfs-server/src/access.rs`).

**Secrets (ADR-0048).** `tfs-secrets` (RECEIVE, optional; its own thread) reaches only `/system/secrets`, where `vm-host` keeps
the remembered Wi-Fi networks. No other endpoint reaches it, and `LIST` of `/system` does not show it there. In RAM
every change through it fails with error 25. On a disk that is not encrypted the server encrypts each file (`tfs-server/src/under_key.rs`) with a
key in `/config/keys`, which no client can reach, and a file is written with one request. `POOL_STATE` answers here too, with the state alone.

**Installed apps (ADR-0065).** `tfs-apps` (RECEIVE, optional; its own thread) serves the worker that starts installed apps for
the desktop. It reads `/apps`, opens folders there to read, and makes and opens the apps' own folders in `/user/apps/linux`.
`CLEAR` (79) removes a part of a folder in `/user/apps/linux/.files` at a time, where programs that are not installed write.
Every other path and request fails with error 12.

**Encrypted pools.** A pool with key slots (docs/TFS.md, "Key slots") is not mounted at start:
the server checks for the key area first (reading only) and keeps the disk **locked**. Every file
request then fails with error 14, and the files are never kept in RAM instead. A fourth endpoint,
`tfs-unlock` (RECEIVE, optional; its own thread on a 256 KiB stack at `0x3008_3000`), takes
`UNLOCK` with the recovery key or a password and mounts the pool; a wrong secret leaves it
locked for the next try. The request buffer is wiped after each request; the secret is never
kept. Argon2id may use at most the memory in the argument `argon2-kib=<KiB>`: the kernel passes
half the RAM free at start, at most 1 GiB, and raises the server's page limit by that much. The
working memory is mapped for the unlock alone and given back right after (allocations of 32 MiB
or more each get their own mapping, `tfs-server/src/heap.rs`). A password slot that needs more is
skipped (error 16); the recovery key needs no Argon2id. Only `unlock` (below) and the
managed compositor get a sender on `tfs-unlock`, the latter for `SYSTEM_ASKED` and `SYSTEM_UNLOCK`.

**What comes with Toren (`tfs-server/src/shipped.rs`).** `/system/assets` lists `logo.png` (in the program itself)
and, in a boot with a desktop, `wallpaper.png` (the boot module, given as `wallpaper` with its length in the argument
`wallpaper=<bytes>`). They are not on the volume. `LIST`, `READ` and read grants see them; every change is refused. `SYSTEM_OWN` (op 74) says
whether the user has a file of their own in the place of one of them. The kernel asks for the wallpaper before the desktop
starts, with `tfs-client own-file <path>`: that copies the file into the memory object `copy`, and its exit code is the length.

**Per-object access for the powerbox (ADR-0037).** A fifth endpoint, `tfs-powerbox` (RECEIVE and
SEND, transferable, since a badged child needs its parent's SEND; its own thread on a 256 KiB stack at `0x300C_4000`), serves the powerbox. Unbadged
it is an ordinary client (`tfs`'s path ops, never the settings directories) plus `GRANT` (op 10):
rights (read, or read-write), an app number and a path give a grant row `{TFS object number, kind,
rights, app, name}` under a new badge, and the reply carries a send capability on the same
endpoint with that badge plus the object's and its folder's numbers (protocol 3, version 3,
`tfs-protocol.rs`). `GRANT_OBJECT` (op 13) grants by those two numbers instead of a path, so a grant
the user kept (ADR-0037 step 4b) follows the file through renames; it refuses an object in or
below a settings directory, `/config/powerbox`, the powerbox's own directory, which no other
client can reach, or `/config/unlinked` (below). A badged call reaches only its
row's object: `STAT`, `READ_AT`, `LIST_AT`, `OPEN` (a relative path below a folder, no `.` or
`..`, never into a settings directory, rights at most the folder's), `CREATE`, and
`REPLACE_BEGIN`/`_CHUNK`/`_COMMIT`, which stage up to 1 MiB in memory (2 MiB for all saves at once)
and rewrite the file in one TFS transaction, so the file keeps its object number and every grant to
it. For the file manager (ADR-0045), `LIST_BELOW`, `REMOVE_BELOW`, `RENAME_BELOW`, `COPY_BELOW` and
`MKDIR_BELOW` (ops 28-32) take relative paths below a granted folder and make no rows. `TRASH_*` (ops
33-36) are the user's trash can, for the home folder's grant alone. No op that
goes down from a folder reaches a settings directory, `/user/apps`, where the apps' private data is,
or `/user/.trash`.
TFS never reuses object numbers, so a grant follows renames and fails with error 2 once the
file is deleted; badges are never reused, so after `REVOKE` (one row, with every row opened or
created through it) or `REVOKE_APP` (every row of an app) a capability fails with error 18 for good. At most 4,096 rows, 1,024 per app; rows live
in memory and are gone at restart. The client side is the L3 crate `toren-fs` (`FileHandle`,
`Grantor`). The kernel gives an unbadged sender only to the powerbox (`apps/powerbox`) and to the
test case `tfs`, whose `tfs-client powerbox-check <folder>` grants a folder and then works only
through the badged capabilities.

**Snapshots of changes to the system.** `CHANGES_SAVE`, `_LIST`, `_BACK` and `_FORGET` (ops 15-18, the
powerbox alone; `tfs-server/src/changes.rs`) save the volume `system-local` as it is, list the ten latest,
go back to one and remove one (ADR-0064). The first save makes the volume. The user's files are in another
volume and never go back. Nothing uses these ops yet.

**The user's own files instead of the shipped ones.** `SYSTEM_CHANGE` (op 37) copies a file of the home into
`system-local`, and `/system/assets` then shows it in place of the original; `SYSTEM_RESTORE` (38) removes it
and `SYSTEM_CHANGES` (39) lists them. They work through a grant that may write the whole home, and the first two
only once the user has unlocked the system for that grant (`tfs-server/src/gate.rs`): the file manager asks with
`SYSTEM_ASK` (70), and `SYSTEM_UNLOCK` (73) on `tfs-unlock` takes the password, saves a snapshot and opens for ten
minutes. After five wrong passwords there is a wait. The compositor's view behind Ctrl+Alt+Del sends it. Beside
the user's file lies the SHA-256 of the original it stands for: if an update brings another, the new original is shown.

**Folders for Linux programs.** `TREE` (op 14, path based) opens a folder as a *tree*: the server makes
an endpoint for it and replies with a transferable SEND capability and the folder's object number. The
ops 40-65 on that endpoint (`tfs-server/src/trees.rs`) are what a Linux file system needs: they name
objects by number, and only those that this client found by name from the root, or made, are accepted.
Symbolic links are read, never followed. `/`, settings directories, the server's own directories and
every folder above one of them are refused. The tree ends when the last capability is gone. At most 1,024
at a time, served by a thread of their own. `TREE_TO_READ` (op 70) does the same for a client that may change
nothing: an installed app has its own files and its runtime that way (docs/COMPATIBILITY.md).

A client can hold an object, so that it stays when its last name goes: it then moves to
`/config/unlinked`, which no client can reach, and is removed when nobody holds it or at the next mount.
Changes through a tree wait in the open transaction for at most a second or 1 MiB, and are committed
before any other client's change, so that a failure of one cannot discard the other. If waiting changes
are lost anyway, every tree fails with error 24 for good. The only client is `linux-runtime`.

**Doors to single files.** For a process that may not have the whole folder (ADR-0063, point 4), the client of a tree opens a
*door* (`TREE_DOOR`, `tfs-server/src/doors.rs`) and says which files it leads to, each to read, to write or both. The capability
for it takes only the ops that use an open file, and only for those files: it cannot look up, list, create, rename, remove or
hold anything, or open another door. A door leads to a file only while the client holds it. All doors of a tree share one endpoint, where the badge says
which door it is, and they close with the tree.

**Files that the user picked, for a Linux program** (ADR-0065, step 9, `tfs-server/src/picked.rs`). The client of a tree chooses
a random key (`TREE_PICKS`, op 65). `PICKED_FILE` (op 19) with that key, through a grant's capability, makes the file appear in the
tree as `/picked/<number>/<name>`. Those folders are not on the disk: `picked` is found by name but not listed in the root, and an
entry of that name on the disk is hidden by it. No process needs a capability more. The grant is asked at every request, so
what was picked to be read is not written, and when the grant is revoked the next request fails, also through a door. Nothing can
be created, renamed, removed or linked there: a second name on the disk would last longer than the grant.

## Unlocking the disk at boot (`unlock`)

Right after the file service starts, before the shell or the desktop, the kernel starts the boot
module `unlock` with `console` (READ, WRITE) and `tfs-unlock` (SEND) and waits until it ends.
It asks `POOL_STATE` and ends at once unless the pool is locked. Otherwise it asks on the text
console for the password (echoed as `*`) or, after Tab, the recovery key as its 24 words (echoed,
taken off the screen after each try; the first four letters of each word are enough,
`tfs::words`). A wrong secret asks again; Ctrl+C continues the boot with the pool locked (file
requests fail with error 14 until the next start). The secret goes to `tfs-server` in one
`UNLOCK` and is wiped from the program's buffers right after; the program never sees a key, has
no heap and its allocator refuses everything. A keyboard layout that differs from the one the
password was typed with changes the password: the recovery words are plain letters, so they
survive most layouts. Exit codes: 0 unlocked or nothing to unlock, 2 skipped, 1 error. QEMU
cases `tfs-unlock` and `tfs-unlock-recovery` (the disk is made on the host by tfs-server's
ignored test `write_unlock_test_pool` and `tests/gpt_disk.py sealed`).

**The boot picture.** When the desktop starts, the same program draws the start: the logo, a bar that follows the kernel's steps, and
the question for the password (docs/ABI.md, "The boot picture"; `kernel/src/boot_picture.rs`). Esc shows the text in its place and
back. All of the look is in `unlock/src/scene.rs` (colours and sizes, at the top of the file) and the logo in
`assets/logo/boot-logo.png`; the words are in `unlock/src/texts.rs`. The colours are fixed and not taken from a theme: this is where the
password goes (ADR-0031). `unlock/build.rs` turns the logo and the letters that are used into plain pixels, so the program reads no
font and no PNG while it has the password. `BOOT_PICTURES=<folder> cargo test -p unlock` writes every view as a picture, and
`tests/boot_picture.py` starts an ISO and looks at the screen.

Protocol 3, version 1, in `tfs-protocol.rs`. Every request names an absolute path, so the server
keeps no per-client state. Integers are little-endian.

| Op | Request | Reply |
| --- | --- | --- |
| 1 `LIST` | `u32` start index, path | `u32` total, then entries from the start while they fit: `u8` kind (1 file, 2 directory, 3 symbolic link, never followed), `u8` name length, `u64` size, name. Sorted by name |
| 2 `READ` | `u64` offset, path | `u64` file size, then bytes from the offset while they fit |
| 3 `WRITE` | `u64` offset, `u16` path length, path, data | Empty. Offset 0 creates the file if needed and truncates it first |
| 4 `MKDIR` | path | Empty |
| 5 `REMOVE` | path of a file or an empty directory | Empty |
| 6 `DISKS` | `u32` start index | The disk driver's `DESCRIBE` reply, unchanged (`block-protocol.rs`): the disk and its partitions from the start index, for `lsblk`. Not on `tfs-settings` |
| 7 `RENAME` | `u16` from length, from path, to path | Empty. One transaction: an existing file at the target is replaced atomically (write a temporary file, then rename it over the real one); an existing directory only by a directory, and only if it is empty |
| 8 `UNLOCK` | `u8` kind (1 recovery key, 2 password), then the 32-byte key or the password (at most 1024 bytes) | Empty: the pool is mounted. Only on `tfs-unlock` |
| 9 `POOL_STATE` | Empty | `u8` state (0 RAM, 1 locked, 2 open, 3 open and encrypted), `u32` Argon2id budget in KiB. Only on `tfs-unlock`, and on `tfs-secrets` without the budget |
| 0xffffffff | Reply only | `u32` error code: 1 malformed, 2 not found, 3 exists, 4 not a directory, 5 is a directory, 6 not empty, 7 no space, 8 invalid name, 9 internal, 10 no disk, 11 the disk driver did not answer, 12 permission denied (settings directories), 13 a directory cannot move into itself, 14 the pool is encrypted and locked, 15 wrong password or recovery key, 16 the password needs more memory than this computer may spend, 17 not locked |

A request that carries capabilities is malformed. Each changing request is one TFS transaction:
committed on success; on any error the server drops the change in memory, and mounts the device
again at the last commit if that fails too. The directory-hash salt and pool UUIDs come from
the kernel's random generator (`random_fill`, syscall 36, TFS-026).

```sh
cargo test --locked --manifest-path user/Cargo.toml -p tfs-server
```

## virtio-blk driver

`virtio-blk-driver` is the first storage driver. At boot it serves the first virtio-blk disk to
`tfs-server` (`serve` mode); the QEMU test case `virtio-blk-driver` runs its self-test modes.
Design, limits and the block service: [docs/STORAGE_DRIVERS.md](../docs/STORAGE_DRIVERS.md).

## AHCI driver

`ahci-driver` drives SATA disks on an AHCI controller. Without a virtio-blk disk, the kernel
starts it in `serve` mode on each AHCI controller until one has an ATA disk, and serves that
disk to `tfs-server`. It never formats a disk: the file service mounts an existing TFS pool
on it and otherwise keeps files in RAM. The QEMU test case `ahci-driver` runs its self-test
modes, which write only to a disk whose sector 0 carries the test marker.

```sh
cargo test --locked --manifest-path user/Cargo.toml -p ahci-driver
```

## Network service

`net-service` ([docs/NETWORK.md](../docs/NETWORK.md)) gives programs addresses, name lookup, ping, TCP connections and UDP over the link
that a network driver offers. The clients' protocol is `net-protocol.rs`, the drivers' is `net-link.rs`, which also
holds the shared memory ring that both sides use. `src/doors.rs` makes every connection a capability. `src/stack.rs`, `src/tcp.rs` and `src/udp.rs` (smoltcp) have no unsafe code and no system calls;
the tests run it on the host against a small network of their own:

```text
cargo test --locked --manifest-path user/Cargo.toml -p net-service
```

The kernel starts it at boot; no driver offers a link yet. Its deepest call path fits the 16 KiB
stack; the largest single frame is 1.2 KiB (release build, 2026-12-22).

## Sound service

`sound-service` ([docs/SOUND.md](../docs/SOUND.md)) mixes what programs play and sets the volume. `sound-protocol.rs` has the calls, `sound-ring.rs` the shared memory, and
`toren-sound` is the library for programs. `src/mixer.rs` has no unsafe code and no system calls, and its tests run on the host.

## Pages from the web

`fetch` shows a page over HTTP or HTTPS for the shell command of that name. It has a network capability and nothing else. Two
libraries do the work, and other programs can use them: `toren-net` speaks `net-service`'s protocol without a heap, and
`toren-web` opens a connection to a web server, with `toren-tls` ([ADR-0059](../docs/adr/0059-tls-for-programs.md)) for `https`, and gets one whole answer with `get`, or many large files over one connection with `Server`.
`toren-flatpak` reads Flatpak repositories such as Flathub, and checks the signature and every checksum ([ADR-0065](../docs/adr/0065-an-app-library-with-flathub.md)). It does not fetch or write anything itself.
`toren-packages` installs, updates and removes apps with it, given a server and a disk, and `packages` is the program behind the shell command `apps`: it has the internet and the folder `/apps`, and nothing else.
`driver-service` fetches the driver packages that this computer's devices need and hands them to the kernel ([DRIVER_VM.md](../docs/DRIVER_VM.md), "Driver packages"): it has the internet and the folder `/system/drivers`, and nothing else. Its feature `test-service` is for `make test-driver-package`.
`toren-weather` is the weather in a town, for `apps/weather` and later for the desktop's panel, with a file for each weather service and
the list of towns (`src/towns.txt`, made by `tools/towns.py`). The feature
`test-authority` is only for the QEMU case `usb-net` (`make test-fetch`), and `test-repository` of `packages` and `shell` too (`make test-packages`): they install a small app from the repository in `toren-flatpak/tests`.

```text
cargo test --locked --manifest-path user/Cargo.toml -p toren-net -p toren-tls -p toren-web -p toren-weather -p toren-flatpak
```

## Driver VM

`vm-host` ([docs/DRIVER_VM.md](../docs/DRIVER_VM.md)) loads Linux into a virtual machine (ADR-0044) and imitates the
devices it finds. It is built only with `KERNEL_FEATURES=hypervisor`, and the kernel starts it when the
boot medium has a guest. What Linux does is hostile input, so everything but `src/host.rs`, `src/usb.rs` and `src/wifi.rs` is free of unsafe code and system calls, and is
tested on the host:

```sh
cargo test --locked --manifest-path user/Cargo.toml -p vm-host
```

## Script runner

`rhai-runner` runs one Rhai script and exits ([ADR-0040](../docs/adr/0040-rhai-script-runner.md)).
The user shell starts it for `rhai <file> [arguments]` with the arguments
`lang=<code> <file> [arguments]` and one capability, `tfs`, which the runner closes after reading
the script. The engine and its limits are in `src/script.rs`, so the host tests run the same
engine; `docs/RHAI_API.md` lists what a script can call and is written by `tools/rhai-api`
(`cargo run --manifest-path tools/rhai-api/Cargo.toml`; CI runs it with `--check`).

```sh
cargo test --locked --manifest-path user/Cargo.toml -p rhai-runner
```

## NVMe driver

`nvme-driver` drives the first active namespace of an NVMe controller: admin queue, one I/O
queue pair, MSI-X (or MSI) with polling as fallback, a PRP list for 64 KiB transfers. It is
read-only in `serve` mode (no Write or Flush is ever sent). Without a virtio-blk disk or an AHCI
disk the kernel starts it at boot (never in the install boot), so `fsread` can read foreign
file systems on an NVMe disk. The
QEMU test case `nvme-driver` runs its self-test modes, which write only to a namespace whose
first block carries the test marker.

```sh
cargo test --locked --manifest-path user/Cargo.toml -p nvme-driver
```

## SD card driver

`sdhci-driver` drives a memory card in a standard SD host controller (docs/STORAGE_DRIVERS.md "SD cards"). The QEMU
test case `sdhci-driver` runs its self-test modes, which write only to a card whose first sector carries the test marker.

```sh
cargo test --locked --manifest-path user/Cargo.toml -p sdhci-driver
```

`gem-driver` drives the Raspberry Pi 5's wired network port (docs/AARCH64.md) and offers a link to `net-service`:

```sh
cargo test --locked --manifest-path user/Cargo.toml -p gem-driver
```

## Desktop settings service

The kernel starts `settings-server` for the desktop and grants it the
private settings endpoint of the TFS file service. Desktop clients use
`toren-settings` over the separate `settings` endpoint. Files live at
`/system/settings/settings.conf` and `/user/settings/settings.conf`. The
server writes a temporary file in the same directory and renames it over
the previous file in one TFS transaction.

The schema starts with `[settings]` and `schema = 1`. Missing, malformed
or oversized files use compiled defaults and produce a diagnostic. A
malformed or oversized file is renamed to `settings.conf.bad` before it
is replaced. The server keeps one backup per scope. After a storage read
failure, the next set retries the read before attempting a write. The limits
per file are 64 KiB and 256 keys. Recognized values are typed. Valid unknown
entries are preserved when the service updates a known entry.

| Key | Scope | Default | Values |
| --- | --- | --- | --- |
| `locale.language` | System | `en` | `en`, `sv` |
| `locale.timezone` | System | `UTC` | a name from the IANA time zone database, such as `Europe/Stockholm` ([ADR-0057](../docs/adr/0057-time-zones-in-the-programs.md)) |
| `system.hardware_clock` | System | `utc` | what the computer's own clock shows until the network has set the time: `utc` or `local` (usual with Windows) |
| `network.cards` | System | `unknown` | `all` or `shielded`: whether a network card that the computer cannot fully shield is used. Applies at once, and may restart the network ([ADR-0067](../docs/adr/0067-lending-a-network-card-to-the-driver-vm.md)). Kept in `toren/boot.conf` alone; `unknown` when Toren was not started from an installed disk, and then it cannot be set. `all` after `shielded` waits until the user allows it behind Ctrl+Alt+Del ([ADR-0028](../docs/adr/0028-settings-storage-and-themes.md) section 8) |
| `security.threads` | System | `unknown` | `one`, `apart`, `guard` or `shared`: what two threads of a core may run at the same time. Applies at once. Kept and allowed as `network.cards`. What they do: ADR-0075 |
| `security.barrier` | System | `unknown` | `on` or `off`: the barrier (IBPB) when the processor goes from one program to another. Likewise |
| `security.branches` | System | `unknown` | `all`, `guard` or `off`: from which programs the kernel is protected against Spectre v2, where the processor needs it done at each entry (ADR-0076). Likewise |
| `sound.volume` | User | 60 | 0–100: how loud sound is after a start. `sound` and the panel set it and save it here ([SOUND.md](../docs/SOUND.md)) |
| `sound.muted` | User | false | true or false: whether sound is off after a start |
| `theme.selected` | User | `night` | `night`, `day`, `high-contrast` |
| `theme.override.<role>` | User | `inherit` | `#RRGGBB` or `inherit` for any [colour role](../docs/adr/0028-settings-storage-and-themes.md) |
| `theme.corner_radius` | User | 12 | 0–16 logical pixels |
| `theme.window_shadow` | User | true | true or false |
| `theme.terminal.colors` | User | auto | auto, theme or console: [where the terminal's colours come from](../docs/THEMES.md#terminal-colours) |
| `theme.terminal.<role>` | User | `inherit` | `#RRGGBB` or `inherit` for background, text, text_bright, text_dim, accent, ok, warning or error |
| `theme.glass.mode` | User | wallpaper | off or wallpaper |
| `theme.glass.tint` | User | inherit | `#RRGGBB` or inherit the surface |
| `theme.glass.opacity` | User | 70 | 55–90 percent |
| `theme.glass.strength` | User | medium | light, medium or strong |
| `theme.glass.surfaces` | User | all except titlebars | unique string array from top_bar, dock, menu, overview, titlebars |
| `desktop.layout_locked` | Desktop | `false` | `false`, `true` |
| `desktop.primary.clock.position` | Desktop | `docked` | `docked` or `x,y` |
| `desktop.primary.apps_button.position` | Desktop | `docked` | `docked` or `x,y` |
| `desktop.primary.tray.position` | Desktop | `docked` | `docked` or `x,y` |
| `desktop.primary.usage.position` | Desktop | `docked` | `docked` or `x,y` |
| `desktop.primary.dock.position` | Desktop | `docked` | `docked` or `x,y` |
| `desktop.clock.look` | Desktop | `panel` | `panel`, `transparent` |
| `input.repeat_delay_ms` | User | `400` | 100–2000 |
| `desktop.autohide` | Desktop | `off` | `off`, `maximized` |

Desktop settings are stored in `/user/settings/desktop.conf`. Only the
managed compositor can write them, through `settings-desktop`. The general
settings endpoint can read the layout lock and watch its revisions.

Apps and the terminal window get `settings-read` instead of `settings`: it
answers `get` and `watch` like the general endpoint but refuses every `set`,
so an app follows the theme and language without being able to change them
(GUI-082). The shell and the compositor keep `settings`.

A floating position `x,y` is the component's centre as a fraction of the
output, written with four decimals (`0.0200,0.9600`), so a layout survives
a resolution change. Position keys name the output; the display ABI
reports only the boot framebuffer, which is `primary`.

In the managed session, pull the clock or the Apps button off the panel to
float it and drop it to save its position: one write per drop. Drag it
back onto the panel to dock it. A press on the Apps button opens the menu
unless the pointer moves at least 4 pixels first. The menu opens above a
floating button, or below it when there is no room above. The compositor
restores saved positions clamped fully on screen, below the trusted margin
and above the panel; an output too small for that docks the component, so
the Apps button stays reachable. A transparent clock draws its text
straight on the background. Components stay docked and read-only when the
layout capability is absent or `desktop.layout_locked` is set.

`desktop.autohide` (issue #491) is switched in the Apps menu under
Settings ("Hide panels: off/on"). With `maximized`, the components hide
while the top window is maximized, and maximize fills the whole output
instead of the area between the 40-pixel component rows. Resting the
pointer on the top or bottom row for 300 ms brings that edge's components
back as an overlay; the window keeps its size and keyboard focus, and the
components hide again when the pointer leaves their band. A component
belongs to the edge nearer its centre. An open Apps menu (Super) keeps its
button's edge shown. Turning the setting on or off refits maximized windows
once. Full screen and trusted surfaces (secure attention view, unlock,
full-screen indicator) are unchanged. With a locked layout the change
applies until the desktop restarts but is not saved.

Use `settings get theme.selected` or `settings set theme.selected day`
in the graphical terminal. These calls update settings storage. Desktop
component behavior is wired to those settings separately.

Protocol 5 v1 retains the original 32-byte get/set/watch messages and key numbers.
Op 5 (empty request, general or read) returns op 7 in a 128-byte buffer: the header,
a little-endian u64 revision and 26 little-endian u32 values. These are ten resolved RGB
roles in palette order, radius, shadow, effective glass mode, tint, opacity, strength,
surface bits in table order, language and the terminal's eight resolved colours.
Op 6 (empty request, general only) resets known theme keys in one file replacement and returns the ordinary status reply. Status 5 means
insufficient contrast and 6 a reserved colour. No kernel ABI change is needed.

Op 8 carries 1–27 distinct (key, value) pairs of little-endian u32s, all in one
scope. It has the same endpoint restrictions and reply format as set. The service
validates the final state and commits a changed document with one rename and one
revision. For example, `settings set accent=#123456 theme.glass.opacity=75`
updates two user settings together on Day.

A get returns a value and a revision. A watch submits that revision and an
absolute monotonic deadline, up to ten seconds ahead. The server replies
immediately if the revision differs, or keeps one outstanding call until a
successful change or the deadline. At most eight watches wait at once.

## Shell in user mode

`shell` is the command shell, a user program in every boot entry (the kernel has no shell of
its own). The kernel gives it `console` (keys and output, ABI
0.27), `spawner` (ADR-0030), a transferable `tfs` sender, `power` and the `tfs-client` image,
and starts it again when it ends; after three quick failures in a row it shows a recovery
screen that reads single keys (Enter starts the shell again, R restarts, S powers off). File commands start `tfs-client` with a copy of `tfs`. Its
English and Swedish texts are in `shell/src/text.rs`; the line editor in `shell/src/line.rs` is
tested on the host. `ps`, `mem`, `cpu`, `irq`, `cap list`, `log`, `security`, `acpi`, `pools` and
`hwinfo` read binary records through its `system-info` capability (`sys_info`, ABI 0.28) and
make their text and `--json` in `shell/src/target/info.rs`. `run` and `pair` start boot
programs with `process_spawn` from images its `launcher` capability hands out (`launch`, ABI
0.29); `driver`, `display`, `session` and `keymap` ask the kernel through the same capability
(`shell/src/target/launch.rs`), and so do `install` and `update` (launcher op 8, ABI 0.30: the kernel runs
the installer with this boot's code, which the shell never sees; since ABI 0.31 the shell lends it
its console for the recovery key and password questions). In an ordinary boot `update` is launcher op 11 instead (ABI 0.68), which
runs `updater` on the file `toren.update` from a USB stick, and `update check` runs `update-check`, which asks whether there is a newer version, or with `update get` downloads it for `updater` (docs/INSTALLER.md, "Update files"). `run --json` spawns with
`CAPTURE_OUTPUT` and reads the child's output back (`process_ctl` op 5); `ver`, `date` and
`uptime` read kinds `PLATFORM` and `CLOCK` (`shell/src/target/clock.rs`). `selftest`, `stress`
and `crash` test the kernel itself and run only as boot-line cases (`test=selftest`, ...). In
script mode (`script=json`) the shell runs `test=json`'s commands without prompt or echo between
the marker lines tests/check_json.py reads. The greeting (motto, "Type 'help'", and the install
hint on an install boot) is the shell's, in the user's language.

## Demo programs

`demos` builds `hello` (one line, exit 0) and `ticker` (a line a second for 5 s), the smallest
programs `run` can start. They were assembly inside the kernel until the shell moved to user
space; `run hello --json` is part of `test=json`.
