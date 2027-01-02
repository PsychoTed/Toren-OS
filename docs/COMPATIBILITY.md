# Compatibility: Linux, Windows, emulators

Status: long-term plan. Compatibility is a **separate subsystem** on top of the native API. The kernel
is governed only by the ABI requirements in [ADR-0017](adr/0017-personalities-and-abi-preparations.md), which native
programs also need.

**Why it matters:** the largest risk to Toren is too few apps: without users nobody writes apps, and
without apps there are no users. Linux compatibility is the way out of that circle, so it is vital to
the project even though it comes late in the roadmap. The choice of in-process translation (ADR-0017)
stands; a Linux VM is only the fallback (John, 2026-12-10).

Three layers (ADR-0017): (1) minimal kernel with capabilities, mapping and IPC, (2) native programs via mlibc
and a dedicated Rust `std` target on top of syscalls and IPC, where recompilation is the norm, and (3)
unmodified Linux programs via a Linux personality.

```
┌──────────────────────────────────────────┐
│               Programs                   │
├─────────────────────┬────────────────────┤
│ Native programs     │ Linux programs     │
│ Toren API      │ Linux ABI layer    │
├─────────────────────┴────────────────────┤
│           System services                │
├──────────────────────────────────────────┤
│   Capability-based microkernel           │
├──────────────────────────────────────────┤
│               Hardware                   │
└──────────────────────────────────────────┘
```

## The Linux layer

* Translates Linux syscalls to native calls and IPC. **Per-process personality:** the kernel selects
a table based on the process's personality and handles only a few hot calls itself (wait/wake, memory,
threads, exit). The rest are reflected to a Linux runtime **in the program's own process** (like
Fuchsia's Starnix), and shared services are used only for state shared by multiple processes (PIDs,
`/proc`, `fork`, Unix sockets). One IPC hop per call risks becoming expensive (gVisor, which does this,
measured 2–3× more expensive syscalls in 2019; an illustration, not a prediction for us). That refinement
comes from the investigation behind ADR-0017. Which calls get a fast path in the kernel is decided by measurements.
* **On-demand:** the layer is included by default but inactive when idle. No Linux runtime or
compatibility service runs until the first Linux program starts, and resources can be freed when
the last one exits (ADR-0017, requirement 8).
* Linux constants and structs are taken from the crate `linux-raw-sys` (Apache-2.0/MIT), never from
GPL code. Statically linked musl programs are the first test target.
* **Licenses** (ADR-0017): BSD/MIT/Apache code may be brought in, with the license verified per component and
version. MPL/CDDL only as inspiration. No GPL code in our codebase, but standalone GPL programs,
tools and driver VMs may be run. Permissive test suites (e.g. gVisor's syscall tests)
are reused.
* **Linux programs receive no special privileges** just because they expect a traditional
Linux environment. They receive capabilities like all other programs, and the layer presents them as a normal
Linux environment (e.g. a dedicated root directory containing only what the program has been given).
* What the layer must handle, and which is hard: the process model and `fork()` (we only have `spawn`,
see MEMORY.md), file permissions and UID/GID, signals, `/proc`, `/dev`, sockets, `ioctl`, `mmap` with
W^X (programs requiring RWX need a visible capability, see MEMORY.md), futex, threads, and
case-sensitive filenames (hence volumes with Linux policy, see TFS.md).

### Milestones

The translation is the library [`linux/`](../linux/README.md)
([ADR-0042](adr/0042-linux-personality-library-and-process.md)). Each milestone is first reached on
the library's test host, which runs real Linux programs on an ordinary Linux machine, and then on
Toren when the kernel has what it needs.

| # | Milestone | Library | On Toren |
|---|---|---|---|
| 1 | A static program (musl): output, input, heap, time | done | [runs](#on-toren) |
| 2 | File tools in one process: BusyBox `cat`, `ls`, `grep` | done | [files over TFS](#files) |
| 3 | Signals with handlers, timers, pipes | done | done |
| 4 | Several processes: `fork`, `execve`, `wait4`; the BusyBox shell | done | [runs](#on-toren) |
| 5 | Dynamically linked programs (`ld.so`, glibc): Bash, coreutils, Perl, Python with SQLite | done | [runs](#on-toren) |
| 6 | Threads | done | [up to 128](#on-toren) |
| 7 | Sockets inside the machine, `select`, `epoll`, `eventfd`, `timerfd`; Python's `asyncio` | done, except datagrams to a name | runs |
| 8 | Network: TCP and UDP to others, names | [done](#network), except IPv6 and UDP servers | [in QEMU](#network) |
| 9 | A small Windows program in text mode, through Wine | [done](#windows-wine) | [in QEMU](#windows-wine) |
| 10 | Graphical programs (the Wayland protocol against our window system) | [simple windows](#graphical-programs-wayland) | [to look at](#graphical-programs-wayland), in QEMU |

Not web browsers, Steam or graphics first.

### On Toren

`linux [--home] [--listen] <program> [arguments]` in the shell starts a program that was made for Linux: a static x86-64
program, at a fixed address or position independent. With a path from `/` it is a file, for example copied
from another partition with `foreign copy`, otherwise a boot module. The shell makes one file of the program and `linux-runtime`
(`user/linux-image`), so that the kernel's ordinary loader starts both, and the runtime
(`user/linux-runtime`) answers the program's system calls with the library. The process gets that file to
read, what the user types to it and its folder ("Files" below), the [network](#network), and nothing else. Toren ships no Linux
programs; the test `linux-programs` adds its own to a test image.

Tried on an HP laptop with an AMD E2-9000e (2026-12-22): two C programs and one in Rust, with
arguments, floating point, the heap and a sleep. On the same day on an Asus mini PC with an Intel i5-7200U: the
same, and `threads` (`alone`), whose visible output was as on Linux.

What things take there in µs (`linux/tests/programs/speed.rs`, files in RAM, one run each):

| | main at 59e8b34 | e1c5a3c | aa34746 | 1a868cd |
|---|---|---|---|---|
| A system call (`getppid`) | 0.43 | 0.59 | 0.43 | 0.42 |
| A thread started and joined, with the 2 MiB stack that Rust gives it | 384 | 345 | 342 | 86 |
| The same with a 64 KiB stack | | 75 | 59 | 48 |
| 2 MiB of new memory, all written | | | 506 | 508 |
| There and back between two threads | 22 | 25 | 21 | 20 |
| 64 KiB written to a file | 722 | 535 | 352 | 372 |
| The file saved (`fsync`) | 135 | 155 | 124 | 124 |
| 512 KiB read back | 25,443 | 6,537 | 6,469 | 6,590 |

The first two columns are averages of one run. The last two are the medians of six and five runs, where each run tells the
shortest of several rounds; between them came memory on demand.

* **Reading** became faster because `tfs-server` now keeps the chunk that it read last.
* **Starting a thread**: more than three quarters of it was the stack. The kernel zeroed and mapped all of its
  512 pages at once, and took them back when the thread had ended, though such a thread touches only a few. Since
  ABI 0.53 the runtime asks for memory on demand (kernel item 10), and new memory that is all written costs the same as before.
* **Files became slower with it**, writing by 6 % and reading by 2 %, in every run. The likely cause, not yet proven, was that the
  kernel looked up each page three times instead of twice when it copied between programs. Since ABI 0.56 it does so once. Not
  measured on the mini PC yet.

The shell is the program's terminal while it runs (`user/shell/src/target/linux.rs`): it shows what is
typed, lets Backspace correct it, and hands over whole lines through a page of shared memory. What the
program has not read when it ends goes to the shell, and Ctrl+C ends the program. Ctrl+D hands over an
unfinished line. On an empty line it ends the input, for good (on Linux only for one read).

A program can ask for the terminal's settings and size, and change the settings (`linux/src/terminal.rs`). The
runtime writes what matters for the keyboard in the same page: each key at once, nothing shown, Ctrl+C as an
ordinary key, and Enter as a carriage return. The shell follows that from the next key on, and is its old self when
the program has ended. The arrows and the other keys without a character arrive as the escape sequences of
`TERM=ansi`. The runtime writes to the console itself, with the shell's `console` capability: only that may move
the cursor (`docs/ABI.md`, "Moving the cursor"). A program can therefore write over what is on the screen, as on
Linux. In QEMU, BusyBox's `vi` edits and saves a file this way, and its `sh` has a prompt and a history.

Programs can make terminals of their own (`/dev/ptmx` and `/dev/pts`, `linux/src/ram/pairs.rs`), as terminal windows, `ssh` and
`script` do. The service that the programs share does there what the kernel does on Linux: it edits lines, shows what is typed,
sends the signals of the keys to the group in front, tells it about a new size, and hangs up when the window closes. A test
program compares about 100 answers with Linux itself. The terminal `foot`, unchanged from Ubuntu, works on Toren in QEMU with
a shell in it. Not there: packet mode (`TIOCPKT`), and listing `/dev/pts`. `VTIME` counts only until the first key.

What a program does not have on the shell's own terminal yet:

* a signal when the size of the terminal changes, and Ctrl+Z (both work in a terminal that a Linux program makes),
* more than 1,024 threads in one process, and more than 1,024 processes in one app or command (somewhat fewer when the app has many
  connections and files that its processes share),
* one step at a time: a program that sets the trap flag gets one `SIGTRAP`, and then runs on.

Programs start others with `fork`, `vfork` and `execve`. In QEMU, BusyBox's `sh` runs scripts with pipelines, background jobs and
signals and prints the same as on Linux. Ctrl+C ends all programs that the command started, and so does the end of the
first one. The service behind that is described under [Processes](#processes).

What it costs in QEMU without hardware virtualization, so only the relations say something (milliseconds):

| | |
|---|---|
| A copy of the shell that ends at once, `(:)` | 25 |
| A program of 26 KB started and ended | 60 |
| BusyBox (2 MB) started and ended | 230 |

Most of the last one is reading the file. Reads of 16 KiB and more go through memory that the file service shares, 128 KiB at a
time (`TREE_READ_SHARED`); with 4 KiB messages it was 330 ms. It has not been measured on a real computer yet.

What the file service has said about names and files is kept in the program for as long as nothing has changed
([ADR-0079](adr/0079-linux-programs-keep-what-they-were-told-about-files.md)). Opening a file always asks the service. So does reading, but
small reads near each other get 64 KiB at once, which are used again in the same way.

`linux /linux/...` starts a small program of ours, which calls `execve` with the file (`user/linux-image/src/starter.rs`). So
the size of the file does not matter, only the parts in use are read, and scripts and links work as from any other program. As
on Linux the file must be executable; a file whose permission bits were never set is. A program outside `/linux` is read
whole by the shell first, because Linux programs cannot see it.

Dynamically linked programs need their loader and libraries under `/linux`, where the loader looks for them. There is no
package for that yet; the test copies glibc from the computer that builds it.

The runtime has 4 MiB for its own bookkeeping, and the program 1 MiB of stack.

Each thread of the program is a thread of the process, with 256 KiB of stack for the runtime that stay for the
next one (`user/linux-runtime/src/target/threads.rs`). One that waits sleeps on a notification of its own, and
the thread whose call lets it continue raises that. A slow call to the file service holds up
the calls of the other threads, not the threads themselves. A signal
from the same program interrupts a thread that computes at once. The program is told how many processors
the computer has. Apps that show web pages are told of four, whatever the computer has
([ADR-0068](adr/0068-protection-against-browser-fingerprints.md)).

### Files

The library resolves paths, keeps the descriptors and applies the permission bits. Its host gives it one
tree of files, whose root is the program's `/` (the `Files` trait in `linux/src/host.rs`). A program
sees only that tree; `/dev/null`, `/dev/zero`, `/dev/random`, `/dev/urandom`, `/dev/tty` and
`/proc/self` with `/proc/self/exe` are answered by the library, and so are open files by number (`/dev/stdin`,
`/dev/fd/3`, `/proc/self/fd/3`).

`/run` and `/dev/shm` are only memory, as on Linux, and belong to the service that the programs of one `linux` command share
([ADR-0054](adr/0054-files-in-memory-belong-to-the-programs-service.md)). So `shm_open` and `sem_open` work. Two commands do not
see each other's, and all of it is gone when the command ends. A folder `/linux/run` or `/linux/dev` on the disk does not show.
A rename or a hard link between them and the disk gets `EXDEV`.
`/tmp` is on the disk, except for the folder `/tmp/.wine-<user>`, where the processes of Wine share their memory.

TFS stores what a host over it needs: inodes, several names per file, atomic rename, changed times that
can be set (`cp -p`, `tar` and `make` do that), symbolic links and permission bits. Owners are not
needed: everything belongs to the program's one user, and giving a file away is refused.

On Toren the root is the folder `/linux`, the same for every Linux program, made by the shell the first
time. The user moves files in and out of it with the ordinary commands. The process gets one capability,
for that folder only, and no path: it names objects by number, and the file service (`trees.rs` in
`user/tfs-server`) accepts only the root and what the program found or made from there. So `..` and
links to elsewhere lead to nothing outside, whatever the runtime does. A link to `/a` means `/linux/a`,
as the runtime follows it and the file service never does.

**An installed app has a root of its own**, made of four to six folders (`apps run`,
[ADR-0065](adr/0065-an-app-library-with-flathub.md)):

| The app sees | It is | |
|---|---|---|
| `/app` | `/apps/linux/<id>/<version>/files` | only to read |
| `/usr` | `/apps/runtimes/<id>/<branch>/<version>/files` | only to read |
| `/graphics` | `/apps/runtimes/org.freedesktop.Platform.GL.default/<branch>/<version>/files` | only to read, and only for Wine and for an app that [draws with the graphics card](#the-graphics-card) |
| `/home` | `/user/apps/linux/<id>/data` | what the app keeps for the user; `apps remove` leaves it |
| `/downloads`, and `/home/Downloads` is a link to it | `/user/Downloads/<name>` | only for an app that asks for Downloads (below) |
| `/user`, and in `/home` links to its Documents, Music, Pictures, Videos and Desktop | `/user`, without the settings, the apps' data and the trash | only for an app that asks for all files, and closed until the user allows it |
| nothing | `/user/apps/linux/<id>/rights` | what the user lets the app do ([ADR-0065](adr/0065-an-app-library-with-flathub.md#what-an-app-may-do)) |
| `/` with the rest | `/user/apps/linux/<id>/cache` | what the app or Toren can make again: `/tmp`, `/var/cache`, `/etc` |

**Times:** everything in `/app`, `/usr` and `/graphics` was last changed in 1970, as with Flatpak. The repository has no times, and what an app brings along counts on that:
a list of a folder's icons is used only if it is not older than the folder. Toren itself keeps the time at which it put the files there.

**What an app writes** to its output when it was started from the desktop is in `/var/log/app.txt` there, up to 256 KiB, until it starts the next time, together
with how it ended if that was by a signal. `apps log` in a terminal says which apps and Windows programs have something, and `apps log <app>` shows it. A Windows program is there under the name of its
installer, with its own after that, since both are in the same `C:`. Toren says there when each start began, how long it lasted, and how each Windows program that is not part of Wine ended. It is the first
place to look when one does not start. In a terminal (`apps run`) an app writes to that.

**What an app downloads is in Files**, under Downloads, in a folder with the app's name. It is there for an app whose `metadata` asks for the
folder (`filesystems` with `xdg-download`, `home` or `host`), as browsers do, and it is all that the app sees of Downloads: not what the user or another app has there, unless the user lets it have all files. The name is a
stranger's text, and two apps can have the same one. So `/user/apps/linux/.downloads/<name>/<id>` says whose folder it is, also after the user has
thrown it away. Another app gets `<name> 2`, and so does one whose name is that of a folder that the user made.
`~/.config/user-dirs.dirs` names the folder (`XDG_DOWNLOAD_DIR`), as on other Linux systems. Without it GLib knows none, and Firefox makes one in `/home` with a name in the user's language ("Hämtade filer"),
which nobody sees in Files. A folder `/home/Downloads` with files in it, from before, stays as it is. The worker that starts apps for the desktop can hand on any folder right in
Downloads, but not Downloads itself (`check_apps` in `user/tfs-server/src/access.rs`).
A program can show the user what it has fetched, as Firefox does with "Show in folder": Files opens with the app's folder there. It asks for that as on Linux, at the portal with
an open file (`org.freedesktop.portal.OpenURI.OpenDirectory`, Firefox's way) or at `org.freedesktop.FileManager1` (`ShowItems`, `ShowFolders`). It works only right after a click or a key in a window of the app, once for each, and for nothing but that folder: Files is
never told a path by the app. Files shows the folder, and does not mark the file.
It can have such a file opened too: in the program for its kind, as from Files. A program for Windows (`.exe`, `.msi`) starts with Wine after Toren's question. If there is no program for the file, Files shows the
folder. Programs ask at the portal (`OpenURI.OpenFile`), or through GLib, which outside Flatpak only looks for a desktop file that says it opens the kind. So Toren puts one into `/etc/host/share/applications`, last in `XDG_DATA_DIRS`, with
what people download (`app.rs`): GLib then calls `org.freedesktop.Application.Open` of `org.toren.Open`, a name on the app's own bus that the portal has. What the app opens itself comes before. Web addresses are not opened.

A file that the user picks for the app in Toren's file dialog appears as `/picked/<number>/<name>`, a folder that is not on the
disk ([user/README.md](../user/README.md)). The app can only read it, unless the user picked it as the place to save to.

There is one capability for each. The file service refuses every change to the app and the runtime through theirs (`TREE_TO_READ`), so an app
cannot change itself, its runtime or another app, whatever happens in its process. The runtime puts the folders together
(`user/linux-runtime/src/files.rs`): a node's number says which of them it is in. As between disks on Linux, a rename or a hard
link from one to another gets `EXDEV`. At every start the runtime makes what is missing in `/` (`app.rs` there): the links
`/bin`, `/lib` and so on into `/usr`, a user in `/etc/passwd`, this computer's names in `/etc/hosts`, a `machine-id` that is another one in each app, and a link in
`/etc` to each of the runtime's settings. It reaches the internet only if it says that it wants to (`shared=network`). It can play sound only if it says so (`sockets=pulseaudio`, [SOUND.md](SOUND.md)). It gets the desktop's language in `LANG`
(`sv_SE.UTF-8`) if its runtime has that language, and `C.UTF-8`, English, if not. A program in an app that
locks itself in as Chromium's do ([ADR-0063](adr/0063-confining-chromiums-processes.md)) loses all four capabilities, and gets
a door to single files in place of each.

Each app also has **a session bus of its own** (D-Bus, `linux/bus`), at `/run/flatpak/bus` as in Flatpak. KDE's programs end at once
without one. The service that the app's processes share answers for it, like for the window server, but without a thread of
its own: it never waits for anything. It is written from the D-Bus specification, and its tests ask `dbus-daemon` the same things and compare the answers.
Only the app's own processes are on it, so nothing outside the app can be reached through it, and it has no rules about who may do what. It differs from
`dbus-daemon` in this:

* It passes no open files from one program to another. A message with one is refused with an error (`NotSupported`). The portal takes the message, hears only whether the file lies in the app's downloads, and leaves it. (The bus has to agree to files at
  the start: if it does not, GLib ends a program as soon as that wants to send one. That is how Firefox ended when its download folder was opened.)
* An answer to a call that nobody made goes nowhere.
* It starts no services, and nobody sees what the others say to each other (`dbus-monitor`).
* Of the portals it has three (`linux/bus/src/portal.rs`): the one that asks the user for files, `org.freedesktop.portal.OpenURI` with only `OpenDirectory` and `OpenFile`, and `org.freedesktop.portal.Settings`, which says whether the desktop is
  dark (`color-scheme`), as it was when the app started, and nothing else. An app that asks for another gets the usual error (`UnknownMethod`). There is no service for notifications.
* The same program answers for the file manager (`org.freedesktop.FileManager1`), see "What an app downloads is in Files" above.
* A program that leaves more than 8 MiB unread loses its connection, and no message is longer than 4 MiB.

* A file that is removed or replaced while a program has it open stays until it is closed. Until then it
  lies in `/config/unlinked`, which nobody can open, and which is emptied (except for the list of sockets below) after the disk is mounted.
* A file of more than 64 MiB is gone at once when it is removed or replaced, but its room comes back little by little in
  the background ([TFS.md](TFS.md), "Removing a large file").
* Changes are visible to others at once, and are saved after at most a second or four megabytes, when
  another program changes something, or when the program asks (`fsync`). A power cut in between loses
  those changes, but not half of one. If saving fails, the program gets errors from then on.
* A socket with a name is an empty file on the disk, and `tfs-server` keeps a list of which files are sockets, at most
  4096, in `/config/unlinked/sockets`. So a program finds what an earlier one left behind, also after a restart, as on
  Linux. Wine does not start if the name of its server's socket is taken by something else.
* Permission bits are stored for the Linux programs. Toren's own programs neither see nor need them.

Programs that map a file with `MAP_SHARED` see each other's changes, and so do those that read and write it. On
Toren `tfs-server` owns that memory, in parts of 64 KiB ([ADR-0052](adr/0052-the-file-service-owns-shared-file-pages.md)):

* All programs together can have 896 parts (56 MiB) mapped, and an app gets at most three times what is left for the others.
  After that a file that a program opened only for reading is copied, and a mapping of any other gets `ENOMEM`. Files that are
  only read can take 64 of the parts, and more than 1 MiB of one is always copied. A copy does not show what others change in the file later.
  The parts are in the memory for ordinary programs, so there are fewer of them while less than a sixteenth of it is left.
* A private mapping shows what other programs change in the file through a shared one, as on Linux, until the program writes to the page.
  That holds for files in memory, and on the disk for parts that some program can write to when this one first touches them.
* What a program stores there is on the disk after `fsync`, `msync` or `sync`, when no program has the file any more, or when
  other changes are saved. Reading the file shows it at once.
* After the end of the file there are zeros. On Linux whole pages there give `SIGBUS`, and here only in private mappings of more
  than 256 KiB.
* The same memory can be mapped 64 times in all programs together, counting every program that has it. More gets `ENOMEM`.

Known differences from Linux, accepted for now: access times are not kept (like `noatime`), a private mapping of
at most 256 KiB is loaded at `mmap`, the file of a program that runs can be written to (`ETXTBSY`), a shared mapping cannot grow (`mremap`) or hold code that others see change, and `fallocate` only makes a file longer: it
checks that there is room on the disk, but sets none aside.

**Files in memory** (`memfd_create`) are what graphical programs share their pictures in. They belong to the service that the
programs of one `linux` command share, so nothing of them reaches the disk
([ADR-0054](adr/0054-files-in-memory-belong-to-the-programs-service.md)). Programs can seal them (`F_ADD_SEALS`). Shared memory
without a file (`MAP_SHARED` with `MAP_ANONYMOUS`) is the same thing inside. Differences from Linux:

* All of them in one `linux` command have about 60 MiB together, and the memory is taken when a program maps it or writes to it. More
  gives `ENOMEM`.
* A file that is made shorter keeps its memory until nobody has it, and gives zeros after its end instead of `SIGBUS`.
* `F_SEAL_WRITE` gives `EBUSY` only if the program itself can still write to its pages. Another program that could loses them, and
  gets `SIGSEGV` when it writes.

Locks (`fcntl`, also those of the open file, and `flock`) hold between programs, and end when their owner
does. Two programs that wait for each other's `fcntl` locks are not told so (`EDEADLK`); they wait
until a signal arrives.

### Graphical programs (Wayland)

Graphical Linux programs speak the Wayland protocol with a window server. The crate `linux/wayland` is the server's side of it: it
keeps a program's objects, checks everything that the program sends, and tells its host which windows there are and which parts of
their pictures changed. It is tested with real programs on Linux.

On Toren the service that the programs of a `linux` command share is the window server, when the command is given in a terminal window
of the desktop ([ADR-0055](adr/0055-windows-of-linux-programs.md)). Each window of a program is an ordinary Toren window, whose title begins with
"Linux: ". It can be moved, resized, maximized and closed, and the program draws in the new size. The program gets the mouse when it is over the
window: moves, buttons and the wheel. It gets the keys when its window has the focus. The windows of a command that was just typed get it as they open, until the user presses a key or clicks, and the terminal gets it back when they close. `weston-simple-shm` (moving), `weston-flower` (with cairo,
a new flower for each click), `weston-smoke` (smoke that follows the mouse) and `weston-eventdemo` (which prints the keys) work in QEMU, and so do these programs, unchanged from Ubuntu 24.04:

| Program | Made with | Tried |
|---|---|---|
| GNOME Calculator, GNOME Text Editor | GTK 4 | counts, takes text |
| Mousepad | GTK 3 | takes text |
| Evince | GTK 3 | shows a PDF |
| FeatherPad | Qt 5 | takes text |
| KeePassXC | Qt 5 | its first window |
| mpv, with `--vo=wlshm` | Wayland alone | plays a video, tried without sound |

None was tried on a real computer yet. They warn that there is no session bus (D-Bus), which only installed apps have, and no graphics card, and go on without. Known differences:

* There is no fixed number of windows ([ADR-0074](adr/0074-the-memory-decides-how-many-windows.md)). One that there is no memory for is closed at once, and the terminal says why.
* What is transparent is black.
* A program that asks to draw its title bar itself, as many with GTK do, has only that one ([ADR-0070](adr/0070-apps-draw-their-own-header-the-system-is-gold.md)). Its choice counts until the
  window is on the screen. The corners and edges stay Toren's: the program hears that something is at all four edges (`tiled`). Which buttons are in the bar is up to
  the program: GNOME's have only the one that closes.
* When the desktop's scale is not a whole number of hundreds of percent, a program that knows `wp_fractional_scale_v1` (Firefox, GTK 4, Qt 6) draws in the screen's own pixels. One that does not draws for the next whole number: its picture is made smaller and is not quite sharp, and it costs the processor more.
* A program that changes the size of its window itself is cut off at the window's edge.
* A program with a title bar of its own can move, maximize and minimize its window with it, and fill the screen, but only right after the user pressed
  a key or a button in the window. The edges are always Toren's to drag, so its own controls for those do nothing.
* A program whose window is minimized is told to draw once a second, not with the screen, so it does not use the processor for pictures that nobody sees.
  It draws at once when the window is back.
* Menus and tooltips (`xdg_popup`) are drawn inside their window and cannot reach over its edge. Programs hear how much room there is, and
  move or shrink them. One that is still too large is cut off, which small windows with long menus show.
* The clipboard is shared by the programs of one `linux` command. Toren's own programs, and other `linux` commands, do not see it. Only a program whose
  window has the focus can put something there or hears what is in it.
* The keyboard layout is the one that Toren had when the `linux` command started. A change after that is not noticed.
* Caps Lock pressed in another window is not noticed.
* A program repeats a key that is held itself, as on other Wayland desktops, always after 500 ms and 11 times a second.
* The pointer is Toren's own. A program that names a shape (`wp_cursor_shape_v1`) gets a beam over text, a hand over links and arrows over what can be
  dragged; a picture that it sets instead is not shown, and then the pointer is the arrow.
* The mouse is never held in one place or inside a window. A program may ask for it, as games do, but never hears that it is held. It does hear how
  far the mouse moved, as long as it is over the window.

It has what a program needs for ordinary windows with pictures in shared memory: `wl_compositor`, `wl_shm`, `wl_output`, `wl_seat` (mouse and keyboard), `wl_subcompositor` (parts of a window with pictures of their own), `wl_data_device_manager` (the clipboard),
`xdg_wm_base`, `zwp_relative_pointer_manager_v1`, `zwp_pointer_constraints_v1`, `wp_viewporter` (a part of a picture, or a picture in another size), `wp_fractional_scale_v1` (the screen's scale in 120ths), `wp_cursor_shape_v1`, `zxdg_decoration_manager_v1` and, for GTK, the older `org_kde_kwin_server_decoration_manager`. The frame around a window is always Toren's
([ADR-0024](adr/0024-window-decorations.md)), and so is the title bar if the program does not ask to draw it. Missing are
dragging between programs, and what is only selected and pasted with the middle button (`zwp_primary_selection_device_manager_v1`).

When programs have a graphics card, they also find `zwp_linux_dmabuf_v1` (version 4), to pass on the pictures that the card drew without a copy of their own. Only
rows of 32-bit pixels are offered, because the host reads the pictures with the CPU, as those in shared memory. Tried on Linux on 2026-12-29: `vkcube`, drawn through Mesa's
driver Venus, was right. On Toren there is no such card yet, so programs do not see it.

Programs for X11 need an X server on top of that ([ADR-0077](adr/0077-windows-of-x11-programs.md)). An image has one, Xwayland with xwayland-satellite (`tools/x11`), but only
Steam gets it so far ([Windows](#windows-wine)). Linux programs that know only X11 still have no windows.

### The graphics card

The library answers as a virtual graphics card (`virtio-gpu`) in `/dev/dri/renderD128`, with what Mesa's Vulkan driver for such cards (Venus) and `libdrm` look for in `/sys`. The
memory of the card is ordinary shared memory, so a program maps it, sends it to another process and shows it as any other. What carries out the commands is the host's
part. In Toren that is a graphics guest (see [DRIVER_VM.md](DRIVER_VM.md#how-a-programs-drawing-reaches-the-guest)), and an app has the card if the user or
Toren has chosen it (see [ADR-0071](adr/0071-graphics-sound-and-other-devices.md) section 5): Proton at first, and others that ask for it (`devices=dri` or `all`) when the user says so on the app's
Permissions page. All others have no card, no `/dev/dri` and no `/sys`, and draw with the CPU. So does every app where there is no graphics guest.

* The driver for the card is a part of Flathub's own runtimes (`org.freedesktop.Platform.GL.default`), and Proton has one of its own. Other apps get the one of their runtime, which the
  app library fetches as an update of the app once it is to have the card. They share it, find it in `/graphics`, and it goes when no app is to have it any more.
* OpenGL works too, through Mesa's Zink on top of Vulkan. Firefox draws its pages and WebGL so, and chooses it by itself (tried in QEMU with a driver that says that it is an RTX 2060; no
  browser has been tried on a real card).
* Wine always gets it, with the app and as an update of an older one, but not the card: Mesa's `llvmpipe` and `lavapipe` draw with the CPU. Without them Wine can open windows, but a program
  that draws with OpenGL, or with Direct3D in Wine and not in Proton, fails. Programs that do neither do not load them.
* Video is still unpacked by the CPU: Venus has no way for that.

* A process that has locked itself in, as Chromium's have, cannot use the card, not even one that it opened before.
* There are no sync objects, and nothing to choose a picture for the screen with: `/dev/dri/card0` does not exist.

### Signals

The library builds the same stack frame for a handler as Linux does (`struct ucontext`, `struct siginfo`,
the XSAVE area), so handlers that change the saved registers work, as garbage collectors and language
runtimes need. When a handler returns, everything on its stack counts as untrusted: only flags that a
program may set are taken back, and the host checks the rest. A signal without a handler ends the program.

A signal can also stop a program (`SIGSTOP`, Ctrl+Z) until `SIGCONT` comes. A call that waits just goes on
waiting then, so no program sees `EINTR` because it was stopped; on Linux a few calls, such as `epoll_wait`, do that.
As on Linux, only the group in front reads from the terminal of a session, and others get `SIGTTIN` or `SIGTTOU`.
What a shell needs for `fg`, `bg` and `jobs` is there: `wait4` and `waitid` tell about children that stop and go on.
A program that is alone in its `linux` command does not stop, because nobody could continue it.

Known differences from Linux: real-time signals do not queue (one of each kind waits), and the timers that count
processor time are missing.

### Processes

Each program has its own copy of the library. `fork` is split: the library decides what the child
shares and holds it, the host copies the memory and starts the copy, and the library in the copy goes on
as the child. `execve` replaces the program inside the same process, once the new program was read and
checked, and starts scripts by their `#!` line.

A child of `vfork` or `posix_spawn` borrows the memory: it runs in its parent's process, in the parent's
place, until it calls `execve` or ends. Only then is a new process made, directly with the new program.
So starting a program needs no copy of any memory, only a process that starts empty. Bash uses `fork` for
all its commands, but glibc's `posix_spawn`, `system` and `popen` and Python's
`subprocess` start programs this way.

What programs share is not in the library but behind the host's traits: open files with their positions, pipes, file
locks, the numbers of the programs, their parents and groups, the signals between them, and how they ended.
`linux/src/shared` keeps it in one place, a `Group`, which each process asks with messages. On Toren that is a service, one for
each `linux` command ([ADR-0051](adr/0051-a-service-for-what-linux-programs-share.md)). It gives back what a process had,
however that ends. The programs of one command see each other; others do not exist for them.

The service can mark a process as confined, for good and for all that it starts
([ADR-0063](adr/0063-confining-chromiums-processes.md), step 1; `linux/src/shared/confined.rs`). It then answers that process
only about what it holds already: open files, for reading or writing as whoever sent them had them open, pipes and its own children. Finding files, named sockets,
the window server and all other programs are refused. It can get a capability for exactly those of its files that are on the disk (a *door*,
step 2; [user/README.md](../user/README.md)), which takes the place of the one for the whole folder. `chroot` sets the mark (below).

What only one process has stays there, so a program without children needs no messages for its files. A thread that waits looks
again when the service says that something changed. One that computes hears of a signal from another program after 20 ms at the latest.

Known differences from Linux:

* A `futex` in shared memory wakes only threads of the same program, so locks between programs (`PTHREAD_PROCESS_SHARED`) do
  not work yet.
* Children of a program that ignores `SIGCHLD` still wait to be collected, and `wait4` reports no used
  processor time.
* A program cannot give up the terminal of its session unless it began the session (`TIOCNOTTY`).
* `clone3`, `clone` with shared memory for anything but a thread, and `execveat` with flags get `ENOSYS`.

### Namespaces and capabilities

Programs lock themselves in with these on Linux, and Chromium does
([ADR-0063](adr/0063-confining-chromiums-processes.md), step 3; `linux/src/namespaces.rs`).

* **Namespaces for users** (`CLONE_NEWUSER` in `clone` and `unshare`, `uid_map`, `gid_map` and `setgroups` in `/proc/self`,
  `capget`, `capset`) answer as on Linux, for a program that maps its own number to itself. This is bookkeeping: a program that "has all
  capabilities" there can do nothing that it could not do before.
* **Namespaces for the numbers of programs** (`CLONE_NEWPID` in `clone` and `unshare`) are real: the first program has the number 1 there, gets the orphans, cannot be ended
  from inside, and takes all with it when it ends. The service that all share keeps whom a program can name, so the library cannot
  get around that. As on Linux, `/proc` still shows the numbers outside.
* **Namespaces for the network** (`CLONE_NEWNET` in `clone`) are real too: the copy of the process does not get the `net`
  capability, so nothing in it can reach a network. It does not find the sockets that others have given an abstract name, and
  they do not find its own.
* **Namespaces for messages** (`CLONE_NEWIPC` in `clone`) succeed, because each program is alone there already: no program can share System V or POSIX
  semaphores, message queues or shared memory by name with another.
* **The other kinds** take something away from a program too, and Toren does not do that yet. They get `EINVAL`, as from a Linux that was built without them, so
  that no program believes in a lock that is not there.
* **`/proc/self/ns`** has `ipc`, `net`, `pid` and `user`, since browsers look there for what they can use, and Chromium ends if they are missing. They are
  empty files, not links: they do not tell whether two programs are in the same namespace.
* **`chroot` to an empty folder is the lock** (`Process::chroot`, `Host::confine`). It works for a program with `CAP_SYS_CHROOT` in its namespace and one thread,
  as Chromium calls it: from a child that shares memory and folder with its parent (`CLONE_VM`, `CLONE_VFORK`, `CLONE_FS`). Then Toren takes the capabilities for the folder,
  the keyboard and the terminal from the process, for good and for all that it starts. It keeps what it has open, through a way to single files, and what
  others send it. What it writes to the terminal goes nowhere. What the runtime had in its memory of files and messages from before is wiped. Every other `chroot` gets
  `EPERM`, also one to an empty folder by the first program of the command. A process can also ask a child that shares only its folder (`CLONE_FS`) to call `chroot`
  for both, as Firefox does. The child hears yes only when every process that shares the folder is locked in already.
* **`/usr/bin/bwrap`** is the library's own, whether the runtime has one or not (`linux/src/bubblewrap.rs`): it starts the program with that lock on, taken after the loader (`ld.so`) has put the libraries in memory
  and before the program's first instruction. It understands the options that glycin uses for the helpers that read pictures. `--unshare-all` has to be among them, and `--share-net`, `--bind` and those that are not known are not served.
  The program finds none of the folders that the options name. `--seccomp` is taken and not used: the lock is there without it.
* **`/app/bin/cobalt` and `/app/bin/zypak-wrapper`** in apps from Flathub are not run (`linux/src/starters.rs`). They have Chromium, or a program built on it, ask Flatpak
  to confine its processes, since Flatpak does not let an app use namespaces. Toren does, so the library starts the browser itself in their place and it uses the lock above.
  Not taken over from `cobalt`: the user's file with flags for the browser, and the features that the app turns on in `cobalt.ini`.
* **Chromium's processes for graphics, sound and printing** are not locked in: on Linux they have only a filter, with a helper beside them whose filter lets it open files.
  Toren refuses that one, see "Filters for system calls", and Chromium would end. So the zygote that they are copied from hears that there are no filters (`starters::has_no_filters`), and they have the rights of the browser, as before.
  The processes for web pages come from the other zygote, with the lock and their filters.
* **`PR_SET_PDEATHSIG`** works, but the parent is the whole program, not the thread that started the child.
* **The memory of another program** (`process_vm_readv`, `process_vm_writev`; `linux/src/other_memory.rs`). The one that asks gets no access: the service passes on what it wants, at most 32 KiB
  at a time, and the library of the other one does it when it would take a signal, in the middle of a call too. So each piece costs an interruption, and a program that has stopped answers too. Who may ask is decided by the service,
  as Linux does with Yama at level 1: for the programs that it has started, and for those that named it, or a program that it descends from, with `PR_SET_PTRACER`. A program that has locked itself in may ask only for
  those that it has started, whatever the others say. `PR_SET_DUMPABLE` with 0 closes a program for all. Signals wait until the call is done, except `SIGKILL`. `ptrace` and `/proc/<pid>/mem` are not there.
* **Filters for system calls** (`seccomp`, `PR_SET_SECCOMP`; `linux/src/seccomp.rs`, `bpf.rs`) work as on Linux: the program for the filter, all its answers (`SIGSYS`, errors, ending the thread
  or the process), for one thread or all (`SECCOMP_FILTER_FLAG_TSYNC`), and they stay for everything that the program starts. **The filter itself protects nothing**: it runs in the program's own process. So the first filter is accepted only as a request for
  the lock above, and answers yes when Toren has taken the capabilities away:
  * It must never allow a call that opens, runs, makes or changes something by its name, whatever the arguments are. Otherwise it gets `EINVAL` and nothing changes, as from a Linux without
    filters. A filter that stops only `ptrace`, say, is refused: Toren would not make it true.
  * It must hold for all threads, and not for the first program of a command.
  * If it also never allows `socket` or never allows `connect`, the process loses the network. It keeps all of it otherwise.
  * What such a program loses is what the lock takes, also where the filter would let it through: the terminal, sockets with names, signals to others.
  * What a filter stops beyond that, such as `fork` or `mprotect`, is only the library's word. A program that was taken over can get around that part.
  * Not there: `SECCOMP_RET_TRACE`, notifications (`SECCOMP_FILTER_FLAG_NEW_LISTENER`) and strict mode.
* When a Linux program has locked itself in, the runtime gives up the Toren kernel calls it no longer needs
  (`give_up_syscalls`, syscall 59, [ADR-0063](adr/0063-confining-chromiums-processes.md) step 6): from then on each returns `NOT_SUPPORTED`, for the process and
  for every copy it makes, and the confined code, its own runtime included, cannot take them back. The kernel takes calls only from a process with one thread. So a program in a namespace
  for users gives them up before its second thread starts, except the two for the terminal, which do nothing without its capability. A program with more threads that did not have such a namespace cannot lock itself in.
* Differences: a map to another number, such as `unshare --map-root-user`, is refused (`EPERM`), and a program cannot write the map of its child.
  In a namespace for numbers all but the first program have numbers that do not begin at 2, and `SO_PEERCRED` gives the
  number outside for a program that was started there later, where Linux gives 0. After `unshare` with `CLONE_NEWPID` a program can start only one child, and `unshare` does not know `CLONE_NEWNET`.
  With a new namespace for the network, internet sockets that are open are lost, and new ones get `EAFNOSUPPORT`: there is not even a loopback.
  A program that has locked itself in can do less than on Linux: a folder that it still has open leads to no files, a descriptor cannot be opened again for more than it was
  open for, and `/proc` shows only itself and what it started. `/proc/self/fdinfo` is always empty.

### Users, priorities and locked memory

`make`, GDB and FFmpeg call these when they start, and `make` stops when they are missing. The answers
(`linux/src/small_calls.rs`) say how it is on Toren:

* There is one user, without privileges: `setresuid` and its relatives take that user only (`EPERM` for others), and `capget` says
  that there are no capabilities, unless the program made a [namespace](#namespaces-and-capabilities).
* `sched_setaffinity` accepts every set with one of the processors that the program is told of, and changes nothing.
* All programs have the same priority. `getpriority` and `sched_getscheduler` say so, and another priority or policy gets `EACCES`
  or `EPERM`, where Linux lets every program lower its own.
* `mlock` succeeds without doing anything, because Toren never writes a program's memory to a disk. When it does one day
  (ADR-0039), `mlock` has to keep its promise.
* `mincore` says of all mapped memory that it is there, also of pages that were never used.
* Processor time is not measured per program: `getrusage` and `times` give the time since the program started, and 0 for its children.

### Threads

The threads of a program share one copy of the library's state, behind one lock that the host holds during
a call. So the library never waits: a call that has to wait ends with `Outcome::Wait`, the host releases
the lock, and makes the same call again when the library says that the thread can continue. What a call has
done so far is remembered, so a time limit does not start again and nothing is written twice. Work that
needs no system call, such as taking a free mutex, does not touch the lock. Whether the lock is a problem
for programs with many threads and many calls is to be measured on Toren.

`futex` is a queue in the library, since only one program can reach the addresses until memory can be
shared (`MAP_SHARED`). Waiting, waking, bit sets, moving waiters and the list of locks to release when a thread
ends are there. Signals can be sent to one thread or to the program, each thread has its own mask and stack for
handlers, `fork` takes only the calling thread along, and `execve` ends the others.

Known differences from Linux:

* The locks with priority inheritance and `FUTEX_WAKE_OP` get `ENOSYS`. Musl and glibc use the first only for
  mutexes that ask for it.
* While a child of `vfork` or `posix_spawn` borrows the memory, system calls of the other threads wait. That
  is until the child's `execve` or end.
* A signal for the program goes to any thread that does not block it, not first to the first thread.
* A program can have 1,024 files open, and 65,536 when it asks for that with `setrlimit`. Of files on the disk one app can have 65,536
  different ones open.
* `poll` and `select` read their list anew when the wait goes on. If another thread closed one of the descriptors meanwhile,
  the answer says so. On Linux they wait for the old file, and `select(2)` tells programs not to count on either. All other
  calls keep the file that they wait with, as on Linux.
* A program tells the service that a thread has ended together with its next question. A signal for that thread from another
  program (`tgkill`) just before that is lost without an error.

### Sockets and waiting for many descriptors

A connected socket is two pipes, one in each direction, so the host needs nothing new for the data. An
`eventfd` is a counter in the host, and so is a timer that is a file (`timerfd`): the host keeps when it rings, and whoever waits for it waits until then. Programs find each other by a path, which is a file of its own kind, or by an
abstract name. The host keeps who listens where and who waits to be accepted. On Toren that is part of the
[shared state](#processes), and only programs that are given the same shared state can reach each other.

A message can take open files along (`SCM_RIGHTS`). They belong to its first byte, are held on the way, and get new
numbers in the program that receives them. A receiver never gets the files of two messages at once. The host keeps them
with the pipe, and hands back those that nobody can receive any more.
With `SO_PASSCRED` the receiver also hears which process sent a message (`SCM_CREDENTIALS`): its number, and the one user and
group that there are.

Some sockets keep messages apart. Browsers use `SOCK_SEQPACKET` between their processes, and `SOCK_DGRAM` works in
pairs (`socketpair`). Such a pipe holds a row of messages, each with its own open files, and what does not fit in the
reader's buffer is lost. About 200 KB can wait, with 256 bytes counted for each message beside its own.

`poll`, `select` and `epoll` share one mechanism. The host counts the changes of each pipe and counter. A wait
looks at every descriptor, remembers the counts, and looks again when one of them has changed. The counts also
tell `epoll` what is new since the last report (`EPOLLET`).

Known differences from Linux:

* A `timerfd` with a time of the clock of the day does not notice when that clock is set.
* With `AF_UNIX`, datagram sockets exist only in pairs: one that is made with `socket` can only be used for
  `ioctl`, and `bind`, `connect` and sending to a name, as for `syslog`, are errors. Names that the system chooses are missing too.
* One message is at most 64 KiB (`EMSGSIZE`), where Linux allows about 200 KB. `sendfile` to a socket that keeps
  messages apart answers `EINVAL`.
* `MSG_PEEK` does not show the open files that come with a message, an `epoll` cannot be sent (`EOPNOTSUPP`), and two
  sockets that were sent through each other stay until all programs have ended.
* A socket that is made before `fork` and connected or named after it is so only in the program that did it. A
  socket that listens is shared as on Linux.
* What an `epoll` watches belongs to the process. After `fork` parent and child each have their own copy, where
  Linux has one that they share.
* An `epoll` can watch another one, up to five in a row, as on Linux (`ELOOP` beyond that, and for a ring). Electron waits that way for what Node waits for.
* `epoll_wait` looks at all watched descriptors, so its time grows with their number. On Linux it grows with the
  number that are ready. To be measured before a server with thousands of connections matters.
* Closing a socket with unread data ends the stream for the other side, without `ECONNRESET`. The same goes for a
  connection that nobody accepted when the listener ends.
* With `EPOLLET`, an `eventfd` with `EFD_SEMAPHORE` is also reported again after a read that leaves something.

### `/proc`

`ps`, `pgrep`, `top`, `free` and `tmux` read `/proc` to see which programs run. What knows the programs of one `linux` command also
has these folders (`linux/src/system_files.rs`): the host's own files do not contain them, and nothing is written to a disk. Each program
tells the others its name, path and arguments when it starts. What a file says is written by the library of the program that
reads it. There are `cpuinfo`, `filesystems`, `loadavg`, `meminfo`, `mounts`, `stat`, `uptime`, `version`, four names below `sys/kernel` and the
limits of `inotify` below `sys/fs`, and for each program `cmdline` (4,096 bytes at most), `comm`, `exe`, `fd`, `maps`, `mountinfo`, `mounts`, `ns`, `stat`, `statm` and `status`, and
`task` with a folder for each thread (`comm`, `stat` and `status`). Browsers count their threads by the links of `task` before they give up
rights, and end if it is missing.

A program that writes over its arguments to say what it does (`setproctitle`) reads the new text in its own `cmdline` at once. The others get
it when the program also sets its name (`PR_SET_NAME`): that is when it tells them.

A program sees only the programs of its own `linux` command, not Toren's own and not those of another command.

Known differences from Linux:

* What is not measured is 0: processor time, the load, and the memory of other programs. Everything counts as idle time.
* Another program that runs always counts as sleeping, with one thread. Its `task` has only the first
  one. There is no `environ`, `cwd` or `limits`.
* A program can list its own `fd` only, and read its own `maps` only (the others are empty). `maps` has no names of files.
* `cpuinfo` lists the common features of the processor, and those that need AVX only where programs can use it (ARCHITECTURE.md).
* `exe` still has the old path when the program's file was renamed or removed.

### Watching files

Programs that want to hear when files change (`inotify`: file managers, `tail -f`, everything that uses GLib) hear of what the
Linux programs of the same `linux` command do. The library tells the host what its program did
(`linux/src/watching.rs`), and the host keeps who watches what, the events that nobody has read, and the names under
which files are open (`linux/src/ram/watches.rs` and `opens.rs`). So the last program that closes a file causes the event,
also when it was killed, and an open file that is renamed is reported with its new name. As long as nobody watches, a process does not
tell what it reads and writes, so that this costs nothing.

Known differences from Linux:

* **What other programs of Toren do with the files under `/linux` is not noticed**, nor what another `linux` command does. The file service has
  no way to tell yet.
* Starting a program and mapping a file cause no events for the files that are read for that.
* The events that wait for one program can have 256 KiB together, then `IN_Q_OVERFLOW` comes. Linux counts events, 16,384. All programs together can watch 8,192 files.
* When a file is watched for the first time, a program that is just then reading or writing in another thread can miss telling of that one call.

### Network

`AF_INET` sockets, TCP and UDP, are in `linux/src/inet.rs`. The library keeps what Linux has and Toren's network service has
not: options, time limits, waiting, the error that is told once. Everything else is a call to the host (`linux/src/network.rs`),
and on Toren the host asks `net-service` ([ADR-0053](adr/0053-tcp-and-udp-for-programs.md)). A socket is a capability of the process, so data does not
pass the service that the programs share. One bit in the process's notification says that some socket changed, and each
socket counts its changes, which `poll`, `select` and `epoll` compare.

A program started from the shell reaches the internet. The home network (private addresses, the router, printers) answers
`EACCES`, unless it was started with `linux --home <program>`. For an app that was started from the menu the user is asked, and `connect` takes until the answer. With `linux --listen <program>` it can be a TCP server. Where there is no network service, `socket` gives
`EAFNOSUPPORT`, as on a Linux without IPv4. Names need no `/etc/resolv.conf`: without one, musl and glibc ask 127.0.0.1, and
`net-service` answers that.

`linux/tests/programs/network.rs` uses it as Rust's standard library does, in the QEMU cases `usb-net` and `network-time`.
Tried by hand in QEMU: Ubuntu's `curl` with glibc, for a page and for a name (2026-12-23). No real network yet.

Which network interfaces there are is told by `AF_NETLINK` sockets (`linux/src/netlink.rs`), which `getifaddrs` uses, and by
`ioctl` (`SIOCGIF…`): the loopback, and one network card with the machine's address when `net-service` has one. The library
answers itself, without a call to the network. Only `RTM_GETLINK` and `RTM_GETADDR` are answered. Routes and all other questions get `EOPNOTSUPP`, changes get `EPERM`, and
other kinds of netlink sockets `EPROTONOSUPPORT`.

`/proc/net/dev` and `/proc/net/route` say the same as files, with the router. How much was sent and received is zero there. Wine reads the routes
before it tells a Windows program anything about network cards: without that file `GetAdaptersAddresses` fails with error 50.

Known differences from Linux:

* The card is always called `eth0`, and its hardware address is told as zeros: a program does not need it, and could recognize the
  machine by it. A program that wants to be told when something changes hears nothing. The options for strict checks and longer error messages are refused, as by an older Linux.
* `listen` without `--listen` gives `EACCES`. Except at 127.0.0.1, that a port is taken is told by `listen`, not by `bind`, and after `bind` to port 0
  `getsockname` knows the port only once the program listens. At most 16 connections wait for `accept`.
* 127.0.0.1 is the program's own, with those that it started: it cannot reach other apps there, and they cannot reach it. That is so for TCP.
  A server that listens at all addresses (0.0.0.0) is not found there. Datagrams to 127.0.0.1 are refused, but for those to port 53, and `bind` gives
  `EADDRNOTAVAIL` for UDP, as for any other address of the machine.
* A `connect` to 127.0.0.1 where nobody listens gives `ECONNREFUSED` at once, also to a program that does not wait. Linux says `EINPROGRESS` first.
* `connect` after `bind` to a port of one's own choice gives `EADDRNOTAVAIL`, and for UDP that `bind` gives `EACCES`.
* No IPv6 (`EAFNOSUPPORT`), raw sockets, `ping`, broadcast or multicast.
* A process gets at most 15 network sockets from the one that made it with `fork`, or that starts it, and more if there is no
  console to pass on. Any use of the others but closing them gives `EOPNOTSUPP`. Options and time limits that one process sets
  later are not seen by the other. That goes for a socket that came with `SCM_RIGHTS` too, where the options of the sender at that moment
  come along. The host's service has the socket while it is on its way, at most 64 at a time (`EOPNOTSUPP`). A program with
  its own sandbox ([namespaces](#namespaces-and-capabilities)) can neither send nor receive one: the message comes without it (`MSG_CTRUNC`).
* `SO_KEEPALIVE`, `SO_LINGER` and `TCP_CORK` are accepted and do nothing.
* A UDP socket hears only the latest 16 machines and ports that it has sent to, and loses what does not fit in 64 KiB, or 512 KiB for a few sockets that have needed it.
* All programs of one command have 192 sockets on the network together, and 128 others.

### Dynamically linked programs

The library loads the program and the loader that it names (`ld.so`) and starts the loader, which does the
rest with ordinary calls: it opens the libraries in the program's own file tree and maps them. The C library
is always the program's own, so there is no list of supported versions.

A private mapping of at most 256 KiB is filled when it is made. A longer one is loaded when the program touches it, 64 KiB at a time
([ADR-0061](adr/0061-files-are-loaded-when-a-program-touches-them.md)). The programs of
one command or app share what they read of a file in both ways, glibc for example, and each gets a copy of a page when it writes there
([ADR-0066](adr/0066-linux-programs-share-the-file-pages-that-they-read.md)). Two commands share nothing. A program with several
threads gets a copy at once of a part that it may write to.

Programs are told how much memory the machine has and what they can still get of it, without the system's reserve (`sysinfo`,
`/proc/meminfo`). Many of them size their caches by it. The runtime cannot ask the kernel for that, so the shell that started
the command writes it in the page for the keyboard, and again once a second. `Shell::memory_for_programs` is the one place
that decides what they see.

Memory that a program asks for is counted at once, so that a lack of it is an error that the program can handle. The
exception is a mapping of more than 1 MiB without a file, which gets its memory when the program touches it, 256 KiB at a time. Up to 32 MiB there must be as much left when it asks.
V8 makes 512 MiB for code writable in every process, and uses a few of them. If nothing is left at a touch, that program ends
with `SIGKILL`, and no other. As on Linux, one mapping cannot be larger than the machine's memory, except with `PROT_NONE`.

A program may ask for memory that it can both write and execute, but a page never allows both at once (W^X). It starts
writable. When the program executes it, the processor reports a fault, and the library turns that page into code; when
the program writes there again, back into data. Loaders and JIT compilers write first and run later, so this
happens seldom. Known difference from Linux: an instruction that writes to a page that it is in itself gets `SIGSEGV`.
A host that cannot report faults refuses such memory with `EACCES`, which Toren did before ABI 0.57.

There are no extended attributes (`EOPNOTSUPP`). Programs that find that
a call is missing (`ENOSYS`) usually try an older one, as the C library does for `clone3`.

### What the kernel needs, in order

None of these is only for Linux; [API.md](API.md) lists most of them for native programs too.

1. **Floating point and SSE in user mode**: *done (ABI 0.45, DOS-233)*, for all programs, with the state saved
   eagerly per thread because of CVE-2018-3665. AVX too since ABI `avx`; where it is off, `cpuid` says so through `OSXSAVE`.
   A new Toren thread starts with initial registers, while a Linux `clone` or `fork` child inherits its
   parent's: the library has to copy them itself (`fxsave64` in the parent, `fxrstor64` in the child).
2. **User-space ASLR** ([#637](https://github.com/PsychoTed/Toren-OS/issues/637)): *done (ABI 0.43)*. The
   range below 4 GiB stays free for fixed-address programs. A second image in one process is not needed: a
   launcher can put the runtime and the program's code into one file (ADR-0042).
3. **System calls of a Linux process delivered to its runtime** (ADR-0017 requirement 2, only this
   part of it): *done (ABI 0.46, `syscall_redirect`)*. The way back needs no kernel call.
4. **`mem_protect`**: *done (ABI 0.48)*. Changes mapped pages between no access, read, and read and write.
   Later `mem_reserve` (ADR-0039) for programs that reserve much more than they use.
5. **Faults delivered to the runtime** (the rest of requirement 2): *done (ABI 0.57, `thread_upcall`,
   [ADR-0049](adr/0049-faults-and-interruptions-to-the-linux-runtime.md))*. Signals such as `SIGSEGV`
   are made of them, and an **interruption** of a running program at a time or by another thread, for timers
   and `kill`. The runtime also reads and sets the interrupted thread's floating point state, because a
   signal handler gets it on its stack and may change it.
6. **Copy-on-write clones** of memory (requirement 5) for `fork`: *done (ABI 0.58, `process_clone`,
   [ADR-0050](adr/0050-a-copy-of-a-process-shares-its-pages.md))*. What the programs share
   after a `fork` is in [a service](#processes). `vfork` and `posix_spawn` need no copy. In QEMU without
   hardware virtualization, so only the relation says something (a self-test kernel, the best of five, milliseconds):

   | Memory in use | Share the pages | The copy then writes to 1 page in 16 | It writes to all | Copy all at once instead |
   |---|---|---|---|---|
   | 1 MiB | 0.37 | 0.42 | 1.1 | 1.3 |
   | 8 MiB | 2.1 | 2.5 | 8.9 | 13.3 |
   | 64 MiB | 16.9 | 20.5 | 77.4 | 108.4 |

   The columns in the middle include the time to share. Not measured on a real computer yet.
7. **More than 16 threads per process**: *done (ABI 0.69)*, 128 now, and 512 in the whole system. For threads that sleep and wake each other, notifications are enough.
   **Wait on an address** (requirement 3) would save calls, which is to be measured, and is needed for `futex` in
   shared memory.
8. **Mapping files**, in two parts:
   * (a) *A program makes its own pages executable*, behind a capability, never writable at the same time: *done (ABI 0.56,
     [ADR-0047](adr/0047-code-made-while-a-program-runs.md))*. The runtime fills pages from a file and then turns them into
     code, which is enough for `ld.so`, `execve` and programs that make code themselves. Since ABI 0.75 the kernel can also make
     pages that are already filled, so that long files are loaded when they are touched (ADR-0061).
   * (b) *Several programs map the same pages of a file*, as `wineserver` does to tell the Windows programs things: *done
     (ABI 0.61, parts of an object in `mem_map_object`, [ADR-0052](adr/0052-the-file-service-owns-shared-file-pages.md))*.
     Private mappings share pages too since ABI 0.83 (ADR-0066).
9. **The time page** (requirement 4): *the need for it is met (ABI 0.70)*. A program gets the processor's counter's rate and
   start, which do not change. The Linux library gives programs the functions that Linux calls the vDSO, which read the
   clock from them without a system call. The time since 1970 is taken with a system call once a second, since somebody may
   set the clock, and other programs hear of that within a second.
10. **Memory that is zeroed and mapped when it is first touched**, but counted when it is asked for, as
    [ADR-0039](adr/0039-shared-memory-model-and-swap.md) has it: *done (ABI 0.53, bit 2 of `mem_map`)*. The
    runtime uses it for the program's memory and its own. It is still counted, also when nobody touches
    it, but since ABI 0.66 a program can have all the memory that the system's reserve leaves.
11. **A GS base for the program**, which only Windows programs need: *done (ABI 0.60, `thread_set_base` with 2,
    [ADR-0049](adr/0049-faults-and-interruptions-to-the-linux-runtime.md) point 9)*. The runtime finds its own data with GS too, so the
    kernel gives it its own base when it hands over a system call or an event. For a program with a GS base each system call costs one more to go back.
12. **32-bit code inside a 64-bit program**, which only 32-bit Windows programs need: *done (ABI `code-32-bit`, `thread_set_base` with 3,
    [ADR-0017](adr/0017-personalities-and-abi-preparations.md))*. There are no 32-bit Linux programs: the one 32-bit system call that the
    library answers is `set_thread_area` (`int 0x80` with 243), because Wine makes it from its 64-bit code. A new thread starts without the
    segment, where Linux gives it a copy.

## Windows (Wine)

Wine runs on top of the Linux layer once it is mature. We do not need to defeat Windows on Tuesday.

The first goal is one small Windows program in text mode. In the library's tests, Wine 9.0 runs one: it prints, uses a
file and threads, and makes code while it runs (`linux/tests/programs/windows.rs`). That is on an ordinary
Linux machine, with the smallest `C:` drive that Wine accepts and without its background programs.

The same program runs on Toren in QEMU, with the same `C:` drive, directly in the terminal (the case `linux-wine`,
[TESTING.md](TESTING.md)).

With all its background programs Wine also runs `cmd.exe` there, unchanged from Ubuntu: a batch file with loops, pipes and an exit status, the registry, which is still
there when Wine starts again, and `ipconfig`. Tried by hand in the same way (2026-12-26, 4 GiB of memory): `hostname`, `whoami`, `findstr`, `fc`, `where`, `xcopy`, `attrib`, `net start`,
`sc`, `tasklist`, `taskkill`, `wmic`, `systeminfo`, `reg export`, `cscript` with JScript and VBScript, and `msiexec`. They print what they print on Linux, but for the names and sizes of the machine, and
for background programs that had already ended for lack of work. On a mini PC with an i5-7200U
five of these programs gave the right answers, the first after 2.5 s and the others after 0.4 to 0.9 s each.

Wine 10 also opens windows. Tried by hand in QEMU (2026-12-27): Notepad, and the ordinary installers of 7-Zip (32-bit and 64-bit) and of Notepad++
(32-bit, made from its own script), and then the programs that they installed. A 32-bit program needs Wine's `i386-windows` DLLs, but no 32-bit Linux libraries.

What stopped Wine, in the order in which it showed:

1. Signals to single threads of other programs, by which `wineserver` reaches the threads of Windows programs. Without them it crashed at the end and lost the registry.
2. Memory. Wine with its background programs takes about 550 MiB, so 768 MiB in the computer is enough and 512 MiB is not.
3. `sched_setaffinity`, only a complaint.
4. The list of network interfaces, without which `ipconfig` waited forever.

What is left:

* Speed. Measured in QEMU without hardware virtualization and with one processor, and the same Wine in the same QEMU on Ubuntu's kernel (2026-12-26):

  | | Linux | Toren before | Toren now |
  |---|---|---|---|
  | The first program, with the start of Wine | 6.6 s | 73 s | 55 to 59 s |
  | Each one after it | 1.4 s | 14 s | 10 to 11 s |

  So most of it is ours, not QEMU's. Wine's own code is 3 to 5 % of the time. The rest is questions between Toren's processes: one `hostname` made about 51,000 to the
  service that the programs share, now 18,900, and each of them switches processes twice. Most of them are the reads and writes of the pipes between Wine's own processes.
  The last step, with less work for each question, was measured alone, before and after side by side on a busier machine than the table: 72 to 59 s for the first program and 9.4 to 7.6 s for each
  one after it, with 20 % fewer instructions. What is left is spread out: the kernel's message passing is the largest part. Not measured on a real computer yet.
* Wine's own first start, which makes the `C:` drive (700 MB), works in the library's tests, in 54 seconds instead of 4. On Toren in QEMU it makes the
  same 844 files (2026-12-26, one processor, 4 GiB of memory), and `cmd.exe` runs from that drive afterwards. It takes 440 seconds there, so the program that started it gives up after about 5 minutes
  with status 53 (Wine's "DLL not found"), while the rest is written. The next program works. Not measured on a real computer yet.
* A Windows program's sound (`PlaySound`) comes out through Wine's driver for PulseAudio and Toren's sound service ([SOUND.md](SOUND.md)). In QEMU without
  hardware help it plays to the end but with gaps, because each step takes too long there. With QEMU's clock tied to the instructions instead (`-icount shift=0`, about a slow
  computer) the tone is whole but for two gaps of 30 and 49 ms (2026-12-29). Not heard on a real computer yet.
* No real graphics card has been tried.

**Toren's look.** Windows programs that let Windows draw their controls get the colours of the user's theme, and Toren's font. That is written into Wine's own settings
(`user.reg`, a text file) before the first Windows program starts, by the runtime, as the app itself (`user/wine-look`, `user/linux-runtime/src/wine.rs`). Wine is not changed, and nothing of
Microsoft's is used. It is written once for each theme, so what the user changes in Wine's settings stays until the theme changes. Programs that draw everything themselves look as they always do.
It goes for any installed app whose program is `/app/bin/wine` and that the desktop starts. Such an app also runs until the last Windows program has ended, not only the first, because an installer
often starts what it installed as its last step. A strip of Wine's own title bar, about 6 pixels, is still there below Toren's.
Wine's parts for .NET Framework and for web pages inside programs (Mono and Gecko) are packages of their own, which come with Wine. Without one of them Wine is told not to ask for it, and
programs that need it do not run.

**From Files.** A double click on a `.exe` or `.msi` asks whether it may start, and then Wine starts it, also when Wine runs already ([ADR-0045](adr/0045-the-file-managers-access-to-the-home-folder.md), section 8).
Each program has a `C:` of its own, in `/user/apps/windows/<id>/`, and sees nothing of the user's or of other programs'. Wine makes them ahead of time, which takes about a minute: the
first one 20 seconds after the desktop has started, and the next when no Windows program runs any more. A new program takes the one that is ready and copies nothing
(`user/linux-runtime/src/wine.rs`, `user/shell/src/target/wine.rs`). When Wine gets a new version, a `C:` is updated the next
time its program starts. A program gets a copy of its one file, so one that needs other files from its folder does not work from there. Ordinary installers are one file.
Wine only waits some seconds for its own desktop, and on a slow or busy computer a program would then go on without a window. So Toren starts that desktop first and waits for it, and
keeps it until no program runs that is not Wine's own, since from a USB stick one can take minutes to load before it begins using it.
While an installed program starts, the desktop says so until its first window is there (`user/gui-control-server/src/start_note.rs`).
A program that asks which file to open, or where to save, gets Toren's own file dialog, which starts in the user's Documents, and then that one file (`T:\<number>\<name>`) for as long as it
runs. It goes for both of Windows' ways to ask, `GetOpenFileName` with `GetSaveFileName` and `IFileOpenDialog` with `IFileSaveDialog`, in 32-bit and 64-bit programs. A small `comdlg32.dll` of our
own stands before Wine's (`user/wine-dialogs`), and asks through the portal that Linux apps use. Wine's own dialog, which only sees the program's `C:`, still opens where a program asks for
a folder. Toren's dialog gives one file at a time, and not the title, the first folder or the extra controls that a program wants.

**Games.** A program that uses Direct3D starts with Proton instead, and Proton is fetched from Flathub when the user agrees
([ADR-0072](adr/0072-games-run-with-proton.md)). Tried in QEMU with small programs of our own for Direct3D 11 and 12: they draw,
also in the Proton that Toren itself had fetched from Flathub and installed there (2026-12-29). No real game has been tried, nor a real computer. With a graphics guest
Proton draws with the graphics card ([above](#the-graphics-card)); so far that guest is in no released image, and the processor draws, which is far too slow for most games.

**Steam.** The client for Windows runs in Wine, not in Proton. The user downloads its installer from Valve; it is not on any image, and Toren does not change it. One process draws the windows for another there, which
Wine can only do with X11. So Toren knows the installer and the client by their names (`user/shell/src/windows_file.rs`) and starts an X server for them inside their app, before Wine's desktop
([ADR-0077](adr/0077-windows-of-x11-programs.md)). Its two programs are 6 MB, come with the image and are written into the app's folder at the first start. The web part of the client needs
OpenGL, and closes over and over without it. It begins with its own setting "GPU accelerated rendering in web views" off (`user/wine-look`): Wine has no graphics card here, and the setting costs
200 MB of memory. The user can turn it on in Steam, and Toren leaves that alone. Seen on a real computer on 2026-12-31, with 5 GB of memory: the installation, the client's own update, and its
complete sign-in window, which has also stayed black once (DOS-335). With 4 GB that window takes 80 % of the memory. Not there yet: signing in, and a game out of the client.

A document opens in a Windows program too: "Open with…" in Files, or a double click on a type that no app is known for, asks which of the installed ones it is for, and that is remembered for the
type ([ADR-0045](adr/0045-the-file-managers-access-to-the-home-folder.md), section 7). The program gets the file as one from the dialog (`T:`), and opens it in the window that it has if it runs already. Not there yet: several files at a time, and programs without a shortcut.
Installed Linux apps are among the answers too, those whose desktop file says that they open files (`%f`, `%F`, `%u` or `%U` in `Exec`). Such an app gets the file in `/picked`, as one from the
dialog: as an argument when it starts, and through `org.freedesktop.Application.Open` on its bus when it runs already. One that does not answer to that gets no second file until it is closed,
and the desktop says so. `MimeType` is not looked at: the user can choose any of them for any file.
`U:` is the user's home, and shows nothing until the user lets the program have all files.
`W:` is Wine's folder with Mono and Gecko, since Wine finds Mono only on a drive.
The shortcuts that an installer puts in the Start menu are in the Apps menu, with the icon that they name (`user/shell/src/windows_icon.rs` finds it, and `user/image-decoder` draws it,
in a process without any rights). Those that it puts on the desktop come on Toren's, once each
([ADR-0083](adr/0083-installers-put-shortcuts-on-the-desktop.md)). A Windows program is removed from the Apps menu: a click on it with the right button and "Remove this program", or Delete, asks, and then it goes with its whole `C:` and what it saved there, unless it is open. What it saved through Toren's dialog is the user's and stays. Not there yet: removing one that put no shortcut in the menu, and starting a newer installer in the `C:` of the older one.

For the terminal Wine needs its `conhost.exe`, on Linux too, and that needs seven more
DLLs.

Measured on Linux with Wine 9.0 from Ubuntu 24.04 and a program
of ten lines that prints a text and writes a file, with the prefix (the folder with Wine's `C:` drive) made before:

| | As installed | Without Wine's background programs |
|---|---|---|
| Linux processes started | 17 | 5 |
| Messages with open files (`SCM_RIGHTS`) | 460 | 40 |

In the smaller case three programs run at the same time, and they use 44 files with 40 MB in all. What they need beyond ordinary
Linux programs:

* open files sent from `wineserver` to the others: done in the library,
* the GS register, where Windows programs keep what belongs to a thread: done, also on Toren,
* memory that is asked for as writable and executable at once while a DLL is loaded, and then gets its final access:
  done in the library,
* pages of a file that `wineserver` writes and the others read: done, also on Toren,
* the addresses that Wine's DLLs are made for, just below `0x7000_0000_0000`: free, so the runtime lies lower,
* several processes, handlers for faults, and memory that is both writable and executable: done, also on Toren.

## Emulators

* Open-source emulators run sandboxed and are associated with file types, so that a `.rom` opens in the right
emulator.
* They receive capability to the ROM file, display, audio and controller, nothing else.
* JIT emulators work under W^X via double mapping (see MEMORY.md).

## Open questions

* ~~Should the Linux layer reside in a dedicated service or as a library in each program?~~ Answered in
ADR-0017: runtime in the process on the hot path, shared services for shared state.
* ~~Which Linux ABI version are we targeting (kernel version that `uname` reports)?~~ 5.15, see ADR-0042.
* Which directories a Linux program sees.

