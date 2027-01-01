# Architecture Decision Records (ADR)

Every decision: why it was made, which alternatives existed and which drawbacks we accepted. Template: [0000-template.md](0000-template.md).

## Rules

- **Decided ADRs are historical documents and are not modified.** A new decision that changes an old one
  gets a new ADR with the field "Replaces: ADR-XXXX", and the old one gets only the status
  "Superseded by ADR-YYYY" (and a link). That way one can follow the entire reasoning, e.g.
  ADR-0009 → ADR-0042 (new signature combination) → ADR-0079 (phase-out), without digging in the Git history.
- **Clarifications without change in substance** also get a new ADR, with the field "Supplements: ADR-XXXX". The
  old one then gets only a reference in the status line ("Supplemented by ADR-YYYY"), so nobody reads it
  without the clarifications.
- Corrections of typos and broken links are permitted. Changes in substance are not.
- **ADR-0001–0014 are the baseline**, established 2026-12-08 when the initial documentation was set up.
  Some of them were revised during that day (e.g. ADR-0009, where LMS was replaced by SLH-DSA). From now
  on the rules above apply.

## Status: "to review"

On 2026-12-29 John approved 25 proposals together, because Toren was already built on them. They are decided, but he has **not gone through them one by one**.
He wants to do that later, to see if any of them was a mistake. The table says "to review" until then.

- When one has been reviewed and stands, "to review" goes away here and in its status line, which gets the date.
- When one was a mistake, a new ADR replaces it, as the rules above say.
- "Partly built" means that the direction is decided and parts of it do not exist yet. The line "Implementation" in the ADR names them.

## Type: how binding a decision is

Not all decisions are equally fundamental. The type states how expensive it is to change the decision, so nobody
treats the choice of scripting language as equally sacred as the user's right of ownership.

| Type | Example | Character |
|---|---|---|
| Core principle | The user owns their data, license | Very hard to change |
| Architecture | Microkernel | Expensive to change |
| Security policy | Capability-based access | Central to the system |
| Technology choice | Rhai | Relatively replaceable |
| Implementation | Limine | Replaceable |
| Algorithm choice | SLH-DSA | Intentionally replaceable (crypto-agility) |

| ADR | Decision | Type | Status |
|---|---|---|---|
| [0001](0001-stable-rust.md) | Rust (stable, no_std) as language for the kernel | Technology choice | Decided |
| [0002](0002-own-kernel.md) | Own kernel, not Linux | Architecture | Decided |
| [0003](0003-microkernel.md) | Microkernel and no loadable modules in ring 0 | Architecture | Decided |
| [0004](0004-capabilities.md) | Capability-based security | Security policy | Decided |
| [0005](0005-limine.md) | Limine as bootloader (for the time being) | Implementation | Decided |
| [0006](0006-i18n-and-events.md) | Message IDs, structured events and translation in user mode | Architecture | Decided |
| [0007](0007-wx-policy.md) | W^X without exception in the kernel, double mapping for JIT | Security policy | Superseded by [0015](0015-physical-wx.md) |
| [0008](0008-license.md) | License: MIT OR Apache-2.0 | Core principle | Decided, amended 2026-12-18 (MPL-2.0 as unmodified dependencies) |
| [0009](0009-post-quantum-cryptography.md) | Quantum-safe cryptography and crypto-agility | Algorithm choice | Decided |
| [0010](0010-dfs-separate-library.md) | Own filesystem, developed as a separate library | Architecture | Decided |
| [0011](0011-rhai-user-mode.md) | Rhai as scripting language, never in ring 0 | Technology choice | Decided |
| [0012](0012-key-hierarchy.md) | One unified key hierarchy | Security policy | Decided |
| [0013](0013-filenames-per-volume.md) | Filename policy per volume | Architecture | Decided |
| [0014](0014-ownership.md) | User, Administrator and System Owner | Core principle | Decided |
| [0015](0015-physical-wx.md) | Physical W^X in the kernel, controlled JIT exceptions only in user mode | Security policy | Decided |
| [0016](0016-console-palette.md) | The console's color scheme is fixed | Implementation | Decided |
| [0017](0017-personalities-and-abi-preparations.md) | Layer model for programs, Linux as personality in the process, ten requirements on ABI and compatibility | Architecture | Decided |
| [0018](0018-realtime-and-audio.md) | Real-time and professional low-latency audio as architectural goal | Architecture | Decided |
| [0019](0019-gui-in-user-mode.md) | Graphical user interface entirely in user mode: compositor, surface contract and toolkit | Architecture | Decided, supplemented by [0020](0020-surface-contract-lifecycle-and-recovery.md), [0024](0024-window-decorations.md) and [0025](0025-secure-attention-key-and-display-path.md) |
| [0020](0020-surface-contract-lifecycle-and-recovery.md) | The surface contract: ownership, buffer lifecycle, compositor budget and recovery | Architecture | Decided, supplemented by [0024](0024-window-decorations.md) and [0025](0025-secure-attention-key-and-display-path.md) |
| [0021](0021-hypervisor-prototype.md) | Optional hypervisor feature in the kernel, prototyped with x86_vcpu | Architecture | Decided (prototype scope) |
| [0022](0022-driver-strategy.md) | Driver strategy: Linux drivers in an isolated VM first, compatibility runtime later | Architecture | Decided (direction) |
| [0023](0023-capabilities-and-ipc-implementation.md) | Capabilities and IPC in 0.5: handles, budget, derivation tree, revocation, synchronous endpoints | Implementation | Decided, to review |
| [0024](0024-window-decorations.md) | Window decorations: server-side by default, a trust border the client cannot cover | Architecture | Decided, supplemented by [0025](0025-secure-attention-key-and-display-path.md) |
| [0025](0025-secure-attention-key-and-display-path.md) | Secure attention key, write-only framebuffer and a minimal input path | Security policy | Decided |
| [0026](0026-user-space-driver-abi.md) | User-space driver ABI | Architecture | Decided |
| [0027](0027-app-sandboxing-policy.md) | App sandboxing policy: every program in its own box | Security policy | Decided, partly built, to review |
| [0028](0028-settings-storage-and-themes.md) | Settings in three tiers (boot, system, user) behind a settings service; themes as colour roles, trusted surfaces not themable | Architecture | Decided, supplemented by [0038](0038-filesystem-layout-and-volume-names.md) (settings move to `/config`) |
| [0029](0029-app-facing-rust-api.md) | App-facing Rust API: layers above the syscall ABI, stability, typed capabilities, errors, one wait set, kernel gap list | Architecture | Decided, partly built, to review |
| [0030](0030-user-space-process-creation.md) | User-space process creation: spawner capability, image copied from a memory object, explicit derived grants, process handle | Architecture | Decided, to review |
| [0031](0031-desktop-shell-layout-glass-and-workspaces.md) | Desktop shell: top bar with tray and clock, dock, logo start tree, window style, glass from a once-blurred wallpaper, workspaces and extend/clone | Architecture | Proposal |
| [0032](0032-network-stack-and-browser-track.md) | Network stack in user mode (NIC driver, `net-service` with smoltcp, TLS in the program) and the browser track (pure Rust Blitz + Boa first, then Servo; one content process per site); no network or TLS code in the kernel, no kTLS-style offload; online from the ISO through the driver VM, a USB cable as the fallback | Architecture | Decided, partly built, to review |
| [0033](0033-app-toolkit-api.md) | App toolkit API for 0.7: declarative views (state, messages, view), stable and unstable parts, Cosmic Text, Fluent translation files with live language switching, the calculator as first app | Architecture | Decided, partly built, to review |
| [0034](0034-driver-manifests.md) | Driver manifests: each driver ships a manifest (match ids, requested grants, services); a user-space starter matches devices; trusted only from the verified system image; kernel retire profiles cap every request | Architecture | Proposal |
| [0035](0035-acpi-aml-in-user-space.md) | ACPI AML runs in a user process (`acpi-server`): kernel hands over copies of the DSDT/SSDTs, no hardware access at first, then kernel-checked access one space at a time; vendored `acpi` crate | Architecture | Decided, to review |
| [0036](0036-app-manifests-and-the-apps-menu.md) | App manifests: `apps/<id>/app.conf` names the app, its menu label and category and a closed set of grants; read at build time only, the kernel launches by module name and grant bits, the Apps menu is generated | Architecture | Decided, to review |
| [0037](0037-powerbox-file-open-and-save.md) | Powerbox file open and save: a trusted `powerbox` process draws the dialog, the compositor marks it and vouches for user input, apps get a badged tfs-server capability for exactly the chosen file or folder; session-long by default, persistent only on request; one Permissions page per app, no extra prompts | Architecture | Decided |
| [0038](0038-filesystem-layout-and-volume-names.md) | Default filesystem layout and volume names: one tree of TFS volumes by role (`/system` read-only image, one volume per app on any library, `/apps/<kind>/<id>/<version>` with the kinds `toren`, `linux` and `windows` and at most one previous version as a CoW snapshot, `/config`, `/home/<user>`, `/logs`, `/temp`), per-app data in the user's home reached as capabilities, user-chosen labels over stable UUIDs with `/vol/<label>`, no drive letters | Architecture | Decided |
| [0039](0039-shared-memory-model-and-swap.md) | Shared memory model: a system reserve for the kernel and trusted processes, apps share the rest with no fixed per-app limit, strict commit with `mem_reserve`, pressure levels and a low-memory view (no silent kills), compressed RAM then per-boot-encrypted disk swap | Architecture | Decided, partly built, to review |
| [0040](0040-rhai-script-runner.md) | Rhai script runner: `rhai <file>` in the shell starts one `rhai-runner` process per script, which reads the file and closes its only capability before the script runs; fixed limits (operations, time, call depth, value sizes, 16 MiB heap); generated script API reference | Architecture | Decided, to review |
| [0041](0041-toolkit-overlays-lists-and-background-work.md) | Toolkit items that must exist before the 1.0 freeze: one overlay layer for menus, combo boxes, tooltips and dialogs (in-window first), `scroll` and a virtual `list` built on demand (`Element` gets a lifetime), `Task::perform` on a worker with `Task::batch` | Architecture | Decided, partly built, to review |
| [0042](0042-linux-personality-library-and-process.md) | The Linux personality is a library with a host interface, tested on ordinary Linux with real programs; two images per process, what programs are told | Architecture | Decided, to review |
| [0043](0043-themes-change-looks-never-trust.md) | A theme may change how Toren looks, but never what the user can trust: trusted surfaces take nothing from a theme, theme files are data and hostile until checked, import cannot activate, and two ways back (a 15-second preview and Reset appearance in the secure attention view) | Security policy | Decided |
| [0044](0044-virtual-machine-capability.md) | A virtual machine is a capability with one CPU and three calls; the kernel has only what is privileged or happens at every turn, and all devices live in an ordinary program | Architecture | Decided |
| [0046](0046-logs-for-crashes-the-system-and-the-hardware.md) | Logs: events that name the crashed program, an always-on system log from the kernel, drivers and services, and a hardware log that is on from the start until 1.0 is decided, and can be switched off; never typed text, program output or secrets; saved to a USB stick, later by a log service | Architecture, security policy | Decided, to review |
| [0047](0047-code-made-while-a-program-runs.md) | A Linux program may get new code while it runs: `mem_protect` turns its own pages into code with a `new-code` capability, never writable and executable at the same time on any CPU; native programs still cannot | Kernel interface, security policy | Decided, to review |
| [0048](0048-remembered-wifi-networks.md) | Toren remembers Wi-Fi networks if the user wants that: in a directory that only `vm-host` reaches, in an encrypted file if the disk is not encrypted (its key lies on the same disk, and the user is told), never without a password, and no call gives a password back | Architecture, security | Decided, to review |
| [0049](0049-faults-and-interruptions-to-the-linux-runtime.md) | A Linux program's faults and interruptions go to its runtime (`thread_upcall`); the kernel writes the registers out and never takes any back; without a handler a fault ends the process as before | Kernel interface, security policy | Decided, to review |
| [0050](0050-a-copy-of-a-process-shares-its-pages.md) | A Linux program can start a copy of its process (`process_clone`): pages are shared until one of them writes, both pay for them, and the memory for the copies is promised at the start; the copy gets only the capabilities that are listed | Kernel interface, architecture | Decided, to review |
| [0051](0051-a-service-for-what-linux-programs-share.md) | Each `linux` command starts one service that keeps what its programs share after `fork` (open files, pipes, locks, signals); what files contain and what only one program has does not go through it, and all programs end with it | Architecture | Decided, to review |
| [0052](0052-the-file-service-owns-shared-file-pages.md) | Files that Linux programs map and share: `tfs-server` owns the memory in parts of 64 KiB, uses it for every read and write of the file, and compares it with the file to save what programs stored; the kernel maps parts of memory objects | Architecture, kernel interface | Decided, to review |
| [0053](0053-tcp-and-udp-for-programs.md) | Programs reach the network through `net-service` with a capability that says internet, home network, listening or ping; a socket is a capability of its own; apps show internet use before they are installed and ask for the rest, Linux programs get internet only | Architecture, security | Decided, partly built, to review |
| [0054](0054-files-in-memory-belong-to-the-programs-service.md) | Files that are only memory (`memfd_create`, `/run`, `/dev/shm`) and shared memory without a file belong to the service of the `linux` command: never on the disk, counted there and not in the file service, in large pieces that programs map | Architecture | Decided, to review |
| [0055](0055-windows-of-linux-programs.md) | The service of a `linux` command is the window server of its programs and shows their windows as ordinary Toren windows, marked "Linux: ", as many as there is memory for (ADR-0074), which never take the focus; the programs get no capability for it | Architecture, security | Decided, to review |
| [0056](0056-the-clock-from-the-network.md) | The network sets the clock: only `net-service` has the capability for it, the kernel takes no time before its own release, a large change needs two answers, and it can be turned off | Kernel interface, privacy | Decided, to review |
| [0057](0057-time-zones-in-the-programs.md) | The kernel, files and logs have UTC, and each program shows the user's time zone: one setting with a name from the IANA database, whose rules are part of the programs; a PC clock with local time is a setting too | Architecture | Decided |
| [0058](0058-updates-without-erasing-the-disk.md) | Updates without erasing the disk: two system slots as partitions of their own, a new version starts on trial while the old one stays the usual one, both signatures before anything is written from the running system, TFS changes only through feature bits; first step is an update from the USB stick | Architecture, security policy | Decided |
| [0059](0059-tls-for-programs.md) | TLS 1.3 is a library in the program: rustls with RustCrypto, dalek and libcrux, hybrid post-quantum key exchange first, Mozilla's authorities; a reviewed library later | Architecture, security, dependencies | Partly decided |
| [0060](0060-programs-that-use-sse-and-aes.md) | Programs that gain from SSE and the processor's AES, first `tfs-server`, are built for Rust's ready-made musl target without the C library; never `linux-runtime` or the kernel | Build, performance, dependencies | Decided |
| [0061](0061-files-are-loaded-when-a-program-touches-them.md) | Long private mappings of files in Linux programs are loaded when the program touches them; `mem_map` can make pages that are already filled, also as code with `new-code` (changes ADR-0047 points 1 and 6) | Kernel interface, security policy, performance | Decided |
| [0062](0062-devices-reach-only-their-drivers-memory.md) | The IOMMU is turned on before the first driver: a device without a driver reaches nothing, one with a driver only its DMA buffers, and memory is reused only when the IOMMU has confirmed; interrupts are checked too; machines without one work as today and say so | Security policy, architecture | Decided, to review |
| [0063](0063-confining-chromiums-processes.md) | Chromium's sandbox on Toren: its own Linux calls (`clone` with namespaces, `chroot`) take capabilities away for good, the programs' service and `tfs-server` answer a confined process only for what it holds, later the kernel lets it give up system calls; no logins before that is tested | Security policy, architecture | Decided |
| [0064](0064-changing-system-files.md) | The user can change pictures, themes, fonts and translations of the system: the changed file lies beside the original, after unlocking with the password behind Ctrl+Alt+Del for 10 minutes; not the kernel, drivers or programs | Architecture, security policy | Decided, being built |
| [0065](0065-an-app-library-with-flathub.md) | An app library installs Linux programs from Flathub with a client of Toren's own: one signature covers everything, a package service alone writes to `/apps`, what an app asks for is a wish, and the library hides nothing: verified apps first, unverified ones in their own tab | Architecture, security policy | Decided, to review |
| [0066](0066-linux-programs-share-the-file-pages-that-they-read.md) | Linux programs of one command or app share the pages of files that they read: `tfs-server` keeps them in memory of ordinary programs, at most an eighth of it and 256 MiB, and whoever writes gets a copy; never between commands or apps | Kernel interface, security policy, performance | Decided |
| [0067](0067-lending-a-network-card-to-the-driver-vm.md) | A network card on PCI is lent to the driver VM: Linux gets its registers, the card only Linux's memory, `vm-host` imitates the configuration; reset before and after, nobody else in the group, refused without an IOMMU that checks DMA and interrupts | Security boundary, kernel interface | Decided |
| [0068](0068-protection-against-browser-fingerprints.md) | Every Toren machine shows web pages the same common values (processors, memory, CPU, fonts, screen, zone), not random fakes, so one user cannot be told from another; the library serves them in one place while Toren still uses the real hardware. Measured in QEMU: two Toren machines already look identical to a page, but a program still reads the real CPU model and memory from `/proc` | Security policy, privacy | Decided |
| [0069](0069-two-programs-share-memory-for-a-pipe.md) | Two Linux programs that talk much through a pipe get memory for it that both have, and wake each other; the service offers it, and takes it back at anything but reading and writing; never for confined processes | Architecture, performance, security policy | Decided |
| [0070](0070-apps-draw-their-own-header-the-system-is-gold.md) | Toren's apps draw title, tools and window buttons in one row of their own, and the compositor draws a bar in the same style for programs without one; only system dialogs have a gold frame, with the rest of the screen dark behind them; an app's permissions are opened beside the start button, never in the app's window | Architecture, security policy | Decided, being built |
| [0071](0071-graphics-sound-and-other-devices.md) | Graphics, sound and other devices are lent to Linux as network cards are, with one guest for each kind, fetched after the installation; the screen stays with Toren, so computers with two graphics units come first; programs reach the card through `virtio-gpu` with Venus; sound is first | Architecture, security boundary | Decided |
| [0072](0072-games-run-with-proton.md) | Windows programs that use Direct3D run with Proton and all others with Wine, chosen by the libraries that a program names and changeable by the user; both share the program's `C:`; Proton comes from Flathub when it is first needed, and starts without its own script, which would tell a foreign server | Architecture, privacy | Goal decided, construction proposed |
| [0073](0073-a-map-of-the-free-space-on-the-disk.md) | TFS stores a map of the free space, so that unlocking a disk no longer reads every node: each superblock lists what its transaction changed, the lists are gathered every 16th time, the trees always decide, and a check in the background compares the two; existing disks keep working | Architecture | Decided, map built after the first release |
| [0074](0074-the-memory-decides-how-many-windows.md) | There is no fixed number of open windows: the computer's memory decides. The pixels of programs' windows come from the memory for ordinary programs, which only the program that has the screen may use this way, and the desktop's own memory stays free for dialogs and the Ctrl+Alt+Del view | Architecture, security boundary | Decided in its goal, construction proposed |
| [0075](0075-the-threads-of-a-core.md) | The two threads of a core: web pages and virtual machines never share a core with anything else, and all other programs share freely; the user can choose one thread per core, all programs apart, or nothing apart | Security boundary, performance | Decided |
| [0076](0076-foreign-code-is-marked-by-toren.md) | Every Linux and Windows program is foreign, by Toren's own mark that no program can remove, and the kernel is protected against Spectre v2 from it; cores are shared as in 0075 | Security boundary, performance | Decided |
| [0077](0077-windows-of-x11-programs.md) | An app that needs X11, such as Steam for Windows in Wine, gets Xwayland and xwayland-satellite inside the app itself, so no X server is shared between apps and Toren's window server stays as it is; Wayland stays the first choice | Architecture, compatibility | Proposal |
| [0078](0078-disks-are-changed-from-the-desktop.md) | Disks are changed from the desktop of a running Toren: each plan is allowed behind Ctrl+Alt+Del with a code, the driver writes the partition table only for a key that is lent for one change, and what Toren runs from cannot be changed | Security boundary, architecture | Decided |
| [0079](0079-linux-programs-keep-what-they-were-told-about-files.md) | Linux programs keep what the file service said about names and files, for as long as a page of counts that only the service can write shows no change; opening and every use still go to the service, and an app sees nothing of files that it has not been told about | File protocol, security boundary, performance | Proposal |
| [0080](0080-threads-of-linux-programs-wait-for-services-on-their-own.md) | A thread of a Linux program that reads or writes a file, or receives or sends over the network, asks the service without the lock that all threads of the program share; its call is then made again and finds the answer | Proposal |
| [0081](0081-files-draws-the-desktop.md) | The icons on the desktop are the folder `Desktop` in the user's home, and Files draws them, in a window that only the compositor can make: below all others, without a frame, and the only one that the background shows through | Architecture, protocol | Proposal |
| [0082](0082-shortcuts-to-programs.md) | A shortcut is a file with a program's id and picture and no command; the desktop makes it and starts the program, Files only writes it, and "New shortcut" asks in the Apps menu | Architecture, security boundary, protocol | Proposal |
| [0083](0083-installers-put-shortcuts-on-the-desktop.md) | A shortcut that a Windows installer puts on the desktop of its `C:` is made anew on Toren's, once, by the compositor; the program never reaches the user's folder | Architecture, security boundary, protocol | Proposal |
| [0084](0084-one-clipboard-for-files.md) | What the user cuts or copies in a window of Files or on the desktop can be pasted in every other: the compositor keeps the path and hands it only to apps that have the home | Security boundary, protocol | Proposal |
| [0085](0085-long-messages-to-the-service-for-linux-programs.md) | A process of a Linux program has memory together with the service of its app for requests and answers that do not fit in a message; the service makes it for that process alone, so a confined one still speaks only with the service | Security boundary, performance | Proposal |
