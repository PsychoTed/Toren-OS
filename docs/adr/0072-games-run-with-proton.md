# ADR-0072: Windows games run with Proton, all other Windows programs with Wine

- **Status:** Decided in its goal (John, 2026-12-28). How it is built is a proposal until the first game starts from Files.
- **Type:** Architecture, privacy
- **Date:** 2026-12-28
- **Builds on:** ADR-0038 (each Windows program has a `C:` of its own), ADR-0045 section 8 (start from Files), ADR-0065 (Flathub),
  ADR-0071 (graphics cards)

## Decision

1. A program that uses Direct3D is run by **Proton** (GE-Proton, as Flathub has it). Every other one is run by Wine, as today. (*2026-12-31:* one that is run by Wine and draws with Direct3D or OpenGL after all draws too, with the CPU: Wine has Mesa as well.)
2. Toren chooses by itself. The user can change it for each program, and that choice stays.
3. Proton is fetched from Flathub the first time it is needed, after Toren has said how large it is. It is built so that it can come with
   the installer later, as Wine does. That waits for the licences (below).

## How Toren knows

By the libraries that the program's file names (`user/shell/src/windows_graphics.rs`): `d3d8` to `d3d12`, or `dxgi`. Many games do not name them
themselves but through a library beside them, so those that the program names and that are in its own folder are looked
into as well. Nothing in the files is run or trusted for this.

Games made with Unity name Direct3D nowhere, not even in `UnityPlayer.dll`: it is loaded by name while the game runs (seen in a game made with Unity 2019.4
on 2026-12-30). They are known by the folder `<name>_Data` beside `<name>.exe`, with one of Unity's own files in it.

It can still be wrong in both directions: any other program can load Direct3D by name while it runs, and an ordinary program can use it for its window. Therefore
point 2 lets the user change it.

An installer has no Direct3D. So the first start of a program looks at the file that its shortcut leads to, and not at the installer. Once
Proton was chosen it stays chosen, by Toren or by the user: one byte in `/user/apps/windows/<id>/engine`.

A click with the right button in the Apps menu has "Start with Wine" and "Start with Proton". While the program is open the other one cannot
be chosen: a note asks the user to close it first. When a program needs Proton and it is not there, the menu asks: get it, start with Wine, or
cancel. "Get Proton" opens Proton's page in the app library, where the user sees the size and presses Install. Nothing is fetched before that.

## Proton is an app of its own

It is in `/apps/linux/`, as Wine is, and the package service installs, updates and removes it with the same code (`user/toren-packages/src/tool.rs`).
On Flathub it is an extension of Steam, so Toren takes its runtime from there. Mesa's Vulkan driver for the same runtime is installed as a
part of it, in `/app/graphics`. Together they are 758 MB to fetch (December 2026, as Flathub states it), and the runtime is Wine's. The Apps menu does not show Proton, since it
starts nothing by itself.

Because it is an ordinary app, it can also be put into an image with `tools/app-bundle`, as Wine is.

## One `C:` for both

A program keeps its one `C:`. When the other one takes over, `wineboot --update` brings Windows' own files there up to date first. Tried on Linux on
2026-12-28 with the Wine that comes with Toren and GE-Proton11-20: Wine made the `C:`, Proton ran Direct3D 11 and 12 in it, and then Wine ran
Notepad there again. A file and values in both parts of the registry were unchanged. Two of them must never have it open at the same time.

`toren-version` in the `C:` says which one it was last brought up to date by. It is emptied before the update, so an update that was cut
short is done again. The change takes about 12 seconds on Linux on a fast computer, and it was tried there and back twice: Direct3D 11 and 12 draw in
Proton each time, Wine gets its own libraries back, and no link is left that leads nowhere.

The libraries of the runtime come before the older ones that Proton brings. In the other order a library for game controllers does not load,
and Proton then waits three times for ten seconds at every start.

## Without Proton's own script

Proton is started by Steam through a script in Python. It is not used:

- It asks a server that belongs to neither Flathub nor Valve for a list at every start, also when all its extras are off. Toren does not tell others
  when somebody plays.
- It needs Python, and looks through about 2000 files at each start.

What it does that a game needs is little: the variables `WINEARCH=wow64` and `WINEDLLPATH`, and DXVK's and vkd3d-proton's libraries in the `C:`. With
only that, our tests for Direct3D 11 and 12 draw the same pictures, for 32 and 64 bits. What Steam offers to games is not there.

## Licences

Wine and vkd3d-proton are LGPL, DXVK is zlib, and Valve's own parts are BSD. The fonts that are named `arial` or `msyh` are free fonts under the names
that Windows programs ask for. Not clear are a part that Flathub calls proprietary, and the origin of some sounds in the bank for MIDI. As long as
that is so, Proton is not in an image that others can download. Each computer gets it from Flathub.

## Left out: a ready `C:` for new games

Wine makes one `C:` that every new program begins as. The same for Proton was tried on Linux on 2026-12-29 and works, but it is not worth its price.
The first game would wait 38 seconds instead of 32, each later one would save 11, and it takes 212 MB. A game that comes with an installer gains nothing:
its `C:` was made for the installer, which runs in Wine.

## Not solved

- **Speed.** Without a graphics card the processor draws, which is for tests and not for games. That is ADR-0071.
- Threads of several processes that wait for each other go through Proton's server, since Toren has no `futex_waitv` and no futexes between processes.
  That is right, but slow.
- Games that need Steam, and those with protection against cheating, are not promised.
