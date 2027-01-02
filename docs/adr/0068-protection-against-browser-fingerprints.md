# ADR-0068: Protection against browser fingerprints

- **Status:** Decided (John, 2026-12-26)
- **Type:** Security policy, privacy
- **Supplements:** [ADR-0032](0032-network-stack-and-browser-track.md) (section 4), [ADR-0063](0063-confining-chromiums-processes.md)
- **Date:** 2026-12-25
- **Changed:** 2026-12-31 (John): the common values are for apps that show web pages. Games and other programs get the computer's own.
  See "Who gets the common values" below.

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
| `deviceMemory` (secure origin) | 16 | **4** (with 4 GB) | **2** (with 2 GB) |
| `languages` | `en-US,en` | same | same |
| `screen` | 800×600 | 800×600 | 800×600 |
| colour depth, dpr | 24, 1 | same | same |
| time zone, locale | UTC, `en-US` | same | same |
| WebGL renderer | none | none | none |
| fonts found | Arial, DejaVu Sans, Liberation Sans, Times New Roman, Courier New, Helvetica | **Liberation Sans only** | **Liberation Sans only** |
| canvas hash (×4) | `2baeb979dd6c5e63` (all four) | `447baddb72768539` (all four) | `447baddb72768539` (all four) |
| audio hash | `248.31665853` | `248.31665949` | `248.31665949` |

What this shows:

- **Two Toren machines agree on every value a plain page reads** — same canvas and audio hashes,
  although their CPU, cores and memory all differ. **The one exception is memory:** `deviceMemory` is
  not read over a plain-HTTP origin, but served over a secure origin (here with Chromium's
  `--unsafely-treat-insecure-origin-as-secure` flag) it reads **4 on the 4 GB machine and 2 on the
  2 GB machine**. So `deviceMemory` leaks the real memory to any HTTPS site, and it is the one
  page-visible value that already tells two Toren machines apart.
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
2. **Screen is the headless default (800×600).** On a real panel it is the real resolution and scale,
   which differ between machines — a known per-machine value, not measured here.
3. **WebGL is "none" because the browser ran headless with `--disable-gpu`.** With Toren's own compositor
   it may expose the SwiftShader renderer string; since the renderer is software, it is expected to be
   the same on every Toren machine, but that still wants a run inside the desktop to confirm.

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

#### C. Does telling the page more processors help its speed?

The count reported to the program (`cpus`) does **not** change how Toren runs the program's threads:
the kernel already spreads a process's threads across every core, and `cpus` only changes what the
program is *told* (`sched_getaffinity`, `/proc/cpuinfo`, `/proc/stat`), as confirmed by the thread that
owns the runtime. So with the count at 1, Chromium's threads still run in parallel; it simply makes
fewer workers. Raising the count makes it start more.

That is not free. Each Linux process has a single lock in the runtime, taken on every system call and
every page fault. Pure JavaScript and raster work scale with more threads; system-call-heavy work does
not, and more worker threads can make that lock queue *longer*. The runtime thread measured, in QEMU
without KVM on four CPUs, that 18.5 s of the browser main thread's first 47 s was spent queueing for
that lock (held mostly by `fdatasync`, `open`, `stat`, `epoll_wait` and page faults). So raising the
reported count may speed parallel JavaScript while slowing page start — the two must be weighed apart.

A direct in-QEMU worker benchmark of this was attempted but did not finish reliably: under TCG, Chromium
start plus the worker load plus that lock contention ran past a practical timeout. The numbers above are
the runtime owner's measurement. This is the one claim in this ADR not confirmed by a run of my own, and
it is a timing claim, not a privacy one.

## Decision (proposed)

1. **One common profile, the same on every Toren machine (the Tor Browser approach), not a random
   fake per machine or per site (the Brave approach).** A random value makes each machine unique
   again; a shared value hides each machine in the crowd. See "Alternatives" for the trade-off and
   for where a little randomness still helps.

2. **The common values are served by the library, in one place**, so that native Toren programs and
   Linux programs give the same answer and no single call is forgotten. Proposed values, chosen to be
   common *outside* Toren as well, not merely equal on Toren (point 2 of the roadmap):
   - **Processors:** today fixed at 1, which is uniform but unusual and makes the page start fewer
     workers. Two ways to raise it, and they pull against each other:
     - **`min(real count, 4)`** never claims more cores than the machine has, so its timing is honest.
       But it shows a two-core machine (such as the owner's HP) `2` and a four-core machine `4`, which
       **splits Toren into a two-core crowd and a four-core crowd** — against the whole point of one
       profile for everyone.
     - **A flat `4`** shows every Toren machine the same number, so the crowd stays whole. The cost falls
       on a two-core machine: a page that starts four workers gets four threads time-sharing two real
       cores (the kernel still runs them), so it loses a little to oversubscription, and a page that
       *times* parallel work could notice it scales like two cores while claiming four — a rare, minor
       tell, since few sites run such a test and `4` is a common, unremarkable value.
     - **Recommendation: the flat `4`.** The goal is that Toren machines are indistinguishable from each
       other; dividing them by core count to buy honest timing trades the main prize for a small one.
       The residual (a parallel-timing test spotting a two-core machine) goes under "honesty of the
       pretence" below, to revisit only if a real site is found to use it. The reported count must agree
       with the model name below, or the pair gives itself away.
   - **CPU model and flags:** one common model name and a flag set that a four-core machine of that
     model really has, rather than the host's `cpuid`. The name and flags must agree with each other
     and with the count, or the lie shows.
   - **Memory (decided, John 2026-12-26):** a **cap** on `MemTotal` (and so on `deviceMemory`), not one
     flat value for every machine. A machine shows its **real** size up to the cap and the **cap** above
     it, so all machines at or above the cap look alike, while a smaller machine is *not* told it has
     memory it lacks. The flat value was rejected for that reason: telling a 2 or 4 GiB machine it has 8
     would let a page over-commit (a large `ArrayBuffer`, or 10–20 tabs) and crash, since free and
     available stay real. The cap is **8 GiB**. This rests on a QEMU measurement at 10 GiB — with the cap
     at 8, all 18 open tabs stayed alive, memory use and process count matched the real-size run, and the
     JS heap limit was already at its ceiling (~3.5 GiB) at 8 GiB — and on 8 GiB being a large, common
     `deviceMemory` bucket. It has **not** been measured on real hardware with more than 8 GiB of memory:
     the test NUC reports ~7 GiB, below the cap, so the cap changes nothing there. The limit is a single
     value, easy to change if a later measurement on a larger-memory machine shows a cost. Free and
     available memory stay real but never exceed the reported total.
   - **Scope and its cost:** the cap is applied to every app — anything launched with more than one
     folder, which includes any app that can show web pages (a mail client, a help viewer, an Electron
     app), not only a dedicated browser, so a list of "browsers" that would miss some is avoided — while
     an ordinary `linux` command keeps its real size. Because the cap only ever lowers the reported total,
     it can starve no program. Its one cost: a memory-hungry app (Blender, a large Java program) on a
     machine with more than 8 GiB may size itself for 8 GiB and use less than it could. A per-app manifest
     field to lift the cap can be added if a program needs it; it is not built in advance.
   - **Fonts:** one fixed font set shipped in every image, and the same metrics, so font-probing and
     text-measuring give the same answer everywhere.
   - **Screen, scale, colour depth:** a common size and scale reported to pages, independent of the
     real panel (the real size is still used to lay the window out).
   - **Time zone, language:** a common default (UTC, `en-US`) until the user chooses; a user's real
     choice is a mark, so changing it should warn. (Since 2027-01-02 apps get the zone that the user has chosen, as the language before. Settings do not warn yet.)
   - **Graphics card:** keep the software-renderer string (already uniform); do not invent a GPU name,
     which would have to match driver behaviour it cannot.

   - **Who gets the common values (decided, John 2026-12-31; replaces the scope above):** an app that shows web pages: told of four
     processors, flat, and of at most 8 GiB. That is every app whose desktop entry has the category `WebBrowser`, `Email` or `Network`
     (a game with `Network` excepted), or says that it opens `http`, `https` or HTML (an editor in `Development` excepted), and every app
     without a desktop entry or categories, since nothing is known of it. All others, and Windows programs, are told of the computer's own
     processors and memory: a game that is told of one processor uses one. An app that shows pages without saying so, such as a game with
     an advertisement in it, shows them the computer's own values. That is the price.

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
- **A large allocation can still probe the real memory.** The fixed `MemTotal` covers only what a page
  reads directly (`deviceMemory`, `/proc/meminfo`). It does not change how much memory the runtime will
  actually give: one mapping larger than the real memory is refused with `ENOMEM`
  (`is_made_later`, `memory.rs`). So a page that allocates, say, a 3 GB `ArrayBuffer` could fail on a
  2 GB machine and succeed on a larger one, telling the two apart even though both report the same
  `deviceMemory`. We keep free and available memory honest on purpose — a program must be able to see
  that it is out of memory — so this cannot be closed by lying further without promising memory that is
  not there. It is a narrow, active probe (a page must try a specific large size), not the passive read
  that the fixed total closes. To be confirmed when the size is measured at `-m 2G`.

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

- **The QEMU measurement (section A) is done, including `deviceMemory` over a secure origin.** Two
  things it could not settle:
  - **Screen, scale and the WebGL renderer string** want a run inside Toren's own desktop (a window,
    not headless). Both are expected to be the real panel size and the software renderer; this only
    confirms them.
  - **Canvas and audio on two different real processors.** QEMU does floating-point in software
    regardless of `-cpu`, so the two configs here could not show whether a real CPU leaks through those
    hashes. This is the one open privacy question, and it needs hardware. A short test for the owner,
    no sign-ins, USB only: on each of two machines with different processors, open the local probe page
    (`drafts/chromium-sandbox/fingerprint-measure/probe.html`, served from `http://127.0.0.1`), and
    read back its `canvas` and `audio` values. If they differ between the two machines, the CPU leaks
    through the browser's own drawing and must be addressed; if they match, it does not.
- **Measure before and after on EFF's [Cover Your Tracks](https://coveryourtracks.eff.org/about) and
  amiunique**, which compare a visit with their own recent visitors, on real hardware (the owner's
  machines), since those sites need the network.

## Open questions

1. One profile for all, or a few profiles by hardware class? (The crowd-size against honest-timing
   trade-off.)
2. The flat `4` is recommended for the core count (above); the open part is only whether a real site is
   ever found to time parallel work finely enough to spot a two-core machine behind it, and whether to
   let a trusted site see the true count.
3. Whether to add Brave-style farbling to the canvas/audio hashes on top of the common profile.
4. Which exact common values (CPU model, flag set, memory, font set, screen) are both common on the
   web today and self-consistent — to be fixed from the measurements above, not chosen now.
5. How a user changes zone/language/screen for real use without the change becoming a mark.
