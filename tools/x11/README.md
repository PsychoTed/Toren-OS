# The X server for apps: build it

An app that needs X11 gets Xwayland and xwayland-satellite inside the app itself
([ADR-0077](../../docs/adr/0077-windows-of-x11-programs.md)). This directory builds the two from source. No code of theirs is here:
`sources.txt` has the archives with their checksums, and `fetch-satellite.py` fetches the satellite's.

```sh
tools/x11/build.sh /tmp/x11                  # the programs, in /tmp/x11/root: about 90 seconds on four cores
tools/x11/build-release.sh /tmp/x11 /tmp/out # with their source and licenses, as they are published
```

On Ubuntu 24.04, with the packages that `.github/workflows/x11.yml` installs. The same commit gives the same bytes in any folder. The
compilers are fixed for that: `gcc-13` and one version of Rust.

- **What is inside.** Xwayland brings its libraries for fonts, screen modes and Wayland along, because Flathub's runtimes have no
  or older ones. All other libraries are the runtime's. `build.sh` stops if a program asks for one that is not on its list.
- **What is left out.** The network, logging in over it, control of other programs' input (`libei`), and fonts from font servers.
  The keyboard's files and `xkbcomp` are the runtime's.
- **A new version.** Change the archive and its checksum in `sources.txt`, or the address and the checksum in `fetch-satellite.py`,
  give `server.txt` a new name and the checksums that `build-release.sh` prints. Merging that publishes it. X.Org announces security
  fixes for Xwayland several times a year.
- **Other checksums than another computer.** `parts.sh /tmp/x11` prints the checksum of each part and what the configuration found. The
  workflow prints the same when its programs are not those of `server.txt`.
