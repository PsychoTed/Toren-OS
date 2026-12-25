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

What a **web page** can read is not the same as what a **Linux program** can read. A page gets only
what the browser's JavaScript exposes; a program can open `/proc` and read far more. The two are kept
apart below.

#### A. What a web page sees (measured)

Chromium for Testing 159 ran a probe page (written locally, no outside site) the same way in three
places: on ordinary Linux, and on Toren in QEMU with two different machines — one `-cpu max` with four
cores and 4 GB, one `-cpu Skylake-Client` with two cores and 2 GB. Canvas and audio were taken four
times each to show any flakiness. Measured values:

| What the page reads | Ordinary Linux (Chrome 159) | Toren A (max, 4 cores, 4 GB) | Toren B (Skylake, 2 cores, 2 GB) |
|---|---|---|---|
| `userAgent` | `…HeadlessChrome/159…` | same | same |
| `hardwareConcurrency` | 4 | **1** | **1** |
| `deviceMemory` | 16 | (hidden) | (hidden) |
| `languages` | `en-US,en` | same | same |
| `screen` | 800×600 | 800×600 | 800×600 |
| colour depth, dpr | 24, 1 | same | same |
| time zone, locale | UTC, `en-US` | same | same |
| WebGL renderer | none | none | none |
| fonts found | Arial, DejaVu Sans, Liberation Sans, Times New Roman, Courier New, Helvetica | **Liberation Sans only** | **Liberation Sans only** |
| canvas hash (×4) | `2baeb979dd6c5e63` (all four) | `447baddb72768539` (all four) | `447baddb72768539` (all four) |
| audio hash | `248.31665853` | `248.31665949` | `248.31665949` |

What this shows:

- **Two Toren machines are identical to a page.** Config A and config B agree on every value, including
  the canvas and audio hashes, although their CPU, core count and memory all differ. So in this test a
  page cannot tell two Toren machines apart.
- **Core count is already fixed, not leaked.** Toren's library reports one processor to every program
  (`cpus: 1`, `user/linux-runtime/src/target/mod.rs:231`), so `hardwareConcurrency` is 1 on both
  machines regardless of the real count. That is uniform, but it is a lie that pretends to be
  single-core, and it costs a page its parallelism.
- **Canvas and audio are stable** — four reads give the same hash each time, so there is no per-read
  flakiness to hide behind — but they **differ from ordinary Linux** (`447…` vs `2bae…`, `…949` vs
  `…853`). The canvas differs largely because of the fonts; the audio differs in its last digits.
- **Toren ships almost no fonts** (only Liberation Sans here), so Toren machines match each other but
  stand out from an ordinary Linux box with the usual set — the "equal on Toren but rare elsewhere"
  problem.

Caveats, so the numbers are not over-read:

1. **QEMU TCG does floating-point in software, the same whatever `-cpu` says.** So the canvas and audio
   hashes being equal across configs A and B does *not* prove they would be equal on two different real
   processors; on hardware they may still differ. This is the main thing the real-site run below must check.
2. **`deviceMemory` is hidden only because the probe was served over plain HTTP** (`http://10.0.2.2`),
   which is not a secure context; the ordinary-Linux run saw it over `127.0.0.1`, which is. Over HTTPS
   on real hardware a page *would* read `deviceMemory`, and it reflects the real memory, so it would
   differ between machines. It is a real leak, not hidden.
3. **Screen is the headless default (800×600).** On a real panel it is the real resolution and scale,
   which differ between machines.
4. **WebGL is "none" because the browser ran headless with `--disable-gpu`.** With Toren's own compositor
   it may expose the SwiftShader renderer string; that still needs a run inside the desktop.

#### B. What a Linux program reads from `/proc` (from the source)

A program (not a page) can read more, straight from the library's `/proc`:

| File | What it returns today | Same on every Toren machine? |
|---|---|---|
| `/proc/cpuinfo` model name, flags | **the real host CPU**, from `cpuid` — `linux/src/system_files.rs:641` | **No — leaks the exact processor** |
| `/proc/cpuinfo` processor count | fixed at 1 (`config.cpus`) — `system_files.rs:447` | Yes (fixed) |
| `/proc/meminfo` `MemTotal`, `sysinfo(2)` | **the real memory** — `system_files.rs:456`, `layout.rs:156` | **No — leaks memory** |
| `uname` | `Linux`, `5.15.0-toren`, `x86_64` (fixed) — `calls.rs:468`, `target/mod.rs:235` | Yes (fixed) |

So the processor model and the memory leak to a program today; a page does not reach these directly,
but the memory reaches it through `deviceMemory` over HTTPS, and the processor can reach it indirectly
through canvas/audio timing and rounding.

## Decision (proposed)

1. **One common profile, the same on every Toren machine (the Tor Browser approach), not a random
   fake per machine or per site (the Brave approach).** A random value makes each machine unique
   again; a shared value hides each machine in the crowd. See "Alternatives" for the trade-off and
   for where a little randomness still helps.

2. **The common values are served by the library, in one place**, so that native Toren programs and
   Linux programs give the same answer and no single call is forgotten. Proposed values, chosen to be
   common *outside* Toren as well, not merely equal on Toren (point 2 of the roadmap):
   - **Processors:** a fixed small count in `/proc/cpuinfo`, `/proc/stat` and `_SC_NPROCESSORS_*`.
     Today it is fixed at 1, which is uniform but unusual and takes parallelism away; proposed instead is
     4, which is common, does not stand out, and lets a page split work. The count must agree with the
     model name below, or the pair gives itself away.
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

- **The QEMU measurement above is done** (section A). Three things it could not settle, which the next
  runs must:
  - **Real hardware, two different real processors**, to see whether the canvas and audio hashes move
    with the CPU (QEMU's software floating-point hid that here).
  - **A secure origin (HTTPS) and the real panel**, so that `deviceMemory` and `screen` are read as a
    live site would read them.
  - **Inside Toren's own compositor**, not headless, so that the WebGL renderer string is measured.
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
