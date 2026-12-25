# ADR-0065: An app library that installs Linux programs from Flathub

- **Status:** Proposal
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
   - Every object against its checksum before anything is written under `/apps`. An app is visible only when all of it is there.
   - That a commit says it is the app that was asked for.
   - That the index is not older than the last one, by the time in its signature, and that an app is never replaced by an older version. Otherwise somebody
     between Toren and Flathub could hand out an old version with a known hole.
   - Names in folders: none may lead out of the app's folder. Rights that a file would give a program (`setuid`) are dropped.
4. **The catalogue is fetched whole, and searched on the machine.** Flathub sees the machine's address and which app is installed, as with any download, but not what somebody searches for or looks at.
5. **What an app asks for is a wish** (ADR-0027 item 8). It gets its own files, its runtime, a folder of its own for its data, and a window. The library shows what else it asked for:

   | Asks for | Gets |
   |---|---|
   | The internet | Yes, and it is shown before the installation (ADR-0053) |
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
8. **Where things lie:** `/apps/linux/<id>/<version>/`, as decided in ADR-0038. Shared runtimes in `/apps/runtimes/<id>/<branch>/`, which was an open question there. Until the file service has more than one
   volume these are ordinary folders, and "previous version" waits for volumes.

## Steps, one small pull request each

1. `user/toren-flatpak`: reads and checks a repository. **Built,** tested against a repository that Flatpak's own tools made.
2. **Try real apps on a Linux machine first.** Fetch some from Flathub with step 1 and run them through the Linux library's test host. This shows early whether the runtimes work, before anything is built on
   top of them.
3. The package service, with a shell command: install, list, remove. Needs downloads that go to the disk as they come, and several files over one connection. `toren-web` has neither.
4. Linux programs with a root made of several folders: the runtime as `/usr`, the app as `/app`, both only to read, and the app's own data. Together with step 4 of ADR-0063, which needs the same for Chromium.
5. Installed apps in the Apps menu, with their own icon, started without a terminal.
6. The window: the list, search, what an app asks for, install with progress, remove.
7. Updates. Then what more apps need: a session bus, and portals to Toren's own dialogs.

## Alternatives considered

- **Ubuntu's or Debian's packages.** The programs that have been tried on Toren come from there. But every package expects the whole system's file layout, runs scripts as root when it is
  installed, and says nothing about what the program needs access to.
- **Our own collection of packed apps.** We would choose what works, and would have to build, sign and update each one for every security fix. Too much for a small team, and a small closed collection is one that few would want.
- **Run the `flatpak` program itself.** Needs Linux namespaces, D-Bus and a helper with root's rights.
- **Flathub's website API for the catalogue.** Not signed, and it would see every search.
- **The window first, with a few apps in the image.** Something to look at sooner, but it would prove nothing that is hard.

## Consequences and accepted drawbacks

- An app needs its runtime, which is large. The library shows the size and refuses when there is no room. Apps with the same runtime share it.
- Only deltas from nothing are read at first, so an update fetches the whole app again.
- Toren trusts Flathub's builds and reviews for what is in an app. What a bad app can reach is limited by point 5, not by a signature. The weak points are listed in APPS.md.
- The signature is RSA, which a large quantum computer could forge. That is Flathub's choice, and TLS with Toren's hybrid key exchange (ADR-0059) does not replace it.
- **Before a release,** Flathub has to be asked: their [terms](https://flathub.org/terms-and-conditions) forbid copying the service without written permission, and do not mention clients other than their own.
  Their name and logo are not used as if they were behind Toren's library.

## To check

- Flathub's own files. This was built without access to their server, so their key, the sizes and whether every app and runtime has a delta from nothing are not confirmed.

## Sources

Read 2026-12-25: [Flatpak's list format](https://www.foleosoft.com/firmware/aramis/sh/tmp/flatpak-1.18.0.2/doc/flatpak-summaries.txt) (a copy of the documentation in its release), [OSTree's repository](https://ostreedev.github.io/ostree/repo/),
[`ostrya`](https://docs.rs/crate/ostrya/0.2.8) (MIT, written without reading OSTree's source), [verification](https://docs.flathub.org/docs/for-users/verification) and [review](https://docs.flathub.org/blog/app-safety-layered-approach-source-to-user) at Flathub, [Flathub's terms](https://flathub.org/terms-and-conditions).
OpenPGP: RFC 9580.
