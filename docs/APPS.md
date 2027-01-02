# Apps: what we build toward

- **Status:** Plan (not a decision). Items move into ADRs or the roadmap when their work starts.
- **Date:** 2026-12-18
- **Related:** [ROADMAP.md](ROADMAP.md), [COMPATIBILITY.md](COMPATIBILITY.md), [API.md](API.md),
  [ADR-0017](adr/0017-personalities-and-abi-preparations.md) (Linux personality),
  [ADR-0027](adr/0027-app-sandboxing-policy.md) (app boxes),
  [ADR-0029](adr/0029-app-facing-rust-api.md) (app API),
  [ADR-0031](adr/0031-desktop-shell-layout-glass-and-workspaces.md) (desktop),
  [ADR-0032](adr/0032-network-stack-and-browser-track.md) (network and browser)

This document lists the programs Toren OS should ship or offer, in priority order, and what
each one needs from the system first. It exists so that kernel and service work is aimed at
real programs, and so that nobody builds an app before the capability it needs exists.

Facts about outside projects were checked on 2026-12-18 and must be checked again when the
work starts.

## Rules for every app

1. **Every app runs in its own box** ([ADR-0027](adr/0027-app-sandboxing-policy.md)): a
   manifest, only the capabilities it was granted, files through the powerbox, network only
   with a network capability. System apps are no exception: Settings and the Disk manager get
   more capabilities, not ambient authority.
2. **Apps use the app API** ([ADR-0029](adr/0029-app-facing-rust-api.md)), never raw syscalls.
3. **All text through i18n** ([ADR-0006](adr/0006-i18n-and-events.md)): English default,
   Swedish locale. **All colours from the theme** ([THEMES.md](THEMES.md)).
4. **License:** our own apps are MIT/Apache-2.0 like the rest of the tree. No GPL code in our
   tree; GPL and AGPL programs are fine as separate programs (the app library, emulators).
   MPL-2.0 only as unmodified dependencies ([ADR-0008](adr/0008-license.md)).
5. **Games are our own originals:** our own rules text, art, sounds and names. Classic
   game mechanics (Klondike, tile matching, mine finding) are free to use; another product's
   look, art or name is not.

## Priority list

"App" is a separate program. "Desktop" means a part of the desktop shell (ADR-0031) or of
Settings rather than its own window.

| # | App | Kind | Needs first | Earliest |
|-|-|-|-|-|
| 1 | **Settings** (time and date, language and keyboard, theme and colours, system info, app permissions) | App | settings-server (ADR-0028, exists), `system-info` capability for apps, a way to set the clock, revocation UI (ADR-0027 item 5) | 0.5–0.7 |
| 2 | **Files** (file manager) | App | `toren-fs` client crate, powerbox (ADR-0027 item 2), snapshots view from TFS | 0.7 |
| 3 | **Text editor** (tabs, "Notepad") | App | toolkit text widget (cosmic-text is already used), powerbox, clipboard capability (ADR-0020) | 0.7 |
| 4 | **Usage** (live CPU, memory, per-program use) | Desktop + app | first version exists (`apps/usage`); disk, network and GPU counters later | 0.5–0.7 |
| 5 | **Lock screen** | Desktop, trusted | session lock in the compositor, SAK (ADR-0025), TFS lock classes | 0.6–0.7 |
| 6 | **Calculator** | App | toolkit only | 0.7 |
| 7 | **Device manager** | App | driver ABI (ADR-0026), `sys_info` PCI records (exist), USB device list, driver restart through the supervisor | 0.7 |
| 8 | **Disk manager** | App | partition layer outside the driver (DOS-180), foreign filesystems ([FOREIGN_FS.md](FOREIGN_FS.md)), TFS pools, volumes, quota | 0.6–0.7 |
| 9 | **Snapshots and backup** | App or part of Files | TFS snapshots (exist in the library), retention settings, a backup target (external disk first) | 0.7 |
| 10 | **Updater** | System service + view | signed updates, A/B (0.8, [BOOT.md](BOOT.md)) | 0.8 |
| 11 | **Image viewer** | App | image-decoder (exists for wallpaper), powerbox | 0.7 |
| 12 | **Screenshot** | Desktop | a screen-capture capability that is user-granted and visible (ADR-0019, ADR-0020) | 0.7 |
| 13 | **Archives** (zip, tar) | App or part of Files | permissive crates, powerbox | 0.7 |
| 14 | **Games:** solitaire, tile-matching (mahjong solitaire), mine finder | Apps | toolkit only | 0.7 |
| 15 | **App library** (Linux apps without typing commands) | App + service | Linux personality (ADR-0017), see [below](#app-library-for-linux-programs) | after 0.9 |
| 16 | **Network traffic analyzer** | App | `net-service` (ADR-0032), a flow-observation capability | after 0.9 |
| 17 | **Browser** | App | [ADR-0032](adr/0032-network-stack-and-browser-track.md) | after 0.9 + std |
| 18 | **Social and voice:** an open alternative (Fluxer first candidate) + a Discord web window | App / library app | see [below](#social-and-voice) | after the browser or the app library |
| 19 | **Emulators** | Library apps | app library, gamepad input, audio, JIT memory ([MEMORY.md](MEMORY.md)) | after 0.11 |
| 20 | **Creative and media apps** (Craft, video) | Library apps / ports | std target, GPU strategy | 1.x |

Why games are this high: a card game needs nothing but a surface, input and the theme. That
makes the three games good first test programs for the 0.7 toolkit API, before any app needs
a capability we do not have yet.

**What exists (2026-12-29):** Settings (1), Files (2, without snapshots), Performance (4), Calculator (6), Pictures (11), three games (14), the app library
(15), and two that were not in the list from the start: Event Viewer and Weather. Music plays WAV and MP3. Not begun: the text editor (3), the lock
screen (5), the device and disk managers (7, 8), snapshots and backup (9), a view for updates (10), screenshots (12), archives (13), and 16 to 20 as Toren's own.
The column "Earliest" is the plan of 2026-12-18.

**Where the first apps stand (John, 2026-12-20).** Echo Grid (mine finder), Halo Deal (solitaire) and
Ion Weave (brick breaker) exist. They are test apps for the toolkit, built only from the public docs;
their look is polished later. The next two docs-only test apps, a space shooter (own name and art) and
the text editor, wait until the pending toolkit changes have landed. The first version of Files exists
(2026-12-22).

## Per app

### Settings

Sections: **Time and date** (time zone, 24 h clock, set the clock), **Language and keyboard**
(exists as settings keys), **Appearance** (themes and glass, [THEMES.md](THEMES.md)),
**System info** (what `hwinfo` and `security` show today, including the security tier),
**App permissions** (every grant per app, revocable, ADR-0027 item 5; the list exists as a window
of the powerbox, from the Apps menu and the Settings app, [ADR-0065](adr/0065-an-app-library-with-flathub.md)), **Storage** (links to
the Disk manager).

**Drivers** (ADR-0071) is only there on a computer with a device whose driver is fetched: how far that is, why it does not go on, and whether Toren may fetch drivers.

The clock is set from the network ([ADR-0056](adr/0056-the-clock-from-the-network.md)). Gaps: the clock cannot be set by hand. The `system-info` capability is created only for the
shell and is not transferable (ABI.md syscall 42), so Settings needs a grant path (Usage has one: the grant `usage`).

Settings stays **one app with pages** (John, 2026-12-22): themes, system, localisation and the rest
are pages here, never an app each. One window must not mean that one process holds every right. The
app is a front end that asks a narrow service for each page. The Appearance page reads settings
through `settings-read`; importing a theme will go to a worker that can only save a new theme
([ADR-0043](adr/0043-themes-change-looks-never-trust.md)). A new page brings its own narrow right or
service, never the general `settings` endpoint. The pages Appearance, Display, Date and time, and Logs are in `apps/settings`:
Logs asks a log worker to turn the hardware log on or off and to save the logs on a USB stick, and
never sees what is in them ([ADR-0046](adr/0046-logs-for-crashes-the-system-and-the-hardware.md)).
Date and time asks the same worker to save the user's time zone ([ADR-0057](adr/0057-time-zones-in-the-programs.md)),
and Updates whether Toren looks for a newer version by itself ([ADR-0058](adr/0058-updates-without-erasing-the-disk.md)).

### Files

The everyday app after the terminal. Shows the user's own TFS volumes, the snapshots of a
folder ("previous versions") and foreign disks through the read-only `fsread` service.
It is the powerbox's natural home: when another app asks for a file, the picker is a trusted
surface of the system, not Files itself (ADR-0027).

The first version (`apps/files`, [ADR-0045](adr/0045-the-file-managers-access-to-the-home-folder.md))
shows the home folder, and under System the whole volume, to look at. Snapshots and foreign disks are not in it yet.

### Image viewer

The first version exists (2026-12-24): `apps/picture-viewer`, called Pictures in the menu. It shows one PNG or
JPEG file that the user picks in the system's dialog, as large as fits the window. The app has no network
and sees no other file, so the decoders run in the app itself. Limits: files up to 32 MiB, 24.5 megapixels
and 16,384 pixels a side. A double click in Files opens a picture here. Not yet: zoom, the next picture in the
folder, turning a photo as its camera says, and other formats.

### Music

The first version exists (2026-12-28): `apps/music-player`. It plays one WAV or MP3 file that the user picks in the system's
dialog or opens in Files, with a bar to go anywhere in it. Space pauses, the arrow keys go five seconds. The decoders run in the
app itself, which has no network and sees no other file. The volume is the system's, in the panel. Not yet: a list of songs or
the next file in the folder, names and pictures from the file, more than two channels, and other formats.

### Text editor

Tabs are the key requirement (John). Notepad++ is the model for features only: it is GPL-3.0
C++ for Windows, so no code is taken. Features in order: tabs, restore open tabs after a
restart, search and replace, line numbers, encodings (UTF-8 default), syntax highlighting
later (tree-sitter is MIT). Files only through the powerbox, so an editor bug cannot read
other files.

**Unsaved text survives (John, 2026-12-20).** Like Notepad on Windows, tabs that were never saved are
still there after the app or the computer restarts. Proposed place: the app's own data folder
([ADR-0038](adr/0038-filesystem-layout-and-volume-names.md)), not `/temp`, which is empty after every
boot.

### Usage

The first version is `apps/usage`, called Performance in the Apps menu: graphs of the processor, each
core, the memory and the number of threads during the last minute, and a table of the programs with
their processor time, memory, threads and running copies. A chosen program gets a line of its own in
the graphs. The app reads the totals of `sys_info` (ABI.md "System information") once a second and
shows the difference.

A per-process list is sensitive (ADR-0027 item 6), so it stays a system app: the grant `usage` is for
this app only, and answers four kinds of `sys_info`, not the logs, the capabilities or the hardware.

The kernel adds a tick of 10 ms to the thread that runs when the tick comes. One second is therefore
shown to about 1 % of a core, and a thread that always sleeps before the tick shows as 0. Memory counts
what a program shares with others in full for each of them. Programs that others start, from the terminal
for example, have no name in the kernel (DOS-273) and are shown with their number.

Missing: disk I/O and network counters, and the GPU (no GPU driver).

### Event Viewer

`apps/event-viewer`: what has happened since the computer started, in one list to scroll through or a part of it. The first
row of buttons chooses everything or only crashes and errors, the second whom it is about: system services, programs, the
kernel or the hardware. A chosen line is shown whole, and a crash with the fields that a bug report needs. New lines are
counted, and shown when the user asks, so that nothing moves while they read.

It has the grant `log-read`, for this app only ([ADR-0046](adr/0046-logs-for-crashes-the-system-and-the-hardware.md) section 6). Missing:
the logs of earlier starts, which needs the log service on the `logs` volume, and a search field.

### Device manager

Lists each device, its driver and its state: running, failed, quarantined, no driver. PCI
driver states already exist in `sys_info` kind 9. Needed: USB devices from the xHCI driver,
a "restart driver" action through the driver supervisor, and the security tier per device
(IOMMU or not, ADR-0026). Driver installation does not exist: drivers ship with the system.

### Disk manager

Shows disks, partitions, foreign filesystems and TFS pools. Read-only first, like
[FOREIGN_FS.md](FOREIGN_FS.md). Writing (format, resize, create a TFS pool) needs the partition
layer outside the driver (DOS-180, #317) and keeps the installer's rule: real hardware is never
changed without an explicit confirmation on a trusted surface. Disk health (SMART, NVMe health
log) later.

### Network traffic analyzer

Two levels. **Level 1** (the useful one): which program talks to which host, how much, and
whether it is allowed, with a button that revokes the grant. This uses the per-destination
network capabilities of ADR-0027 item 4 and shows "who phones home" without packet capture.
**Level 2**: packet capture for experts. Capture sees other programs' traffic (TLS hides the
content, not the metadata), so it needs its own capability, user-granted and visible like
screen capture. Wireshark (GPL-2.0) could later run as a separate program through the Linux
personality if `net-service` offers a pcap-style feed.

### Lock screen, screenshot, updater

The lock screen and screenshot are trusted parts of the desktop, not apps: a normal app must
never draw a fake lock screen (ADR-0025) or read pixels (ADR-0020). The updater is a system
service with a view; it is 0.8 work.

### tfs-recovery

Not a Toren app: the standalone tool for Linux, Windows and macOS already in the
[roadmap](ROADMAP.md) (release requirement for 0.6). Listed here so it is not forgotten when
apps are counted.

## App library for Linux programs

Goal (John): the user installs Linux programs with a click, never by typing commands.

| Source | What it is | Fit with Toren |
|-|-|-|
| **Flathub** (Flatpak) | 3,842 apps, 504 million downloads in 2026; x86_64 98% of downloads, aarch64 2% ([year in review](https://flathub.org/en/year-in-review/2026)). Apps carry a list of permissions; developer-verified apps are marked | **Best fit.** Already sandboxed by design: permissions map onto our manifest (ADR-0027 item 1), file access goes through portals that map onto our powerbox. Apps run on shared runtimes with a stable ABI, so we target a few runtimes, not every distribution |
| Snap (Snapcraft) | Canonical's format and store | Needs snapd and AppArmor; one company's store. No |
| AppImage | One file per app, no central repository, no sandbox | No update channel or permission model. No |
| Distribution repositories (Debian, Arch) | Very well maintained, huge | Every package assumes the whole distribution's file layout and init; no sandbox. Fallback inside the Linux VM only |
| Nix | Reproducible, huge | Same as above, plus a large store; no permission model |

**Recommendation:** an own app-library program that uses Flathub as its catalogue and download
source, installs each app into a Toren box and runs it through the Linux personality. We do not
run the `flatpak` program itself: Flatpak relies on bubblewrap and Linux namespaces for its
sandbox, and on Toren the box is the sandbox. Flatpak and OSTree are LGPL-2.1, so the client is
written from the format documentation, not copied. Flathub's terms for third-party clients and
mirrors are checked before release.

How it is built, and in which order: [ADR-0065](adr/0065-an-app-library-with-flathub.md). The part that reads and checks a
repository exists (`user/toren-flatpak`), and so does the shell command `apps`, which finds, installs, updates, starts and removes apps. Installed apps are in the Apps menu. The window for finding, installing, updating and removing them is `apps/library`; it asks the package service (`user/packages`), which has the internet and `/apps` and nothing else of the user's.

What this needs, in order:

1. The Linux personality (ADR-0017) far enough for desktop programs: threads, futex, `mmap`,
   files, sockets, time.
2. Runtime layout: the runtime mounted as `/usr`, the app as `/app`, a private home per app
   (ADR-0027 item 3). Where they lie on disk: [ADR-0038](adr/0038-filesystem-layout-and-volume-names.md)
   sections 4a and 5.
3. A Wayland bridge to our compositor, because Flatpak apps draw through Wayland or X11.
4. D-Bus and the desktop portals (file chooser, open URI, screenshot, notifications) backed by
   our powerbox and trusted surfaces.
5. Graphics: Mesa's software renderers (llvmpipe for OpenGL, lavapipe for Vulkan, MIT) until
   the GPU strategy is decided. Many apps will be slow but run.
6. Audio through the audio service (ADR-0018) behind a PipeWire/PulseAudio-compatible socket.

**Default permissions are narrower than Flathub's.** A Flathub app that asks for the whole home
folder gets only its own private folder and the powerbox until the user grants more (ADR-0027
item 8). Some apps will break; the fix is a narrower grant, never a wider default.

**Trust in Flathub, stated honestly** (checked 2026-12-18). Flathub builds most apps from a
public manifest on its own servers without network access, signs the builds, holds changes to
static permissions for human review, and marks developer-verified apps (over half of all apps
in [February 2025](https://docs.flathub.org/blog/app-safety-layered-approach-source-to-user)).
The known weak points ([GNOME developer, July 2025](https://blogs.gnome.org/mcatanzaro/2025/07/21/fedora-must-carefully-embrace-flathub/)):
many apps ask for broad static permissions that empty the sandbox; 994 of 3,438 apps then used
an end-of-life runtime; some apps repackage prebuilt binaries instead of building from source;
some maintainers are unresponsive; few volunteer reviewers (Flathub banned AI-generated
submissions in May 2026 partly because of review load). No confirmed malware incident on
Flathub was found in this check.

What our model solves and what it does not:

* **Solved by the box:** broad permissions. A Flathub app's permission list is only a request;
  the default grant is narrow (above), so a malicious or careless app reaches its own folder,
  the powerbox and its granted network hosts, not the user's data.
* **Not solved:** a vulnerable library inside an app or an end-of-life runtime still gets
  exploited inside the box, and a malicious app still misuses what the user grants it.
* **Library policy (John, 2026-12-18 and 2026-12-25):** nothing is hidden, Toren does not test or
  approve apps, and the user decides. The default view lists the **verified** apps. Unverified apps
  are in their own **"Unverified" tab** with a short warning about what that means, and install
  just as easily. Apps on an end-of-life runtime carry a warning in either tab, and an installed
  app whose runtime goes end-of-life is flagged in the library.

**Licenses in the library:** Flathub also hosts proprietary apps (Discord, Spotify and Google
Chrome are among its most downloaded). The library shows each app's license and offers a
"free software only" filter.

## Browser

Decided in [ADR-0032](adr/0032-network-stack-and-browser-track.md): stage 1 pure Rust (Blitz,
`vello_cpu`, Boa), stage 2 Servo, one content process per site, blocking in two layers
(Brave's `adblock-rust` in the browser).

Later alternatives, not replacing that track:

* **A Chromium-based browser through the Linux personality**, installed from the app library.
  It needs the GPU (or software rendering) and Chromium's own sandbox. How Toren
  enforces that is decided in [ADR-0063](adr/0063-confining-chromiums-processes.md), and built: Chromium has run with
  its sandbox in QEMU. Toren has no protection between two threads of a core yet
  ([#858](https://github.com/PsychoTed/Toren-OS/issues/858)). For sites that only work in Chromium.
* **The same browser in a Linux driver VM** (ADR-0022) when the personality is not far enough.
  Heavier, but works earlier.
* **Ladybird** to watch: an independent engine, BSD-2-Clause, C++ with parts moving to Rust
  since February 2026 ([Ladybird blog](https://ladybird.org/posts/adopting-rust/)). Permissive,
  but needs mlibc and a C++ toolchain like Servo.

Porting Chromium itself stays rejected (ADR-0032 "Not chosen").

## Social and voice

The linked projects (checked 2026-12-18):

| Project | What | License | Language | Client on Toren |
|-|-|-|-|-|
| [Stoat](https://github.com/stoatchat/stoatchat) (formerly Revolt) | Server backend; web and desktop clients are separate repos | AGPL-3.0 | Rust (server), TypeScript (web) | web client in the browser |
| [Fluxer](https://github.com/fluxerapp/fluxer) | Client + server, voice, self-hostable | AGPL-3.0 (art CC BY-SA 4.0) | Rust + TypeScript | web client or Linux client |
| [Haven](https://github.com/ancsemi/Haven) | Self-hosted server + browser/Electron client, P2P voice, E2E DMs | AGPL-3.0 | JavaScript (Node.js) | web client |
| Matrix (Element) | Federated, end-to-end encrypted protocol | clients AGPL/GPL; `matrix-rust-sdk` Apache-2.0 | Rust SDK | **a native client is possible** |
| Mumble | Low-latency voice | BSD-3-Clause | C++ | Linux client from the library |

All of the Discord-style projects are servers with web or Electron clients. On Toren they run
as web apps in the browser (needs stage 2 for heavy JavaScript and WebRTC for voice) or as
Linux clients from the app library. AGPL is fine for a separate program.

Which one Toren ships beside Discord is in [Our own open alternative](#our-own-open-alternative-beside-discord-john-2026-12-18) below.

### Discord

Facts checked 2026-12-18:

* Discord's rebuilt client "Phoenix" is Rust with GPUI (the Zed editor's UI framework) on the
  desktop. Early access for Nitro subscribers started on 2026-12-10 on Windows, macOS, Linux,
  iOS and Android; no date for everyone
  ([TechPowerUp](https://www.techpowerup.com/355742/discords-rebuilt-rust-client-enters-nitro-early-access-on-desktop-and-mobile)).
  It is closed source and gives no API to embed it.
* Discord's terms (effective 2026-12-15) forbid "unauthorized software designed to modify the
  services", reverse engineering, and modifying or making derivative works of its software
  ([terms](https://discord.com/tos)). The public API is for bots, not for user clients.

Toren never modifies, injects into or reimplements Discord's software. There is no official
API for a user client to embed (the public API is for bots), so the "wrapper" is a **Discord
window that loads Discord's own web app, unmodified**: a site-specific browser window with its
own box, network grant only for Discord's hosts, and microphone and camera only on a user grant.
Their code runs as Discord ships it; our system only decides what it may touch.

Paths, in order:

1. **Discord web window** as above. Needs browser stage 2 (or a Chromium-based browser) for
   Discord's JavaScript, and WebRTC for voice.
2. **The official Linux client from the app library** through the Linux personality. The
   current client is Electron; Phoenix on Linux draws with GPUI, which needs Vulkan, so it waits
   for the GPU strategy or runs slowly on lavapipe.

### Our own open alternative beside Discord (John, 2026-12-18)

John wants an open-source Discord alternative shipped beside the Discord window, because more
people want a private alternative and an open client lets the system add its protections
(per-app box, network grant per server, microphone and screen sharing only on a visible grant).

* **Fluxer** is the first candidate (closest to Discord: servers, text, voice, self-hostable,
  most active of the three). Its client and server are AGPL-3.0, so its client runs as a
  separate program (web client in the browser first, Linux client from the library), never
  copied into our tree. A native Toren client written by us against Fluxer's API would be our
  own MIT/Apache code; whether its API is documented and stable enough is checked when the work
  starts.
* **Matrix** stays the alternative to compare against: federated and end-to-end encrypted by
  default, with a permissive Rust SDK, so a native client is the least license and maintenance
  work.

Decided when the work starts, after the browser exists: which one ships by default, and whether
the first version is a web window or a native client.

## Creative and media apps

**Craft** ([storytold](https://github.com/storytold/)): the Craft apps (photocraft, filmcraft,
vectorcraft and others) are Rust, MIT/Apache-2.0, with an egui UI on a wgpu GPU compositor;
photocraft also has a CPU compositor as reference. Supported platforms include Linux and
FreeBSD.

On "run them through an API to avoid maintenance": **do not fork them.** The low-maintenance
path is to build upstream unmodified for the Toren `std` target (ADR-0029) with Toren backends
for windowing and input, and send any needed changes upstream. Until then their Linux builds can
run through the app library. The blocker is the GPU: wgpu needs Vulkan or similar, so this waits
for the GPU strategy unless their CPU path becomes a runtime option.

**[RustTube](https://github.com/amitskr/RustTube)** (MIT, Rust): a YouTube client using GPUI and
libmpv, talking to YouTube's internal Innertube API with yt-dlp as fallback. It is a fork with
very few users, needs a GPU (GPUI), and depends on an unofficial YouTube API that breaks when
YouTube changes. Not something to bundle; at most an app-library item. A video player (with
libmpv as a separate library program, or a Rust decoder) is the more useful native app.

## Emulators

Already planned in [COMPATIBILITY.md](COMPATIBILITY.md): open-source emulators in boxes,
associated with file types, given only the ROM file, display, audio and controller. Additions:

* Most well-known emulators are GPL (RetroArch GPL-3.0, Dolphin GPL-2.0+), some MPL-2.0 (mGBA):
  fine as separate programs, never in our tree. The app library is the first delivery path.
* Toren ships **no ROMs and no firmware/BIOS files**; the user supplies their own.
* Needs: USB gamepads (HID), audio with low latency (ADR-0018), and JIT memory under W^X
  (double mapping, [MEMORY.md](MEMORY.md)) for the fast ones.

## Added to John's list

Programs not on the original list that a usable system needs: **Files**, **image viewer**,
**archives**, **screenshot**, **lock screen**, **updater**, **snapshots and backup**,
**tfs-recovery** (exists as a plan), **app permissions** (in Settings), and later a
**video and music player**, **PDF viewer**, **notifications** (desktop service), **printing**
(late; IPP over the network avoids printer drivers), **password and key manager** (fits the
key hierarchy, [CRYPTO.md](CRYPTO.md)), **accessibility** (screen magnifier and reader, high
contrast theme) and an **on-screen keyboard** for the Surface without its cover.

## Open questions

* Which of the 0.7 apps ship in the image, and which come from an own (non-Linux) app channel?
* Does the app library need its own signing on top of Flathub's (CRYPTO.md, 0.8)?
* Is a native Matrix client worth building before browser stage 2?
* Which Flathub runtimes (Freedesktop, GNOME, KDE) are targeted first?
