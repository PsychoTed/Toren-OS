# ADR-0065: An app library that installs Linux programs from Flathub

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Architecture, security policy
- **Supplements:** [ADR-0027](0027-app-sandboxing-policy.md), [ADR-0038](0038-filesystem-layout-and-volume-names.md) (sections 4 and 4a), [ADR-0053](0053-tcp-and-udp-for-programs.md), [ADR-0063](0063-confining-chromiums-processes.md) (step 4)
- **Date:** 2026-12-25

## Context

Ordinary Linux programs run on Toren ([COMPATIBILITY.md](../COMPATIBILITY.md)), but only from test images that somebody put
together by hand. The goal is a window where the user finds a program, installs it with a click, starts it from the Apps menu and removes it again.

[APPS.md](../APPS.md#app-library-for-linux-programs) recommends Flathub as the source and says why the others do not fit. The owner has decided what the library
shows (2026-12-18 and 2026-12-25): all of it, apps of verified makers first, the others apart with a warning. This ADR says how it is built.

How a Flatpak repository works, as far as it matters here:

| File | What it is | Why it can be trusted |
|---|---|---|
| `summary.idx` | Names the lists of apps by SHA-256 | Signed with the repository's OpenPGP key |
| `summaries/<checksum>.gz` | A list for one processor: each app's newest commit, its size and what it asks for. `verified-x86_64` has the verified apps only | Its checksum |
| The commit | Names the top folder by SHA-256 | Its checksum |
| Folders and files | Each named by its SHA-256 | Its checksum |
| Deltas | All objects of a commit in a few files | Not at all: each object is checked |

So one signature covers everything, and it does not matter which server or cache a file came from.

## Decision

1. **Flathub is the source, and Toren has its own client.** Neither Flatpak nor OSTree is part of Toren (both LGPL, and both expect Linux around them). The client is
   written from their documentation, from the MIT-licensed crate `ostrya` and from what the tools write.
2. **Three parts, each with only what it needs:**

   | Part | Has | Does not have |
   |---|---|---|
   | The window (`apps/library`) | A window and the right to ask the package service. Only this app gets that right | Network, files |
   | The package service | The network (`connect`), and `/apps`, which nobody else can write to ([ADR-0038](0038-filesystem-layout-and-volume-names.md)) | The user's files, a window |
   | The installed app | What point 5 gives it | `/apps` other than its own files and its runtime, and those only to read |

3. **What is checked, and when.** `user/toren-flatpak` does it:
   - The signature of the index, with Flathub's key, which is part of Toren. A new key at Flathub needs a new Toren.
   - Every object against its checksum before it becomes part of an app. An app is collected in `/apps/.new` and moved to its place only when all of it is there and saved. What came of an attempt that failed or was cut off stays there for three days at most, and the next one goes on from it (`user/toren-packages/src/kept.rs`). It goes at once if the user stops the fetching, or if the space is needed.
   - That a commit says it is the app that was asked for.
   - That the index is not older than the last one, by the time in its signature, and that an app is never replaced by an older version. Otherwise somebody
     between Toren and Flathub could hand out an old version with a known hole.
   - Names in folders: none may lead out of the app's folder. Rights that a file would give a program (`setuid`) are dropped.
4. **The catalogue is fetched whole, and searched on the machine.** Flathub sees the machine's address and which app is installed, as with any download, but not what somebody searches for or looks at.
5. **What an app asks for is a wish** (ADR-0027 item 8). It gets its own files, its runtime, a folder of its own for its data, and a window. The library shows what else it asked for:

   | Asks for | Gets |
   |---|---|
   | The internet, sound | Yes, until the user says no ([below](#what-an-app-may-do)). It is shown before the installation (ADR-0053) |
   | Other devices at home | Only when the user says so |
   | The user's files | No. Later the file dialog ([ADR-0037](0037-powerbox-file-open-and-save.md)) |
   | X11, devices, the system's D-Bus | No, and the library says that the app may not work |

6. **Nothing is hidden, and the user decides.** Everything in Flathub's list for the processor can be found and installed. The library follows Flathub's own split, and Toren does not test or approve apps:
   - Verified apps are the first page. Unverified ones have a tab of their own with a short warning there, and install just as easily.
   - The words say what the mark means: "The publisher is confirmed" and "The publisher is not confirmed". Flathub confirms that the developer owns the app's name;
     it reviews all apps in the same way, and neither mark is a promise that an app is safe. What protects the user is point 5.
   - An app that nobody looks after any more, or whose runtime is out of date, says so on its page in either tab.
   - If an app is known to work or to fail on Toren, its page may say so. That is information, never a filter or a condition.
7. **Linux and native apps in one place.** The window and the service know apps by kind and id (`linux/org.gnome.Calculator`). Apps made for Toren can come later, from another source and with another
   signature, without a new window.
8. **Where things lie:** `/apps/linux/<id>/<version>/`, as decided in ADR-0038. Shared runtimes in `/apps/runtimes/<id>/<branch>/<version>/`, which was an open question there. A runtime gets a new folder at an update too, because apps that run may still use the old one. Until the file service has more than one
   volume these are ordinary folders, and "previous version" waits for volumes.

## Steps, one small pull request each

1. `user/toren-flatpak`: reads and checks a repository. **Built,** tested against a repository that Flatpak's own tools made.
2. **Try real apps first,** before anything is built on top of them. **Done by hand,** see [below](#what-real-apps-showed).
3. The package service, with the shell command `apps`: find, install, list, remove. **Built** (`user/toren-packages`, `user/packages`): a program that runs for one command and has only the internet and `/apps`. The file service lets one program at a time have
   that folder. Not yet as point 2 says: the shell, which starts it, can still write to `/apps` itself, as to all folders of the user's.
4. Linux programs with a root made of several folders: the runtime as `/usr`, the app as `/app`, both only to read, and the app's own data. Together with step 4 of ADR-0063, which needs the same for Chromium.
   What an app expects there besides its files is made at the start: a user in `/etc/passwd`, a `machine-id`, and the variables that point into `/app`. **Built:** `apps run <app>`
   ([COMPATIBILITY.md](../COMPATIBILITY.md) says what an app sees). The variables are the same for all runtimes; those that an app asks for itself are not read yet.
5. A session bus for each app. KMines ends at once without one, and other KDE apps may too. Done: `linux/bus`, a bus of Toren's own
   (see "Alternatives").
6. Installed apps in the Apps menu, with their own icon, started without a terminal. **Built:** among Toren's own programs, in the
   groups of [ADR-0036](0036-app-manifests-and-the-apps-menu.md) section 4. A worker beside the desktop starts them ([ABI.md](../ABI.md), "Installed apps"). Name and icon are a stranger's: the name is cleaned and
   says "(Linux)" or "(Windows)" if one of Toren's own has it too, and the icon is decoded in a process that gets nothing but the file. An app that already runs gets its window brought forward.
7. The window: the list, search, what an app asks for, install with progress, remove. **Built so far:** names, summaries and descriptions, and the search in them (`apps find`). Flathub has them in one signed file for
   all apps, 12 MB to fetch and 54 MB of XML when it is unpacked. It is read while it comes, and what Toren shows is kept: 4 MB, in English, German, French and Swedish. Of 759 of the 4,231 apps that file says nothing (2026-12-25), and all but a few of those are no longer maintained;
   they are found by their id. The package service itself: a program that the desktop starts when the window opens for the first time. It has the internet, a way to `/apps` that reaches nothing else of the user's, and the
   endpoint `packages`, which an app can call only with the grant of that name. It does one thing at a time, and goes on when the window closes. A thread of its own fetches
   the next pack of an app while the last one is written, with at most 16 MB in memory.
   The window (`apps/library`): apps with a confirmed publisher and the others in a tab each, with a short warning over the others, and the installed ones in a third. None is left out: one that cannot be installed or that nobody
   maintains says so. Search and categories run in the window, so Flathub does not see what somebody looks for. The page of an app says who publishes it, what it asks for and whether Toren gives it that, and how much is
   fetched, with what it runs on counted only if it is not there. All apps' pictures are fetched, for the same
   reason: the first time in the delta of the catalogue (39 MB in three files instead of 3,400, of which 12 MB are kept), then only those that are new. Whatever the user asks for goes first. The window decodes them.
8. Updates: **done.** An app has a newer version when the commit in Flathub's list is not the installed one, and so has a runtime. The installed apps say so, and "Update", "Update all" and the command `apps update` install
   the newer versions like new apps, checked the same way. Nothing is updated unless the user asks. An app that runs keeps the version it started with, also when it is removed: the old folder moves to `/apps/.old` and is
   deleted when no program has it open, at the latest when the package service starts next time. Tried in QEMU: Calculator went on computing and opened its menus after it was removed.
9. Files that the user picks, with Toren's own dialog ([ADR-0037](0037-powerbox-file-open-and-save.md)). An app asks for them on its bus, at the desktop portal's file chooser. The rules are those for Toren's own apps: the pick is the
   consent, the app cannot open the dialog without a click or key in its window, it gets what was picked and never sees where that lies, and it loses it when it ends.
   - **The bus: done** (`linux/bus`, `portal`). It takes "open", "open a folder" and "save", and nothing else of the portal. GTK 4 and GTK 3 on an ordinary Linux machine open and save through it, with `GDK_DEBUG=portals` and
     `GTK_USE_PORTAL=1`, so the app needs no sign that it runs in Flatpak. Qt has a setting for it too, not tried.
   - **The file service: done** (`tfs-server/src/picked.rs`). A picked file appears in the app's own tree as `/picked/<number>/<name>`, in folders that are not on the disk, so that a Linux program can read, write and map it like its own. What the user
     said last about a file decides whether it can be written. A process that locked itself in ([ADR-0063](0063-confining-chromiums-processes.md)) gets a door to the file, which it cannot pass on. The other way, a copy in the app's folder, was left out: a long film would be copied to be
     looked at, and what was changed would have to find its way back.
   - **The app: done** (`linux-runtime`, `picks.rs`). The service that an app's programs share passes the bus's question on to the desktop, over the window with the focus, and answers with the path. A question for a whole folder is
     answered with "failed": a folder leads to every file in it, now and later. Many programs save by writing a second file beside the first and renaming it over that. This is refused here, and those that then write into the file
     itself can save (GLib does). A program that insists on the second file cannot save outside its own folder yet. What is written into the file itself is lost in part if the program or the computer stops in the middle.
   - **The desktop: done.** The windows of apps that were started from the Apps menu may ask for a file to open and for a place to save to, nothing else, and the dialog names the app. A file that was opened
     can be saved to directly (decided 2026-12-26): the dialog says that the app will be able to change it, and has a box for "read only", off by default. The pictures in `/system/assets` are not on the disk and cannot be given to a Linux app. The app keeps the files until its first
     program has ended, since it can go on saving after its last window has closed. One that was started with `apps run` in a terminal cannot ask yet.
   - **Showing a folder: done** (2026-12-29). An app may ask the desktop to show its own folder in Downloads (GUI operation 57, `ShowFolder`), under the same rule of a click or key just before, and
     one press gives one window. The launcher told the app's service the folder's name before any of its programs ran, and that name is all that goes to the desktop, which can only start Files, below
     Downloads. The app does not get to see what Files shows, and Files asks for the home as always.
   - **Opening a file that the app fetched: done** (2027-01-02). As when the user opens it in Files ([ADR-0045](0045-the-file-managers-access-to-the-home-folder.md) sections 7 and 8), under the same rule of a click or key just
     before, once for each. The compositor puts the path below Downloads itself and takes only a file in a folder there, nothing hidden. A program for Windows starts only after the powerbox's question, every time; the
     file's name decides that, not the app. Any other program is not started. The app that asks gets nothing and hears nothing of what came of it. The compositor does not know which folder is the app's own, so a hostile app could have
     the file of another one opened after a click. The program for that file gets it then, not the app.
   - **Windows programs: done** (`user/wine-dialogs`). Wine has no way yet to ask the portal, and its programs cannot open the bus's socket. So our own `comdlg32.dll` stands before Wine's in each program's `C:`,
     written from Microsoft's documentation, and a small Linux program beside it asks the portal. Wine itself stays as Flathub has it. See [COMPATIBILITY.md](../COMPATIBILITY.md), "From Files".
10. **Pictures that apps load: done.** GTK's programs hand each picture to a helper (glycin), so that a faulty or hostile picture meets only a program that can do nothing. They start it through `bwrap`, which builds a tree of files for it with
    Linux's mount namespaces. Toren has none, but it has a stronger lock ([ADR-0063](0063-confining-chromiums-processes.md)): `chroot` to an empty folder leaves a program only what it has open or in memory. So Toren's Linux layer does the work of `/usr/bin/bwrap` itself
    (`linux/src/bubblewrap.rs`): the helper starts in place of `bwrap`, its loader puts the libraries in memory, and before its first own instruction it is locked in, without files, network or names of other programs. If the lock fails, the helper ends, and never runs without it.
    Only what glycin asks for is understood. Whoever asks for more, such as a network or files to write to, finds no `bwrap` of Toren's. **What is lost:** the helper cannot open fonts, so letters inside SVG pictures are drawn as boxes.
    Flatpak's own way, to ask its portal to start the helper, was left out: programs take it only when they see that they run in Flatpak, and then they expect all its portals.

11. **The system's language: done.** Flathub keeps translations in extensions of their own (`<id>.Locale`), with a folder for each language. The library fetches the files of the chosen language only, one by one, and checks them like
    all others: 5 MB for GNOME's runtime in Swedish, instead of 390 MB for every language. Flathub sees which language that is, and the library says so. The files go where the app's own links to them lead (`share/runtime/locale/<language>`). An installed app without the chosen
    language counts as having a newer version, so nothing is fetched unless the user asks. The app is started with `LANG` for the language only if its runtime has it, and in English otherwise.

12. **What else an app has apart from itself: done.** Some apps name further packages that always belong to them, each with the folder that it looks in, such as Wine's for .NET programs
    (`[Extension …]` with a `directory`). They are fetched with the app into that folder, and `extensions/<id>/<version>/` beside the app's files says which version is there. A missing or older one counts as a newer version of the app.
    Not fetched: what the app says that only some users want, what only some computers need, and libraries that the app has to be told to look for (`add-ld-path`).
13. **Wine comes with Toren** (decided, the owner 2026-12-27), so that Windows programs run on a new installation without anything to fetch first. It is Flathub's package, unchanged, with the parts for .NET (Mono) and for web pages in programs (Gecko): building Wine is not
    Toren's work, and the app library can update it. The installer puts it into `/apps` from a file on the ISO that holds what Flathub sent, with the package service's own code and checks
    ([INSTALLER.md](../INSTALLER.md), "Apps that come with Toren"). It is an app like any other and no part of the system in its slots, which stay small, and so do their updates.
14. **What was chosen when Toren was installed is fetched by itself: done** (asked for by the owner, 2026-12-30). The installer writes an empty file per app in `/apps/.wanted`, named by the app's id. The package service, which therefore starts with the desktop and not
    with the library's window, installs them as if the user had pressed the button, one at a time. While there is no network it waits longer each time, at most 10 minutes, and says nothing. An app leaves the list when it is there, when the user stops it, and when Flathub does
    not have it. So Toren asks Flathub for its list without a window open only until what was chosen is there.

    *Changed 2027-01-01*, after the owner's first installation with programs chosen: they were on their way, and nothing said so. The library was empty until they had come, and "Stop" gave one up for good. Now the list comes first, then the programs, Proton last. What the user
    asks for goes before them. The Apps menu has them from the start, with "(being fetched)" after the name, and the last page of the installer tells about it. Without a network it tries every 15 seconds, and only a server that does not answer makes the pause longer.
    The library's "Installed" has them too, with why one did not come yet. If the service cannot read what was chosen, it says so there and tries again every 2
    seconds; before, it forgot them until the next start.

### What an app may do

John, 2026-12-29: the user decides what each app may do. On the desktop the padlock with the app's name (ADR-0070) opens the Permissions page of an installed app, as it does for Toren's own
([ADR-0037](0037-powerbox-file-open-and-save.md) section 5). It has a switch for each of these that the app asks for in its `metadata`:

| Right | The app asks for it with | At first | Off means |
|---|---|---|---|
| The internet | `shared=network` | On | No connection, no datagram, no names |
| Other devices on the home network | `shared=network` | The user is asked when the app first tries | The same for private addresses |
| Sound | `sockets=pulseaudio` | On | The app plays, and nobody hears it |
| All of the user's files | `filesystems=home` or `host` | Off | The app sees only what the user picks for it, and its own folder in Downloads |
| The graphics card, on computers that can lend one | `devices=dri` or `all`, and Proton | Toren decides: on for Proton | The processor draws |

- **A change takes effect at once,** also in an app that runs. `net-service` ends the connections that the app may no longer have, and lets it make new ones when it may again. No app has to start again.
- **The question about the home network.** An app that is refused there without a word looks broken: Firefox only said that it could not reach the server (John, 2026-12-29). So the first time that an app tries to connect to a private address, a window of
  the powerbox asks, over the app's own window. The connection waits for the answer meanwhile, for a minute at most, so with a yes the page loads without another try. The answer is kept, and nobody is asked again: the switch on the page is there for a
  change of mind. A window that is closed without an answer leaves it as it was, and the question comes back the next time that the app is started. Enter and the space bar do not answer, as the user may be typing in the app. Nobody is asked about an app whose
  internet the user has switched off, about broadcast and multicast, which do not work for programs, or about an app that was started in a terminal, which is refused at once.
- **What was not asked for cannot be switched on.** Such an app has no capability for it, and the page does not show it.
- **The choices are in a file `rights` beside the app's data,** `/user/apps/linux/<id>/rights`, or `/user/apps/windows/<program>/rights` for a Windows program, which has a page of its own and what Wine asks for. It holds a number in base 16, of one or two digits, with the
  switches that are not as at first and what the user has answered about the home network and the card, so an app that asks for more after an update gets that as if it were new. The app gets only the folders beside the file and cannot reach it. A file that makes no sense means that the app may do nothing.
  `apps remove` leaves it, as it does the app's data.
- **Who does what.** The page is the powerbox's, so no app can draw or press it. The powerbox tells the compositor, the compositor the worker that starts the apps, and that one saves the choice and tells `net-service` and
  `sound-service`, which know the app by the badge of its capability. An app that was started in a terminal follows within a second.
  `net-service` knows that an app has tried to reach the home network, and holds its connections (`ASK`). The worker looks every second (`TRIED`) and tells the compositor, which has the powerbox ask, once for each start of the app.
- **The list of all apps** opens from the Settings group of the Apps menu, and shows what each app may do. One can go by app, and change everything about one of them, or by right, and see and change who has it.
  It is a window of the powerbox and not a page in the Settings app: whoever draws the switches can press them, and Settings is an app like the others.
- The page App permissions of the Settings app opens the same window (`ShowRights`, op 58 of the windows' protocol). Only that app may, after a key or a button press, and it neither sees the list nor hears what the user changes.
- **Toren's own apps** have the same switches for what they ask for in their manifest: Weather for the internet, Music for sound. The kernel starts these apps and gives them their capabilities, so it tells the desktop the badges, and the
  worker tells the services. An app whose internet is off is started without it, so nothing goes out before the services have been told. The choice is in `/user/apps/<app>/rights`.
  A service that has crashed and is started again does not know the choices. The kernel tells it how many apps there were before, and it gives those nothing until the user changes something for them or opens them again. Installed programs lose their capability with the service.
- **Who draws** is a choice of three and not a switch: Automatic, the graphics card or the processor ([ADR-0071](0071-graphics-sound-and-other-devices.md) section 5). It counts from the app's next start, and the page says what draws then.
  The app needs a driver for it, which several share as they do a runtime. The app library fetches that as an update of the app, and until it is there the processor draws. The shell tells the package service with a file for the
  app in `/apps/draw`, which is all that it may write in `/apps`.
- **All of the user's files.** The app finds the home as `/user`, with links to its Documents, Music, Pictures, Videos and Desktop where programs look for those, and a Windows program as the drive `U:`. The settings, what
  other apps keep, the trash and saved passwords are not there, and no app can put anything in their place. An app gets this folder at every start, closed or open, and the file service refuses every request while it is closed. So the
  switch counts at once in a program that runs, also for a file that it has open. Files that programs have mapped into their memory are taken from them, and a program that goes on using one is ended by that.
  With the right an app can change and delete everything in the home; one that asks only to read (`:ro`) cannot. Every Windows program has the switch, since they do not say what they want.
  An app that asks for a few folders only, such as `xdg-music`, has no switch: it would get more than it asks for.
- **Not built:** single folders such as Music as a right of their own. With only the home network an app reaches addresses, not names.
  A program that is started from Files without being installed has no network and no page. Toren has no camera and no microphone, and the page says so.

### What real apps showed

2026-12-25, with Flathub's own server. The signature, both lists and everything fetched were right at the first try, with the code of step 1: 4,397 apps for x86-64, 2,626 of them verified. Three runtimes and six apps were
unpacked. The runtimes take 225 to 372 MB to fetch and have up to 57,000 files and folders, the apps up to 3 MB.

The apps ran on Toren in QEMU, unchanged, with the files that they and their runtime open, at `/app` and `/usr` of `/linux`. They were started from the terminal by a script that sets the variables. On a real computer none was tried.

| App | Runtime | On Toren |
|---|---|---|
| GNOME Calculator | GNOME 51 | Runs, and computes what is typed |
| GNOME Text Editor, GNOME Clocks | GNOME 51 | The window opens. Nothing more was tried |
| KCalc | KDE 6.11 | The window opens |
| KMines | KDE 6.11 | The window opens, but only with a session bus (`dbus-daemon` from the GNOME runtime, added by hand) and a user in `/etc/passwd` |
| Mousepad | freedesktop 26.08 | The window opens, since step 10. Before that it ended, because it found no `bwrap` to start the helper for its pictures with |

The same day `apps install org.gnome.Calculator` on Toren in QEMU fetched, checked and installed the app and the whole GNOME runtime (373 MB), from a copy of Flathub's files on the
test machine, because QEMU had no way out to the internet. It took about 17 minutes, in an emulated processor; a real computer has not been measured. With step 4,
`apps run org.gnome.Calculator` started that installation, and its window opened, with nothing added by hand.
With step 5 the same goes for KMines and KCalc, in QEMU, with the whole KDE runtime. Their files had been put on the disk by the test computer.
With step 6 both start from the Apps menu, and run at the same time.

## Alternatives considered

- **Ubuntu's or Debian's packages.** The programs that have been tried on Toren come from there. But every package expects the whole system's file layout, runs scripts as root when it is
  installed, and says nothing about what the program needs access to.
- **Our own collection of packed apps.** We would choose what works, and would have to build, sign and update each one for every security fix. Too much for a small team, and a small closed collection is one that few would want.
- **`dbus-daemon` as the session bus.** Not every runtime has it (KDE's does not), so it would come with Toren, and it is under the GPL or the AFL. A bus
  for one app needs neither its rules nor its services. What is left is small, and `dbus-daemon` is what its tests compare it with.
- **Run the `flatpak` program itself.** Needs Linux namespaces, D-Bus and a helper with root's rights.
- **Flathub's website API for the catalogue.** Not signed, and it would see every search.
- **The window first, with a few apps in the image.** Something to look at sooner, but it would prove nothing that is hard.

## Consequences and accepted drawbacks

- An app needs its runtime, which is large. The library shows the size and refuses when there is no room. Apps with the same runtime share it.
- Only deltas from nothing are read, so an update fetches the whole app again, and a new runtime too (225 to 372 MB).
- Until the next time the package service cleans up, the files of an old version that ran take room on the disk.
- Toren trusts Flathub's builds and reviews for what is in an app. What a bad app can reach is limited by point 5, not by a signature. The weak points are listed in APPS.md.
- The signature is RSA, which a large quantum computer could forge. That is Flathub's choice, and TLS with Toren's hybrid key exchange (ADR-0059) does not replace it.
- **Before a release,** Flathub has to be asked: their [terms](https://flathub.org/terms-and-conditions) forbid copying the service without written permission, and do not mention clients other than their own.
  Their name and logo are not used as if they were behind Toren's library. The library says that the apps come from Flathub, that Toren is not a part of Flathub or approved by it, and where the terms are.
  The same goes for an ISO with Wine on it, which also has to bring the source of what it carries ([THIRD_PARTY_NOTICES.md](../../THIRD_PARTY_NOTICES.md)).

- Flathub's key in Toren ends on 2027-06-14. From then on nothing can be installed until Toren gets the next one with an update. What is installed stays.

## To check

- Whether every app and runtime has a delta from nothing. All nine that were fetched have one.
- How long a start takes on a real computer, and with a runtime that lies on the disk as a whole.

## Sources

Read 2026-12-25: [Flatpak's list format](https://www.foleosoft.com/firmware/aramis/sh/tmp/flatpak-1.18.0.2/doc/flatpak-summaries.txt) (a copy of the documentation in its release), [OSTree's repository](https://ostreedev.github.io/ostree/repo/),
[`ostrya`](https://docs.rs/crate/ostrya/0.2.8) (MIT, written without reading OSTree's source), [verification](https://docs.flathub.org/docs/for-users/verification) and [review](https://docs.flathub.org/blog/app-safety-layered-approach-source-to-user) at Flathub, [Flathub's terms](https://flathub.org/terms-and-conditions).
OpenPGP: RFC 9580.
