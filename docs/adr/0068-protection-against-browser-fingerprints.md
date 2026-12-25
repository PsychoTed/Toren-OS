# ADR-0068: Protection against browser fingerprints

- **Status:** Proposal
- **Type:** Security policy, privacy
- **Supplements:** [ADR-0032](0032-network-stack-and-browser-track.md) (section 4), [ADR-0063](0063-confining-chromiums-processes.md)
- **Date:** 2026-12-25

## Context

A web page recognises a computer not by one value but by many small ones together: the number of
processors, the amount of memory, the fonts, the screen, the time zone, the language, the name of
the graphics card, the exact browser build, and the small differences in how the machine draws a
picture or mixes a sound. A page reads them, puts them together into one number, and knows the same
visitor again on the next site, without a cookie. Trackers that sell this do it across the whole web.

The goal for Toren, in the owner's words: if fifteen thousand Toren computers all leave the same
fingerprint, the fingerprint stops telling one user from another, and the trade in it gets a lot
harder. The intent is **the same common values on every Toren machine**, not a random fake per
machine. A random fake makes each machine unique again, which is the opposite of what we want, and a
value that does not fit the others (a rare mix, or a speed the machine cannot really do) is itself a
mark.

This ADR is a proposal only. Nothing is built until it is decided. The measurement below is the
baseline it is weighed against.

### What Chromium on Toren tells a page today

A Linux program reads most of these values from Toren's library ([ADR-0017](0017-personalities-and-abi-preparations.md)),
so the library is where Toren can make them the same. The baseline is read from the library's own
answers (file and line), not guessed:

| Value a page sees | Where Chromium reads it | What Toren returns today | Same on every Toren machine? |
|---|---|---|---|
| `navigator.userAgent`, platform | Chromium's own build string + the OS token | `Chrome/<build>` + `X11; Linux x86_64` | **Yes** (for one Chromium build) |
| `uname` (sysname, release, machine) | `uname(2)` | `Linux`, `5.15.0-toren`, `x86_64` (fixed) — `linux/src/calls.rs:468`, `user/linux-runtime/src/target/mod.rs:235` | **Yes** (fixed strings) |
| CPU model, family, stepping, flags | `/proc/cpuinfo` | **The real host CPU**, straight from `cpuid` — `linux/src/system_files.rs:641` (`describe_processor`) | **No — leaks the exact processor** |
| `navigator.hardwareConcurrency`, CPU count | `/proc/cpuinfo`, `sysconf(_SC_NPROCESSORS_ONLN)` | The machine's real core count (`config.cpus`) — `linux/src/system_files.rs:447` | **No — leaks core count** |
| `navigator.deviceMemory`, total RAM | `/proc/meminfo` `MemTotal`, `sysinfo(2)` | The machine's real memory — `linux/src/system_files.rs:456`, `linux/src/layout.rs:156` | **No — leaks memory (rounded by Chromium to a power of two)** |
| Fonts (measured by text width, and a font list) | fontconfig, reading the font files | Whatever fonts the disk image ships | **Yes, if every image ships the same set** |
| Screen size, scale, colour depth | Wayland output | The window/output size | Depends on the display |
| Time zone, language | `/etc/localtime`, `LANG` | `C.UTF-8`, no `zoneinfo` unless shipped (so UTC) | **Yes** (until we ship zones and let the user pick) |
| WebGL vendor/renderer | the GL driver | Chromium runs with `--disable-gpu`, so SwiftShader (software) | **Yes** (software renderer, same string everywhere) |
| Canvas / AudioContext / WebGL pixel hashes | Chromium's own drawing and mixing | Deterministic from the software renderer and the CPU | Mostly yes, but tied to the CPU and build |

So three of the high-entropy values **leak the real machine today**: the processor (model name and
flag list), the core count, and the memory. The rest are already uniform or depend on choices we
control (fonts, zone). This matches the owner's list of what to make common (cores, memory, fonts,
screen, zone, language, graphics-card name).

What this baseline does **not** yet include is the exact JavaScript-visible canvas, audio and WebGL
hashes from a running Chromium. Reading those out of Chromium inside QEMU is a separate measurement;
it is listed under "Before this is decided". The system-value surface above — the part the owner
named — is established from the library source.

## Decision (proposed)

1. **One common profile, the same on every Toren machine (the Tor Browser approach), not a random
   fake per machine or per site (the Brave approach).** A random value makes each machine unique
   again; a shared value hides each machine in the crowd. See "Alternatives" for the trade-off and
   for where a little randomness still helps.

2. **The common values are served by the library, in one place**, so that native Toren programs and
   Linux programs give the same answer and no single call is forgotten. Proposed values, chosen to be
   common *outside* Toren as well, not merely equal on Toren (point 2 of the roadmap):
   - **Processors:** a fixed small count (proposed: 4) in `/proc/cpuinfo`, `/proc/stat` and
     `_SC_NPROCESSORS_*`. Four is common and does not stand out, and most pages that branch on core
     count do no harm with it.
   - **CPU model and flags:** one common model name and a flag set that a four-core machine of that
     model really has, rather than the host's `cpuid`. The name and flags must agree with each other
     and with the count, or the lie shows.
   - **Memory:** a fixed `MemTotal` that rounds to a common `deviceMemory` (proposed: 8 GB, which
     Chromium caps and reports as 8).
   - **Fonts:** one fixed font set shipped in every image, and the same metrics, so font-probing and
     text-measuring give the same answer everywhere.
   - **Screen, scale, colour depth:** a common size and scale reported to pages, independent of the
     real panel (the real size is still used to lay the window out).
   - **Time zone, language:** a common default (UTC, `en-US`) until the user chooses; a user's real
     choice is a mark, so changing it should warn.
   - **Graphics card:** keep the software-renderer string (already uniform); do not invent a GPU name,
     which would have to match driver behaviour it cannot.

3. **The real values stay inside Toren.** The scheduler still uses every core; the memory manager
   still uses all the RAM. Only what a *page* (through a Linux program) is told is made common. A
   native Toren program that needs the truth (a benchmark, the system monitor) asks the kernel
   directly, not `/proc`.

## What this protects against, and what not

- **Protects:** passive fingerprinting that joins the processor, core count, memory, fonts, screen
  and zone into one identifier. With the profile common, these stop separating one Toren user from
  another.
- **Does not cover** (same boundary as the roadmap row and ADR-0032): the **IP address** (that is the
  network's business, and a VPN or Tor's), **cookies and logins** (the user's own), and **how
  Chromium itself draws, computes and talks to servers** — the TLS handshake order, HTTP/2 settings,
  and the fine canvas/audio differences that come from Chromium's code and the CPU, not from Toren.
  A uniform build of Chromium helps here but Toren cannot make these the same from outside.
- **A rare mix is still a mark.** Toren has few users; a value that is equal on Toren but rare on the
  wider web (an odd font, a strange zone) marks the small group of Toren users. Every chosen value
  must be common on the web, and measured against a site that compares with real recent visitors.
- **Honesty of the pretence.** If the common profile says four cores but the machine answers a timing
  test like a sixteen-core machine, the profile is seen through. Values the user cannot feel (model
  name, memory size) are safe to fix; values tied to real speed (core count under a parallel workload)
  are harder and may have to stay closer to the truth. This is point 3 of the roadmap.

## What the user loses (point 4 of the roadmap)

- The right **time zone** and **language** by default, until they choose (and choosing is itself a
  small mark).
- On a many-core machine, pages that split work by `hardwareConcurrency` would use four, not all the
  cores. This is the sharpest trade-off; an option to raise it for trusted sites, or to pick a profile
  that matches the machine's class, may be needed.
- A page that genuinely wants the screen size for layout gets the common one, which can be wrong.

## Alternatives

- **Random fakes per machine or per site (Brave).** Small random differences ("farbling") in canvas,
  audio and a few values, different for each site and session, so no two reads join up. It defeats
  *joining* reads across sites, but each machine is still unique within a session, and it does not give
  the owner's "fifteen thousand identical machines". Brave does this because it is one browser among
  many on ordinary operating systems; Toren controls the whole machine and can make the stable values
  truly common, which Brave cannot. A little farbling on the canvas/audio hashes **on top of** the
  common profile is worth keeping as an option, for the values Toren cannot make identical.
- **A common profile per hardware class** (so the core count and memory are not a flat lie on a big
  machine) instead of one profile for all. Fewer buckets than real hardware, more honest timing, but
  each bucket is a smaller crowd. An open question below.
- **Do nothing in Toren, rely on the browser.** Leaves the processor, cores and memory leaking today,
  and makes every Toren machine distinguishable. Rejected: the point of controlling the whole OS is
  that the library can make these common, which a browser alone cannot.

## Before this is decided

- **Measure the JavaScript-visible fingerprint of Chromium on Toren in QEMU** — the canvas, audio and
  WebGL hashes and the full `navigator`/`screen` set — to confirm the surface above and catch anything
  the system-value reading misses. Method: serve a probe page over Toren's TCP (the `drafts/chromium-qemu`
  net tooling), read the values back through Chromium's remote-debugging pipe. This is the step that
  needs a running browser; the system values are already read from the library.
- **Measure before and after on EFF's [Cover Your Tracks](https://coveryourtracks.eff.org/about) and
  amiunique**, which compare a visit with their own recent visitors, on real hardware (the owner's
  machines), since those sites need the network.

## Open questions

1. One profile for all, or a few profiles by hardware class? (The crowd-size against honest-timing
   trade-off.)
2. How far to push the core count on a big machine before timing gives it away, and whether to let a
   trusted site see more.
3. Whether to add Brave-style farbling to the canvas/audio hashes on top of the common profile.
4. Which exact common values (CPU model, flag set, memory, font set, screen) are both common on the
   web today and self-consistent — to be fixed from the measurements above, not chosen now.
5. How a user changes zone/language/screen for real use without the change becoming a mark.
